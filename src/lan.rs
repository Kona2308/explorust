//! Sends files to another PC in the same network.
//!
//! The receiver shows a six-digit code. SPAKE2 turns that code into a strong key: someone listening
//! in learns nothing, and every connection allows exactly one guess. Everything after the key
//! exchange is encrypted and authenticated. Received files are collected in a temporary folder
//! and appear in the target folder only when the transfer is complete.

use crate::fsops;
use crate::lang::tr;
use chacha20poly1305::aead::{AeadInPlace, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use sha2::{Digest, Sha256};
use spake2::{Ed25519Group, Identity, Password, Spake2};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const PORT: u16 = 47821;
const MAGIC: &[u8] = b"EXPLORUST-LAN1";
const ASK: &[u8] = b"EXPLORUST-LAN1?";
const HERE: &[u8] = b"EXPLORUST-LAN1!";
const SPAKE_LEN: usize = 33;
const CHUNK: usize = 64 * 1024;
const MAX_FRAME: usize = CHUNK + 1 + 16;
const HANDSHAKE: Duration = Duration::from_secs(10);
const IDLE: Duration = Duration::from_secs(60);
const MAX_WRONG: u32 = 10;

const HELLO: u8 = 1;
const OFFER: u8 = 2;
const DIR: u8 = 3;
const FILE: u8 = 4;
const DATA: u8 = 5;
const END: u8 = 6;
const OK: u8 = 7;
const ERROR: u8 = 8;

/// Asks the window to redraw.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

type Res<T> = Result<T, String>;

fn text(en: &'static str, de: &'static str) -> String {
    tr(en, de).to_string()
}
fn lost() -> String {
    text("The connection was interrupted.", "Die Verbindung wurde unterbrochen.")
}
fn cancelled() -> String {
    text("Cancelled.", "Abgebrochen.")
}
fn cancelled_there() -> String {
    text("Cancelled on the other PC.", "Auf dem anderen PC abgebrochen.")
}
fn malformed() -> String {
    text("The other PC sent invalid data.", "Der andere PC hat ungültige Daten gesendet.")
}

// ------------------------------------------------------------------ progress
#[derive(Default)]
pub struct Progress {
    pub incoming: bool,
    pub peer: Mutex<String>,
    pub done: AtomicU64,
    pub total: AtomicU64,
    pub cancel: AtomicBool,
    /// Set when the transfer is over: a message for the user, or an error
    pub result: Mutex<Option<Res<String>>>,
}

impl Progress {
    pub fn running(&self) -> bool {
        self.result.lock().unwrap().is_none()
    }
    fn check(&self) -> Res<()> {
        if self.cancel.load(Relaxed) {
            return Err(cancelled());
        }
        Ok(())
    }
}

// ------------------------------------------------------------------ encrypted connection
struct Sender {
    stream: TcpStream,
    cipher: ChaCha20Poly1305,
    count: u64,
}

struct Reader {
    stream: TcpStream,
    cipher: ChaCha20Poly1305,
    count: u64,
    /// Fixed end during the handshake; afterwards only silence is limited
    deadline: Option<Instant>,
}

/// Every message has its own number, so none can be repeated, dropped or reordered.
fn nonce(count: &mut u64) -> Nonce {
    let mut n = [0u8; 12];
    n[4..].copy_from_slice(&count.to_be_bytes());
    *count += 1;
    n.into()
}

fn read_by(stream: &mut TcpStream, mut buf: &mut [u8], deadline: Instant) -> io::Result<()> {
    while !buf.is_empty() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        stream.set_read_timeout(Some(left.max(Duration::from_millis(1))))?;
        match stream.read(buf) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => buf = &mut buf[n..],
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

impl Sender {
    fn send(&mut self, kind: u8, parts: &[&[u8]]) -> io::Result<()> {
        let mut body = Vec::with_capacity(MAX_FRAME);
        body.push(kind);
        parts.iter().for_each(|p| body.extend_from_slice(p));
        let bad = |_| io::Error::from(io::ErrorKind::InvalidData);
        self.cipher.encrypt_in_place(&nonce(&mut self.count), b"", &mut body).map_err(bad)?;
        if body.len() > MAX_FRAME {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut frame = Vec::with_capacity(4 + body.len());
        frame.extend_from_slice(&(body.len() as u32).to_be_bytes());
        frame.append(&mut body);
        self.stream.write_all(&frame)
    }
}

impl Reader {
    fn fill(&mut self, buf: &mut [u8]) -> io::Result<()> {
        match self.deadline {
            Some(d) => read_by(&mut self.stream, buf, d),
            None => self.stream.read_exact(buf),
        }
    }

    /// `InvalidData` means that the message was not encrypted with our key.
    fn recv(&mut self) -> io::Result<(u8, Vec<u8>)> {
        let mut len = [0u8; 4];
        self.fill(&mut len)?;
        let len = u32::from_be_bytes(len) as usize;
        if !(17..=MAX_FRAME).contains(&len) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut body = vec![0u8; len];
        self.fill(&mut body)?;
        let bad = |_| io::Error::from(io::ErrorKind::InvalidData);
        self.cipher.decrypt_in_place(&nonce(&mut self.count), b"", &mut body).map_err(bad)?;
        let kind = body.remove(0);
        Ok((kind, body))
    }
}

/// Exchanges the SPAKE2 messages. Does not yet prove that both sides used the same code.
fn exchange_keys(mut stream: TcpStream, code: &str, sending: bool) -> io::Result<(Sender, Reader)> {
    stream.set_nodelay(true)?;
    stream.set_write_timeout(Some(Duration::from_secs(30)))?;
    let deadline = Instant::now() + HANDSHAKE;
    let (pw, a, b) = (Password::new(code), Identity::new(b"explorust sender"), Identity::new(b"explorust receiver"));
    let mut theirs = [0u8; SPAKE_LEN];
    let state = if sending {
        let (state, ours) = Spake2::<Ed25519Group>::start_a(&pw, &a, &b);
        stream.write_all(&[MAGIC, &ours].concat())?;
        read_by(&mut stream, &mut theirs, deadline)?;
        state
    } else {
        let mut magic = [0u8; MAGIC.len()];
        read_by(&mut stream, &mut magic, deadline)?;
        if magic != MAGIC {
            return Err(io::ErrorKind::Unsupported.into());
        }
        read_by(&mut stream, &mut theirs, deadline)?;
        let (state, ours) = Spake2::<Ed25519Group>::start_b(&pw, &a, &b);
        stream.write_all(&ours)?;
        state
    };
    let secret = state.finish(&theirs).map_err(|_| io::Error::from(io::ErrorKind::Unsupported))?;
    let cipher = |direction: &[u8]| {
        let key = Sha256::new().chain_update(b"explorust lan key ").chain_update(direction).chain_update(&secret);
        ChaCha20Poly1305::new(&Key::from(<[u8; 32]>::from(key.finalize())))
    };
    let (to_receiver, to_sender) = (cipher(b"to receiver"), cipher(b"to sender"));
    let (out, inn) = if sending { (to_receiver, to_sender) } else { (to_sender, to_receiver) };
    let copy = stream.try_clone()?;
    Ok((
        Sender { stream, cipher: out, count: 0 },
        Reader { stream: copy, cipher: inn, count: 0, deadline: Some(deadline) },
    ))
}

// ------------------------------------------------------------------ names and addresses
/// Names from the network are shown to the user: no control characters, limited length.
fn clean_name(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw).chars().filter(|c| !c.is_control()).take(40).collect()
}

pub fn pc_name() -> String {
    clean_name(sysinfo::System::host_name().unwrap_or_else(|| "PC".into()).as_bytes())
}

fn local_net(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V4(v) if v.is_private() || v.is_link_local() || v.is_loopback())
}

/// IPv4 addresses of this PC with their broadcast addresses
fn networks() -> Vec<(Ipv4Addr, Ipv4Addr)> {
    let mut v = Vec::new();
    for (_, n) in &sysinfo::Networks::new_with_refreshed_list() {
        for net in n.ip_networks() {
            if let IpAddr::V4(ip) = net.addr {
                if local_net(net.addr) && !ip.is_loopback() {
                    let host = u32::MAX.checked_shr(net.prefix as u32).unwrap_or(0);
                    v.push((ip, Ipv4Addr::from(u32::from(ip) | host)));
                }
            }
        }
    }
    v
}

/// The address that other PCs most likely reach. Connecting a UDP socket sends nothing.
pub fn own_address() -> Option<Ipv4Addr> {
    let route = UdpSocket::bind("0.0.0.0:0").and_then(|s| {
        s.connect("192.0.2.1:9")?;
        s.local_addr()
    });
    match route.map(|a| a.ip()) {
        Ok(IpAddr::V4(ip)) if local_net(ip.into()) => Some(ip),
        _ => networks().first().map(|n| n.0),
    }
}

/// "192.168.1.5" or "192.168.1.5:47821"
pub fn parse_peer(s: &str) -> Option<SocketAddr> {
    let s = s.trim();
    let addr = s.parse().ok().or_else(|| s.parse::<Ipv4Addr>().ok().map(|ip| SocketAddr::from((ip, PORT))))?;
    local_net(addr.ip()).then_some(addr)
}

// ------------------------------------------------------------------ finding PCs
#[derive(Clone, PartialEq, Debug)]
pub struct Peer {
    pub name: String,
    pub addr: SocketAddr,
}

/// Looks for receiving PCs until it is dropped.
pub struct Finder {
    pub peers: Arc<Mutex<Vec<Peer>>>,
    stop: Arc<AtomicBool>,
}

impl Drop for Finder {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

impl Finder {
    pub fn start(wake: Wake) -> Finder {
        let f = Finder { peers: Default::default(), stop: Default::default() };
        let (peers, stop) = (f.peers.clone(), f.stop.clone());
        std::thread::spawn(move || {
            let Ok(socket) = UdpSocket::bind("0.0.0.0:0") else { return };
            let _ = socket.set_broadcast(true);
            let _ = socket.set_read_timeout(Some(Duration::from_millis(250)));
            let mut seen: Vec<(Peer, Instant)> = Vec::new();
            let mut asked: Option<Instant> = None;
            while !stop.load(Relaxed) {
                if asked.map_or(true, |t| t.elapsed() > Duration::from_secs(2)) {
                    asked = Some(Instant::now());
                    let own = networks();
                    let _ = socket.send_to(ASK, (Ipv4Addr::BROADCAST, PORT));
                    for (_, broadcast) in &own {
                        let _ = socket.send_to(ASK, (*broadcast, PORT));
                    }
                }
                let mut buf = [0u8; 256];
                match socket.recv_from(&mut buf) {
                    Ok((n, from)) => {
                        if let Some(peer) = parse_answer(&buf[..n], from) {
                            seen.retain(|(p, _)| p.addr != peer.addr);
                            if seen.len() < 50 {
                                seen.push((peer, Instant::now()));
                            }
                        }
                    }
                    Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {}
                    // Windows reports unreachable PCs this way
                    Err(_) => std::thread::sleep(Duration::from_millis(50)),
                }
                seen.retain(|(_, t)| t.elapsed() < Duration::from_secs(7));
                let mut now: Vec<Peer> = seen.iter().map(|(p, _)| p.clone()).collect();
                now.sort_by(|a, b| (&a.name, a.addr).cmp(&(&b.name, b.addr)));
                let mut shown = peers.lock().unwrap();
                if *shown != now {
                    *shown = now;
                    drop(shown);
                    wake();
                }
            }
        });
        f
    }
}

fn parse_answer(msg: &[u8], from: SocketAddr) -> Option<Peer> {
    let rest = msg.strip_prefix(HERE)?;
    let port = u16::from_be_bytes([*rest.first()?, *rest.get(1)?]);
    local_net(from.ip()).then(|| Peer { name: clean_name(&rest[2..]), addr: SocketAddr::new(from.ip(), port) })
}

fn answer_searches(socket: UdpSocket, port: u16, stop: Arc<AtomicBool>) {
    let _ = socket.set_read_timeout(Some(Duration::from_millis(500)));
    let answer = [HERE, &port.to_be_bytes(), pc_name().as_bytes()].concat();
    let mut buf = [0u8; 64];
    while !stop.load(Relaxed) {
        match socket.recv_from(&mut buf) {
            Ok((n, from)) if &buf[..n] == ASK && local_net(from.ip()) => {
                let _ = socket.send_to(&answer, from);
            }
            Ok(_) => {}
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

// ------------------------------------------------------------------ receiving
/// Accepts files until it is dropped. A transfer that is already running is finished.
pub struct Receiver {
    pub code: Arc<Mutex<String>>,
    #[cfg_attr(not(test), allow(dead_code))]
    pub port: u16,
    pub target: Arc<Mutex<PathBuf>>,
    pub started: mpsc::Receiver<Arc<Progress>>,
    pub arrived: mpsc::Receiver<(PathBuf, Vec<PathBuf>)>,
    /// Too many wrong codes
    pub blocked: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

fn new_code() -> Res<String> {
    let n = getrandom::u64().map_err(|e| e.to_string())?;
    Ok(format!("{:06}", n % 1_000_000))
}

impl Receiver {
    pub fn start(port: u16, target: PathBuf, wake: Wake) -> Res<Receiver> {
        // port 0 is for tests: only this PC can connect, and the firewall does not ask
        let ip = if port == 0 { Ipv4Addr::LOCALHOST } else { Ipv4Addr::UNSPECIFIED };
        let listener = TcpListener::bind((ip, port)).map_err(|e| match e.kind() {
            io::ErrorKind::AddrInUse => text(
                "Another Explorust window is already receiving on this PC.",
                "Auf diesem PC empfängt bereits ein anderes Explorust-Fenster.",
            ),
            _ => e.to_string(),
        })?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let (started_tx, started) = mpsc::channel();
        let (arrived_tx, arrived) = mpsc::channel();
        let r = Receiver {
            code: Arc::new(Mutex::new(new_code()?)),
            port,
            target: Arc::new(Mutex::new(target)),
            started,
            arrived,
            blocked: Default::default(),
            stop: Default::default(),
        };
        // without this socket the PC is not found by itself, but its address still works
        if let Ok(socket) = UdpSocket::bind((ip, port)) {
            let stop = r.stop.clone();
            std::thread::spawn(move || answer_searches(socket, port, stop));
        }
        let (code, target, blocked, stop) = (r.code.clone(), r.target.clone(), r.blocked.clone(), r.stop.clone());
        std::thread::spawn(move || {
            let mut wrong = 0;
            while !stop.load(Relaxed) {
                let Ok((stream, from)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                };
                if !local_net(from.ip()) || stream.set_nonblocking(false).is_err() {
                    continue;
                }
                let current = code.lock().unwrap().clone();
                match greet(stream, &current) {
                    Ok((out, inn, peer)) => {
                        let dir = target.lock().unwrap().clone();
                        let progress = Arc::new(Progress { incoming: true, peer: Mutex::new(peer), ..Default::default() });
                        let _ = started_tx.send(progress.clone());
                        wake();
                        let result = receive(out, inn, &dir, &progress);
                        let shown = result.map(|paths| {
                            let n = fsops::fmt_items(paths.len());
                            let _ = arrived_tx.send((dir, paths));
                            format!("{n} {}", tr("received.", "empfangen."))
                        });
                        *progress.result.lock().unwrap() = Some(shown);
                    }
                    Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                        // a wrong guess: the next one has to guess a different code
                        wrong += 1;
                        match new_code() {
                            Ok(c) if wrong < MAX_WRONG => *code.lock().unwrap() = c,
                            _ => {
                                blocked.store(true, Relaxed);
                                stop.store(true, Relaxed);
                            }
                        }
                        std::thread::sleep(Duration::from_millis(500));
                    }
                    Err(_) => {}
                }
                wake();
            }
        });
        Ok(r)
    }
}

/// The sender has to prove first that it knows the code; until then it gets nothing to test a guess with.
fn greet(stream: TcpStream, code: &str) -> io::Result<(Sender, Reader, String)> {
    let (mut out, mut inn) = exchange_keys(stream, code, false)?;
    let (kind, name) = inn.recv()?;
    if kind != HELLO {
        return Err(io::ErrorKind::Unsupported.into());
    }
    out.send(OK, &[pc_name().as_bytes()])?;
    inn.deadline = None;
    inn.stream.set_read_timeout(Some(IDLE))?;
    Ok((out, inn, clean_name(&name)))
}

/// Turns a path from the network into one below `root`. Everything unusual is refused.
fn safe_path(root: &Path, rel: &str) -> Res<PathBuf> {
    let mut p = root.to_path_buf();
    for part in rel.split('/') {
        if part == ".." || part == "." || fsops::validate_name(part).is_err() {
            return Err(format!("{} {}", tr("This name is not allowed here:", "Dieser Name ist hier nicht erlaubt:"), clean_name(rel.as_bytes())));
        }
        p.push(part);
    }
    Ok(p)
}

/// Temporary folder that disappears together with everything unfinished in it
struct Staging(PathBuf);

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn receive(mut out: Sender, mut inn: Reader, dir: &Path, progress: &Progress) -> Res<Vec<PathBuf>> {
    let result = receive_files(&mut inn, dir, progress);
    match &result {
        Ok(_) => {
            let _ = out.send(OK, &[]);
        }
        Err(e) => {
            let own = if progress.cancel.load(Relaxed) { cancelled_there() } else { e.clone() };
            let _ = out.send(ERROR, &[own.as_bytes()]);
        }
    }
    // read what is still under way, otherwise Windows drops our last message
    let _ = out.stream.shutdown(Shutdown::Write);
    let end = Instant::now() + Duration::from_secs(3);
    let mut rest = vec![0u8; CHUNK];
    while read_by(&mut inn.stream, &mut rest, end).is_ok() {}
    result
}

fn receive_files(inn: &mut Reader, dir: &Path, progress: &Progress) -> Res<Vec<PathBuf>> {
    let disk = |e: io::Error| format!("{} {e}", tr("The files could not be saved.", "Die Dateien konnten nicht gespeichert werden."));
    let staging = Staging(dir.join(format!(".explorust-{:016x}", getrandom::u64().map_err(|e| e.to_string())?)));
    fs::create_dir(&staging.0).map_err(disk)?;
    let mut next = || -> Res<(u8, Vec<u8>)> {
        progress.check()?;
        let (kind, body) = inn.recv().map_err(|_| lost())?;
        if kind == ERROR {
            return Err(String::from_utf8_lossy(&body).chars().take(500).collect());
        }
        Ok((kind, body))
    };
    let number = |b: &[u8], at: usize| -> Res<u64> {
        Ok(u64::from_be_bytes(b.get(at..at + 8).ok_or_else(malformed)?.try_into().map_err(|_| malformed())?))
    };
    let mut top: Vec<(String, bool)> = Vec::new();
    loop {
        let (kind, body) = next()?;
        let (rel, is_dir) = match kind {
            OFFER => {
                progress.total.store(number(&body, 0)?, Relaxed);
                continue;
            }
            END => break,
            DIR => (&body[..], true),
            FILE => (body.get(16..).ok_or_else(malformed)?, false),
            _ => return Err(malformed()),
        };
        let rel = std::str::from_utf8(rel).map_err(|_| malformed())?;
        let path = safe_path(&staging.0, rel)?;
        if is_dir {
            fs::create_dir(&path).map_err(disk)?;
        } else {
            let (mut left, modified) = (number(&body, 0)?, number(&body, 8)?);
            let mut file = File::create_new(&path).map_err(disk)?;
            while left > 0 {
                let (kind, data) = next()?;
                if kind != DATA || data.is_empty() || data.len() as u64 > left {
                    return Err(malformed());
                }
                file.write_all(&data).map_err(disk)?;
                left -= data.len() as u64;
                progress.done.fetch_add(data.len() as u64, Relaxed);
            }
            if let Some(t) = UNIX_EPOCH.checked_add(Duration::from_secs(modified)).filter(|_| modified > 0) {
                let _ = file.set_modified(t);
            }
        }
        if !rel.contains('/') {
            top.push((rel.to_string(), is_dir));
        }
    }
    // complete: move everything to its place without replacing anything
    let mut arrived = Vec::new();
    for (name, is_dir) in top {
        let to = fsops::unique_numbered(dir, &name, is_dir);
        let mut tries = 0;
        while let Err(e) = fs::rename(staging.0.join(&name), &to) {
            tries += 1; // virus scanners hold new files for a moment
            if tries > 20 {
                return Err(disk(e));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        arrived.push(to);
    }
    Ok(arrived)
}

// ------------------------------------------------------------------ sending
struct Item {
    path: PathBuf,
    rel: String,
    is_dir: bool,
    size: u64,
    modified: u64,
}

/// Lists files and folders below `path`. Links are left out, they could lead anywhere or in circles.
fn collect(path: &Path, rel: String, items: &mut Vec<Item>, skipped: &mut Vec<String>, progress: &Progress) -> Res<()> {
    progress.check()?;
    let meta = match fs::symlink_metadata(path) {
        Ok(m) if !m.file_type().is_symlink() => m,
        _ => {
            skipped.push(rel);
            return Ok(());
        }
    };
    let is_dir = meta.is_dir();
    let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH).duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let children = if is_dir { fs::read_dir(path).ok() } else { None };
    if is_dir && children.is_none() {
        skipped.push(rel);
        return Ok(());
    }
    let size = if is_dir { 0 } else { meta.len() };
    items.push(Item { path: path.to_path_buf(), rel: rel.clone(), is_dir, size, modified });
    for e in children.into_iter().flatten() {
        match e.as_ref().map(|e| e.file_name().into_string()) {
            Ok(Ok(name)) => collect(&path.join(&name), format!("{rel}/{name}"), items, skipped, progress)?,
            _ => skipped.push(format!("{rel}/?")),
        }
    }
    Ok(())
}

pub fn send(to: SocketAddr, code: String, paths: Vec<PathBuf>, wake: Wake) -> Arc<Progress> {
    let progress = Arc::new(Progress { peer: Mutex::new(to.ip().to_string()), ..Default::default() });
    let p = progress.clone();
    std::thread::spawn(move || {
        let result = send_all(to, &code, &paths, &p, &wake);
        *p.result.lock().unwrap() = Some(result);
        wake();
    });
    progress
}

fn send_all(to: SocketAddr, code: &str, paths: &[PathBuf], progress: &Progress, wake: &Wake) -> Res<String> {
    let (mut items, mut skipped) = (Vec::new(), Vec::new());
    for p in paths {
        let name = p.file_name().and_then(|n| n.to_str()).ok_or_else(|| {
            format!("{} {}", tr("This can't be sent:", "Das kann nicht gesendet werden:"), p.display())
        })?;
        collect(p, name.to_string(), &mut items, &mut skipped, progress)?;
    }
    if items.is_empty() {
        return Err(text("There is nothing to send.", "Es gibt nichts zu senden."));
    }
    let silent = || {
        text(
            "The other PC does not answer. Is receiving turned on there, and does its firewall allow Explorust?",
            "Der andere PC antwortet nicht. Ist dort der Empfang eingeschaltet, und erlaubt die Firewall Explorust?",
        )
    };
    let stream = TcpStream::connect_timeout(&to, Duration::from_secs(5)).map_err(|_| silent())?;
    let (mut out, mut inn) = exchange_keys(stream, code, true).map_err(|_| silent())?;
    out.send(HELLO, &[pc_name().as_bytes()]).map_err(|_| lost())?;
    let peer = match inn.recv() {
        Ok((OK, name)) => clean_name(&name),
        Err(e) if e.kind() == io::ErrorKind::TimedOut || e.kind() == io::ErrorKind::WouldBlock => return Err(silent()),
        _ => {
            return Err(text(
                "The code is wrong. The other PC now shows a new one.",
                "Der Code stimmt nicht. Der andere PC zeigt jetzt einen neuen an.",
            ))
        }
    };
    *progress.peer.lock().unwrap() = peer;
    wake();

    // the answer can come at any time, for example when the other disk is full
    inn.deadline = None;
    inn.stream.set_read_timeout(None).map_err(|_| lost())?;
    let (tx, answer) = mpsc::channel::<Res<()>>();
    std::thread::spawn(move || {
        let _ = tx.send(match inn.recv() {
            Ok((OK, _)) => Ok(()),
            Ok((ERROR, e)) => Err(String::from_utf8_lossy(&e).chars().take(500).collect()),
            _ => Err(lost()),
        });
    });
    let mut result = send_files(&mut out, &items, &mut skipped, progress, &answer);
    if result.is_ok() {
        let since = Instant::now();
        result = loop {
            match answer.recv_timeout(Duration::from_millis(200)) {
                Ok(r) => break r,
                Err(_) if progress.cancel.load(Relaxed) => break Err(cancelled()),
                Err(_) if since.elapsed() > IDLE * 2 => break Err(lost()),
                Err(_) => {}
            }
        };
    }
    if result.is_err() && progress.cancel.load(Relaxed) {
        let _ = out.send(ERROR, &[cancelled_there().as_bytes()]);
    }
    let _ = out.stream.shutdown(Shutdown::Both);
    result?;
    let mut msg = format!("{} {}", fsops::fmt_items(paths.len()), tr("sent.", "gesendet."));
    if !skipped.is_empty() {
        msg += &format!(
            " {} {}",
            tr("Left out (links or not readable):", "Ausgelassen (Verknüpfte Ordner oder nicht lesbar):"),
            skipped.iter().take(3).cloned().collect::<Vec<_>>().join(", ")
        );
        if skipped.len() > 3 {
            msg += &format!(" … ({})", skipped.len());
        }
    }
    Ok(msg)
}

fn send_files(out: &mut Sender, items: &[Item], skipped: &mut Vec<String>, progress: &Progress, answer: &mpsc::Receiver<Res<()>>) -> Res<()> {
    // when sending fails, the other side has usually said why
    let failed = |_: io::Error| match answer.recv_timeout(Duration::from_secs(2)) {
        Ok(Err(e)) => e,
        _ => lost(),
    };
    let total = items.iter().map(|i| i.size).sum::<u64>();
    progress.total.store(total, Relaxed);
    out.send(OFFER, &[&total.to_be_bytes()]).map_err(failed)?;
    let mut buf = vec![0u8; CHUNK];
    for item in items {
        progress.check()?;
        if item.is_dir {
            out.send(DIR, &[item.rel.as_bytes()]).map_err(failed)?;
            continue;
        }
        let Ok(mut file) = File::open(&item.path) else {
            skipped.push(item.rel.clone());
            progress.total.fetch_sub(item.size, Relaxed);
            continue;
        };
        let head = [item.size.to_be_bytes(), item.modified.to_be_bytes()].concat();
        out.send(FILE, &[&head, item.rel.as_bytes()]).map_err(failed)?;
        let mut left = item.size;
        while left > 0 {
            progress.check()?;
            if let Ok(Err(e)) = answer.try_recv() {
                return Err(e);
            }
            let want = left.min(CHUNK as u64) as usize;
            let n = file.read(&mut buf[..want]).unwrap_or(0);
            if n == 0 {
                let e = format!("{} {}", tr("This file changed or could not be read:", "Diese Datei wurde geändert oder war nicht lesbar:"), item.rel);
                let _ = out.send(ERROR, &[e.as_bytes()]);
                return Err(e);
            }
            out.send(DATA, &[&buf[..n]]).map_err(failed)?;
            left -= n as u64;
            progress.done.fetch_add(n as u64, Relaxed);
        }
    }
    out.send(END, &[]).map_err(failed)
}

/// Addresses of this PC, to leave it out of the list of other PCs
pub fn own_addresses() -> HashSet<IpAddr> {
    networks().into_iter().map(|n| n.0.into()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dirs(PathBuf);
    impl Dirs {
        fn new(name: &str) -> Dirs {
            let d = std::env::temp_dir().join(format!("explorust-lan-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&d);
            fs::create_dir_all(d.join("out/Ordner/leer")).unwrap();
            fs::create_dir_all(d.join("in")).unwrap();
            fs::write(d.join("out/Ordner/ä ö.txt"), "Umlaute").unwrap();
            fs::write(d.join("out/null.bin"), "").unwrap();
            let big: Vec<u8> = (0..3_000_001u32).map(|i| (i * 7 % 251) as u8).collect();
            fs::write(d.join("out/groß.bin"), big).unwrap();
            Dirs(d)
        }
        fn sources(&self) -> Vec<PathBuf> {
            ["Ordner", "null.bin", "groß.bin"].map(|n| self.0.join("out").join(n)).to_vec()
        }
        fn received(&self) -> Vec<String> {
            let mut v: Vec<String> =
                fs::read_dir(self.0.join("in")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            v.sort();
            v
        }
    }
    impl Drop for Dirs {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn quiet() -> Wake {
        Arc::new(|| {})
    }
    fn receiver(d: &Dirs) -> (Receiver, SocketAddr) {
        let r = Receiver::start(0, d.0.join("in"), quiet()).unwrap();
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, r.port));
        (r, addr)
    }
    fn code(r: &Receiver) -> String {
        r.code.lock().unwrap().clone()
    }
    fn wait(p: &Progress) -> Res<String> {
        for _ in 0..1500 {
            if let Some(r) = p.result.lock().unwrap().clone() {
                return r;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("transfer does not end");
    }

    #[test]
    fn files_and_folders_arrive_unchanged() {
        let d = Dirs::new("ok");
        fs::write(d.0.join("in/null.bin"), "already here").unwrap();
        let (r, addr) = receiver(&d);
        let p = send(addr, code(&r), d.sources(), quiet());
        wait(&p).unwrap();
        let (_, paths) = r.arrived.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(paths.len(), 3);
        assert_eq!(d.received(), ["Ordner", "groß.bin", "null (2).bin", "null.bin"]);
        assert_eq!(fs::read(d.0.join("in/null.bin")).unwrap(), b"already here");
        assert_eq!(fs::read(d.0.join("in/groß.bin")).unwrap(), fs::read(d.0.join("out/groß.bin")).unwrap());
        assert_eq!(fs::read(d.0.join("in/Ordner/ä ö.txt")).unwrap(), b"Umlaute");
        assert!(d.0.join("in/Ordner/leer").is_dir());
        let time = |f: &str| fs::metadata(d.0.join(f)).unwrap().modified().unwrap().duration_since(UNIX_EPOCH).unwrap().as_secs();
        assert_eq!(time("in/groß.bin"), time("out/groß.bin"));
        assert_eq!((p.done.load(Relaxed), p.total.load(Relaxed)), (3_000_008, 3_000_008));
        // the same code works again for the next files
        wait(&send(addr, code(&r), vec![d.0.join("out/null.bin")], quiet())).unwrap();
    }

    #[test]
    fn wrong_code_gets_nothing_and_changes_the_code() {
        let d = Dirs::new("code");
        let (r, addr) = receiver(&d);
        let right = code(&r);
        let guess = if right == "000000" { "000001" } else { "000000" };
        assert!(wait(&send(addr, guess.into(), d.sources(), quiet())).unwrap_err().contains("ode"));
        assert!(d.received().is_empty() && r.started.try_recv().is_err());
        std::thread::sleep(Duration::from_millis(100));
        assert_ne!(code(&r), right);
        assert!(wait(&send(addr, right, d.sources(), quiet())).is_err(), "the old code is worthless");
    }

    #[test]
    fn too_many_wrong_codes_stop_receiving() {
        let d = Dirs::new("block");
        let (r, addr) = receiver(&d);
        for _ in 0..MAX_WRONG {
            assert!(!r.blocked.load(Relaxed));
            // letters never match
            assert!(wait(&send(addr, "xxxxxx".into(), d.sources(), quiet())).is_err());
        }
        std::thread::sleep(Duration::from_millis(100));
        assert!(r.blocked.load(Relaxed));
    }

    /// A sender that knows the code but sends whatever it likes
    fn rogue(r: &Receiver, addr: SocketAddr, frames: &[(u8, Vec<u8>)]) -> Res<String> {
        let (mut out, mut inn) = exchange_keys(TcpStream::connect(addr).unwrap(), &code(r), true).unwrap();
        out.send(HELLO, &[b"rogue\n"]).unwrap();
        assert_eq!(inn.recv().unwrap().0, OK);
        for (kind, body) in frames {
            let _ = out.send(*kind, &[body]);
        }
        let _ = out.stream.shutdown(Shutdown::Write);
        let p = r.started.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(*p.peer.lock().unwrap(), "rogue");
        wait(&p)
    }
    fn file(rel: &str, size: u64) -> (u8, Vec<u8>) {
        (FILE, [&size.to_be_bytes()[..], &[0; 8], rel.as_bytes()].concat())
    }

    #[test]
    fn dangerous_names_and_broken_transfers_leave_nothing() {
        let d = Dirs::new("rogue");
        let (r, addr) = receiver(&d);
        for bad in ["../x", "..\\x", "C:\\x", "/x", "a/../../x", "x:stream", "NUL", "", ".", "a//b", "x."] {
            assert!(rogue(&r, addr, &[file(bad, 0), (END, vec![])]).is_err(), "{bad}");
            assert!(rogue(&r, addr, &[(DIR, bad.into()), (END, vec![])]).is_err(), "{bad}");
        }
        // more data than announced, less data, no end, unknown message
        assert!(rogue(&r, addr, &[file("a", 1), (DATA, vec![1, 2]), (END, vec![])]).is_err());
        assert!(rogue(&r, addr, &[file("a", 2), (DATA, vec![1]), (END, vec![])]).is_err());
        assert!(rogue(&r, addr, &[file("a", 0)]).is_err());
        assert!(rogue(&r, addr, &[(99, vec![])]).is_err());
        assert!(rogue(&r, addr, &[file("a", 0), file("A", 0), (END, vec![])]).is_err() || !cfg!(windows));
        assert!(d.received().is_empty() || !cfg!(windows), "{:?}", d.received());
        assert!(!d.0.join("x").exists());
        assert!(rogue(&r, addr, &[file("gut.txt", 1), (DATA, vec![65]), (END, vec![])]).is_ok());
    }

    #[test]
    fn cancelling_leaves_nothing() {
        for incoming in [true, false] {
            let d = Dirs::new(if incoming { "cancel-in" } else { "cancel-out" });
            File::create(d.0.join("out/riesig.bin")).unwrap().set_len(400_000_000).unwrap();
            let (r, addr) = receiver(&d);
            let out = send(addr, code(&r), vec![d.0.join("out/riesig.bin")], quiet());
            let inn = r.started.recv_timeout(Duration::from_secs(5)).unwrap();
            std::thread::sleep(Duration::from_millis(50));
            (if incoming { &inn } else { &out }).cancel.store(true, Relaxed);
            let (a, b) = (wait(&out).unwrap_err(), wait(&inn).unwrap_err());
            let (here, there) = (cancelled(), cancelled_there());
            assert_eq!((a, b), if incoming { (there, here) } else { (here, there) });
            assert!(d.received().is_empty());
        }
    }

    #[test]
    fn strangers_are_ignored() {
        let d = Dirs::new("stranger");
        let (r, addr) = receiver(&d);
        let before = code(&r);
        TcpStream::connect(addr).unwrap().write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
        drop(TcpStream::connect(addr).unwrap());
        wait(&send(addr, before.clone(), d.sources(), quiet())).unwrap();
        assert_eq!(code(&r), before);
    }

    #[test]
    fn answers_and_addresses() {
        let from: SocketAddr = "192.168.1.7:5000".parse().unwrap();
        let msg = [HERE, &47821u16.to_be_bytes(), b"Laptop\x07"].concat();
        assert_eq!(parse_answer(&msg, from), Some(Peer { name: "Laptop".into(), addr: "192.168.1.7:47821".parse().unwrap() }));
        assert_eq!(parse_answer(&msg, "8.8.8.8:5000".parse().unwrap()), None);
        assert_eq!(parse_answer(HERE, from), None);
        assert_eq!(parse_peer(" 192.168.1.7 "), "192.168.1.7:47821".parse().ok());
        assert_eq!(parse_peer("10.0.0.2:99"), "10.0.0.2:99".parse().ok());
        assert_eq!(parse_peer("8.8.8.8"), None);
        assert_eq!(parse_peer("laptop"), None);
    }

    /// Needs a network, so it only runs on request: cargo test found_in_the_network -- --ignored
    #[test]
    #[ignore]
    fn found_in_the_network() {
        let d = Dirs::new("find");
        let _r = Receiver::start(PORT, d.0.join("in"), quiet()).unwrap();
        let f = Finder::start(quiet());
        std::thread::sleep(Duration::from_secs(3));
        let peers = f.peers.lock().unwrap().clone();
        eprintln!("{} found", peers.len());
        assert!(peers.iter().any(|p| p.name == pc_name() && p.addr.port() == PORT));
    }
}
