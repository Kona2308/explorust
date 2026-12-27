//! Pure file-system logic: listing, sorting, formatting, copy/move helpers.
//! Nothing in here touches the UI, so it can be unit-tested.

use crate::lang::{german, tr};
use std::cell::{OnceCell, RefCell};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::fs;
use std::io;
use std::iter::Peekable;
use std::path::{Path, PathBuf};
use std::str::Chars;
use std::time::SystemTime;

/// A directory entry. Display strings (type, date, size) are created lazily,
/// so only rows that are actually drawn ever pay for formatting.
#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    kind: OnceCell<String>,
    date: OnceCell<String>,
    size_txt: OnceCell<String>,
}

impl Entry {
    pub fn new(name: String, path: PathBuf, is_dir: bool, size: u64, modified: Option<SystemTime>) -> Self {
        Entry {
            name,
            path,
            is_dir,
            size,
            modified,
            kind: OnceCell::new(),
            date: OnceCell::new(),
            size_txt: OnceCell::new(),
        }
    }
    pub fn kind(&self) -> &str {
        self.kind.get_or_init(|| shell_kind(&self.name, self.is_dir))
    }
    pub fn date(&self) -> &str {
        self.date.get_or_init(|| fmt_date(self.modified))
    }
    pub fn size_text(&self) -> &str {
        self.size_txt.get_or_init(|| fmt_file_size(self.size))
    }
    /// Changes when the file is written; keeps cached thumbnails up to date.
    pub fn stamp(&self) -> u64 {
        let age = self.modified.and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok());
        age.map_or(0, |d| d.as_secs()) ^ (self.size << 32)
    }
}

#[derive(Clone, Debug)]
pub struct DriveInfo {
    pub mount: PathBuf,
    pub title: String,
    pub total: u64,
    pub free: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SortKey {
    Name,
    Modified,
    Kind,
    Size,
}

// ---------------------------------------------------------------- listing

#[cfg(windows)]
pub fn is_hidden(_path: &Path, meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    // FILE_ATTRIBUTE_HIDDEN (0x2) | FILE_ATTRIBUTE_SYSTEM (0x4)
    meta.file_attributes() & 0x6 != 0
}

#[cfg(not(windows))]
pub fn is_hidden(path: &Path, _meta: &fs::Metadata) -> bool {
    path.file_name()
        .map_or(false, |n| n.to_string_lossy().starts_with('.'))
}

/// Type name from Windows, asked only once per file extension.
fn shell_kind(name: &str, is_dir: bool) -> String {
    thread_local!(static CACHE: RefCell<HashMap<String, String>> = RefCell::default());
    let key = match name.rsplit_once('.') {
        _ if is_dir => "/".to_string(),
        Some((_, ext)) => ext.to_lowercase(),
        None => String::new(),
    };
    CACHE.with_borrow_mut(|c| {
        c.entry(key)
            .or_insert_with(|| crate::win::type_name(name, is_dir).unwrap_or_else(|| kind_of(name, is_dir)))
            .clone()
    })
}

pub fn kind_of(name: &str, is_dir: bool) -> String {
    if is_dir {
        return "File folder".to_string();
    }
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => {
            format!("{} File", ext.to_uppercase())
        }
        _ => "File".to_string(),
    }
}

/// Entry for a single path; `None` when it no longer exists.
pub fn entry_for(path: PathBuf) -> Option<Entry> {
    let meta = fs::metadata(&path).ok()?;
    let name = path.file_name()?.to_string_lossy().into_owned();
    let size = if meta.is_dir() { 0 } else { meta.len() };
    Some(Entry::new(name, path, meta.is_dir(), size, meta.modified().ok()))
}

pub fn list_dir(dir: &Path, show_hidden: bool) -> io::Result<Vec<Entry>> {
    let mut out = Vec::with_capacity(128);
    for ent in fs::read_dir(dir)? {
        let Ok(ent) = ent else { continue };
        // On Windows DirEntry::metadata() is filled from the directory scan itself,
        // so this costs no extra system call per file (much faster than fs::metadata).
        let Ok(mut meta) = ent.metadata() else { continue };
        let path = ent.path();
        if meta.file_type().is_symlink() {
            if let Ok(target) = fs::metadata(&path) {
                meta = target;
            }
        }
        if !show_hidden && is_hidden(&path, &meta) {
            continue;
        }
        let name = ent.file_name().to_string_lossy().into_owned();
        let is_dir = meta.is_dir();
        out.push(Entry::new(
            name,
            path,
            is_dir,
            if is_dir { 0 } else { meta.len() },
            meta.modified().ok(),
        ));
    }
    Ok(out)
}

// ---------------------------------------------------------------- sorting

fn take_num(it: &mut Peekable<Chars>) -> u128 {
    let mut n: u128 = 0;
    while let Some(c) = it.peek().copied() {
        if let Some(d) = c.to_digit(10) {
            n = n.saturating_mul(10).saturating_add(d as u128);
            it.next();
        } else {
            break;
        }
    }
    n
}

/// Case-insensitive "natural" comparison: "file2" < "file10".
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let mut ai = a.chars().peekable();
    let mut bi = b.chars().peekable();
    loop {
        match (ai.peek().copied(), bi.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => {
                if x.is_ascii_digit() && y.is_ascii_digit() {
                    let na = take_num(&mut ai);
                    let nb = take_num(&mut bi);
                    match na.cmp(&nb) {
                        Ordering::Equal => {}
                        o => return o,
                    }
                } else {
                    let lx = x.to_lowercase().next().unwrap_or(x);
                    let ly = y.to_lowercase().next().unwrap_or(y);
                    match lx.cmp(&ly) {
                        Ordering::Equal => {
                            ai.next();
                            bi.next();
                        }
                        o => return o,
                    }
                }
            }
        }
    }
}

/// Sorts entries; folders always come before files.
/// `query` is in lower case. With * or ? it describes the whole name, otherwise a part of it.
pub fn name_matches(name: &str, query: &str) -> bool {
    let name = name.to_lowercase();
    if !query.contains(['*', '?']) {
        return name.contains(query);
    }
    let (n, q): (Vec<char>, Vec<char>) = (name.chars().collect(), query.chars().collect());
    let (mut i, mut j) = (0, 0);
    let mut star = None;
    while i < n.len() {
        if j < q.len() && q[j] == '*' {
            star = Some((i, j));
            j += 1;
        } else if j < q.len() && (q[j] == '?' || q[j] == n[i]) {
            i += 1;
            j += 1;
        } else if let Some((si, sj)) = star {
            // let the last star take one more character
            star = Some((si + 1, sj));
            i = si + 1;
            j = sj + 1;
        } else {
            return false;
        }
    }
    q[j..].iter().all(|&c| c == '*')
}

pub fn sort_entries(v: &mut [Entry], key: SortKey, asc: bool) {
    v.sort_by(|a, b| {
        match (a.is_dir, b.is_dir) {
            (true, false) => return Ordering::Less,
            (false, true) => return Ordering::Greater,
            _ => {}
        }
        let by_name = natural_cmp(&a.name, &b.name);
        let ord = match key {
            SortKey::Name => by_name,
            SortKey::Modified => a.modified.cmp(&b.modified).then(by_name),
            SortKey::Kind => a.kind().cmp(b.kind()).then(by_name),
            SortKey::Size => a.size.cmp(&b.size).then(by_name),
        };
        if asc {
            ord
        } else {
            ord.reverse()
        }
    });
}

// ---------------------------------------------------------------- formatting

fn group_thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(if german() { '.' } else { ',' });
        }
        out.push(ch);
    }
    out
}

/// File sizes in the details list are shown in whole KB (rounded up).
pub fn fmt_file_size(bytes: u64) -> String {
    let kb = bytes.div_ceil(1024);
    format!("{} KB", group_thousands(kb))
}

/// Capacity with about three significant digits: "9.72 GB", "99.9 MB", "232 GB".
pub fn fmt_capacity(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} {}", tr("bytes", "Bytes"));
    }
    let units = ["KB", "MB", "GB", "TB", "PB"];
    let mut v = bytes as f64 / 1024.0;
    let mut idx = 0;
    while v >= 1024.0 && idx < units.len() - 1 {
        v /= 1024.0;
        idx += 1;
    }
    let dec = if v < 10.0 {
        2
    } else if v < 100.0 {
        1
    } else {
        0
    };
    // Windows cuts the digits off instead of rounding (the epsilon hides float noise)
    let scale = 10f64.powi(dec);
    let text = format!("{:.*} {}", dec as usize, (v * scale + 1e-4).floor() / scale, units[idx]);
    if german() {
        text.replace('.', ",")
    } else {
        text
    }
}

pub fn fmt_date(t: Option<SystemTime>) -> String {
    match t {
        Some(t) => {
            let dt: chrono::DateTime<chrono::Local> = t.into();
            dt.format("%d.%m.%Y %H:%M").to_string()
        }
        None => String::new(),
    }
}

pub fn fmt_items(n: usize) -> String {
    if n == 1 {
        tr("1 item", "1 Element").to_string()
    } else {
        format!("{} {}", group_thousands(n as u64), tr("items", "Elemente"))
    }
}

// ---------------------------------------------------------------- drives

pub fn list_drives() -> Vec<DriveInfo> {
    let disks = sysinfo::Disks::new_with_refreshed_list();
    let mut v: Vec<DriveInfo> = Vec::new();
    for d in disks.list() {
        let mount = d.mount_point().to_path_buf();
        if d.total_space() == 0 || v.iter().any(|x| x.mount == mount) {
            continue;
        }
        let label = d.name().to_string_lossy().to_string();
        let mount_s = mount.to_string_lossy().to_string();
        let title = if cfg!(windows) {
            let letter: String = mount_s.chars().take(2).collect();
            let label = if label.trim().is_empty() {
                if d.is_removable() {
                    tr("Removable Disk", "Wechseldatenträger").to_string()
                } else {
                    tr("Local Disk", "Lokaler Datenträger").to_string()
                }
            } else {
                label
            };
            format!("{label} ({letter})")
        } else if label.trim().is_empty() {
            mount_s.clone()
        } else {
            format!("{label} ({mount_s})")
        };
        v.push(DriveInfo {
            mount,
            title,
            total: d.total_space(),
            free: d.available_space(),
        });
    }
    v.sort_by(|a, b| a.mount.cmp(&b.mount));
    v
}

// ---------------------------------------------------------------- names

pub fn validate_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty() {
        return Err(tr("The name cannot be empty.", "Der Name darf nicht leer sein.").into());
    }
    if name.chars().any(|c| "\\/:*?\"<>|".contains(c) || c.is_control()) {
        return Err(tr(
            "A name can't contain any of the following characters:\n\\ / : * ? \" < > |",
            "Der Name darf keines der folgenden Zeichen enthalten:\n\\ / : * ? \" < > |",
        )
        .into());
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return Err(tr(
            "A name can't end with a period or a space.",
            "Der Name darf nicht mit einem Punkt oder Leerzeichen enden.",
        )
        .into());
    }
    let stem = name.split('.').next().unwrap_or("").to_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"];
    let is_com_lpt = (stem.starts_with("COM") || stem.starts_with("LPT"))
        && stem.len() == 4
        && stem.chars().nth(3).map_or(false, |c| ('1'..='9').contains(&c));
    if reserved.contains(&stem.as_str()) || is_com_lpt {
        return Err(tr("That name is reserved by the system.", "Dieser Name ist vom System reserviert.").into());
    }
    Ok(())
}

fn split_name(name: &str, is_dir: bool) -> (&str, &str) {
    if is_dir {
        return (name, "");
    }
    match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    }
}

fn exists_any(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok()
}

/// "New folder", "New folder (2)", "New folder (3)", ...
pub fn unique_numbered(dir: &Path, name: &str, is_dir: bool) -> PathBuf {
    let first = dir.join(name);
    if !exists_any(&first) {
        return first;
    }
    let (stem, ext) = split_name(name, is_dir);
    let mut n = 2;
    loop {
        let cand = dir.join(format!("{stem} ({n}){ext}"));
        if !exists_any(&cand) {
            return cand;
        }
        n += 1;
    }
}

/// "a.txt", "a - Copy.txt", "a - Copy (2).txt", ...
pub fn unique_copy(dir: &Path, name: &str, is_dir: bool) -> PathBuf {
    let first = dir.join(name);
    if !exists_any(&first) {
        return first;
    }
    let (stem, ext) = split_name(name, is_dir);
    let copy = tr("Copy", "Kopie");
    let cand = dir.join(format!("{stem} - {copy}{ext}"));
    if !exists_any(&cand) {
        return cand;
    }
    let mut n = 2;
    loop {
        let cand = dir.join(format!("{stem} - {copy} ({n}){ext}"));
        if !exists_any(&cand) {
            return cand;
        }
        n += 1;
    }
}

// ---------------------------------------------------------------- copy / move

pub fn copy_recursive(src: &Path, dst: &Path) -> io::Result<()> {
    if src.is_dir() {
        if dst.starts_with(src) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                tr("You can't copy a folder into itself.", "Ein Ordner kann nicht in sich selbst kopiert werden."),
            ));
        }
        fs::create_dir(dst)?;
        for e in fs::read_dir(src)? {
            let e = e?;
            copy_recursive(&e.path(), &dst.join(e.file_name()))?;
        }
        Ok(())
    } else {
        fs::copy(src, dst).map(|_| ())
    }
}

pub fn move_path(src: &Path, dst: &Path) -> io::Result<()> {
    if src.is_dir() && dst.starts_with(src) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            tr("You can't move a folder into itself.", "Ein Ordner kann nicht in sich selbst verschoben werden."),
        ));
    }
    if fs::rename(src, dst).is_ok() {
        return Ok(());
    }
    // e.g. moving across drives
    copy_recursive(src, dst)?;
    if src.is_dir() {
        fs::remove_dir_all(src)
    } else {
        fs::remove_file(src)
    }
}

/// What dropping `paths` on `target` does: `Some(true)` moves, `Some(false)` copies, `None` is not
/// possible. Like Windows: move on the same drive, copy to another one; Ctrl copies, Shift moves.
pub fn drop_moves(paths: &[PathBuf], target: &Path, ctrl: bool, shift: bool) -> Option<bool> {
    if paths.is_empty() || paths.iter().any(|p| target.starts_with(p)) {
        return None;
    }
    let same_drive = paths.iter().all(|p| p.components().next() == target.components().next());
    let moves = shift || (same_drive && !ctrl);
    if moves && paths.iter().all(|p| p.parent() == Some(target)) {
        return None; // already there
    }
    Some(moves)
}

/// Copies or moves everything into `dir`. Existing files are never overwritten.
/// Returns the new paths and one message per failure.
pub fn transfer(paths: &[PathBuf], dir: &Path, moves: bool) -> (Vec<PathBuf>, Vec<String>) {
    let (mut done, mut errors) = (Vec::new(), Vec::new());
    for src in paths {
        let Some(name) = src.file_name().map(|n| n.to_string_lossy().to_string()) else { continue };
        if !src.exists() {
            errors.push(format!("{name}: {}", tr("no longer exists.", "ist nicht mehr vorhanden.")));
            continue;
        }
        let is_dir = src.is_dir();
        if moves && src.parent() == Some(dir) {
            done.push(src.clone());
            continue;
        }
        let (dst, res) = if moves {
            let dst = unique_numbered(dir, &name, is_dir);
            let res = move_path(src, &dst);
            (dst, res)
        } else {
            let dst = unique_copy(dir, &name, is_dir);
            let res = copy_recursive(src, &dst);
            (dst, res)
        };
        match res {
            Ok(()) => done.push(dst),
            Err(e) => errors.push(format!("{name}: {e}")),
        }
    }
    (done, errors)
}

// ---------------------------------------------------------------- addresses

#[derive(Debug, PartialEq)]
pub enum Addr {
    ThisPc,
    Path(PathBuf),
}

pub fn parse_address(text: &str) -> Addr {
    let t = text.trim().trim_matches('"').trim();
    if t.eq_ignore_ascii_case("this pc") || t.eq_ignore_ascii_case("dieser pc") || t.is_empty() {
        return Addr::ThisPc;
    }
    let b = t.as_bytes();
    // "C:" -> "C:\"
    if b.len() == 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
        return Addr::Path(PathBuf::from(format!("{t}\\")));
    }
    Addr::Path(PathBuf::from(t))
}

/// Path segments for the breadcrumb bar (outermost first).
pub fn breadcrumbs(p: &Path) -> Vec<(String, PathBuf)> {
    let mut v: Vec<(String, PathBuf)> = p
        .ancestors()
        .filter(|a| !a.as_os_str().is_empty())
        .map(|a| {
            let label = a
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| {
                    a.to_string_lossy()
                        .trim_end_matches(['\\', '/'])
                        .to_string()
                });
            let label = if label.is_empty() { "/".to_string() } else { label };
            (label, a.to_path_buf())
        })
        .collect();
    v.reverse();
    v
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_sort() {
        assert_eq!(natural_cmp("file2", "file10"), Ordering::Less);
        assert_eq!(natural_cmp("File", "file"), Ordering::Equal);
        assert_eq!(natural_cmp("a", "b"), Ordering::Less);
        assert_eq!(natural_cmp("abc", "ab"), Ordering::Greater);
    }

    #[test]
    fn capacity_format() {
        assert_eq!(fmt_capacity((9.72 * 1024.0 * 1024.0 * 1024.0) as u64), "9.72 GB");
        assert_eq!(fmt_capacity((232.0 * 1024.0 * 1024.0 * 1024.0) as u64), "232 GB");
        assert_eq!(fmt_capacity((99.9 * 1024.0 * 1024.0) as u64), "99.9 MB");
        assert_eq!(fmt_capacity((1.81 * 1024.0 * 1024.0 * 1024.0 * 1024.0) as u64), "1.81 TB");
        assert_eq!(fmt_capacity(500), "500 bytes");
    }

    #[test]
    fn file_size_format() {
        assert_eq!(fmt_file_size(0), "0 KB");
        assert_eq!(fmt_file_size(1), "1 KB");
        assert_eq!(fmt_file_size(1024), "1 KB");
        assert_eq!(fmt_file_size(1025), "2 KB");
        assert_eq!(fmt_file_size(1_234_567_890), "1,205,633 KB");
    }

    #[test]
    fn item_counts() {
        assert_eq!(fmt_items(1), "1 item");
        assert_eq!(fmt_items(0), "0 items");
        assert_eq!(fmt_items(50000), "50,000 items");
    }

    #[test]
    fn names() {
        assert!(validate_name("ok.txt").is_ok());
        assert!(validate_name("").is_err());
        assert!(validate_name("a/b").is_err());
        assert!(validate_name("what?").is_err());
        assert!(validate_name("trailing.").is_err());
        assert!(validate_name("con.txt").is_err());
        assert!(validate_name("COM1").is_err());
        assert!(validate_name("COM10").is_ok());
    }

    #[test]
    fn addresses() {
        assert_eq!(parse_address("This PC"), Addr::ThisPc);
        assert_eq!(parse_address("C:"), Addr::Path(PathBuf::from("C:\\")));
        assert_eq!(parse_address("\"/tmp\""), Addr::Path(PathBuf::from("/tmp")));
    }

    #[test]
    fn kinds() {
        assert_eq!(kind_of("a.png", false), "PNG File");
        assert_eq!(kind_of("Makefile", false), "File");
        assert_eq!(kind_of(".gitignore", false), "File");
        assert_eq!(kind_of("x.y", true), "File folder");
    }

    #[test]
    fn unique_and_copy_move() {
        let base = std::env::temp_dir().join(format!("explorust-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("src/sub")).unwrap();
        fs::write(base.join("src/a.txt"), "hello").unwrap();
        fs::write(base.join("src/sub/b.txt"), "world").unwrap();

        assert_eq!(unique_numbered(&base, "New folder", true), base.join("New folder"));
        fs::create_dir(base.join("New folder")).unwrap();
        assert_eq!(unique_numbered(&base, "New folder", true), base.join("New folder (2)"));

        assert_eq!(unique_copy(&base.join("src"), "a.txt", false), base.join("src/a - Copy.txt"));

        copy_recursive(&base.join("src"), &base.join("dst")).unwrap();
        assert_eq!(fs::read_to_string(base.join("dst/sub/b.txt")).unwrap(), "world");
        assert!(copy_recursive(&base.join("src"), &base.join("src/inner")).is_err());

        move_path(&base.join("dst"), &base.join("moved")).unwrap();
        assert!(!base.join("dst").exists());
        assert!(base.join("moved/a.txt").exists());

        let mut list = list_dir(&base, false).unwrap();
        sort_entries(&mut list, SortKey::Name, true);
        assert!(list.iter().all(|e| e.is_dir));
        assert_eq!(list[0].name, "moved");
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn drop_rules() {
        let p = |s: &str| PathBuf::from(s);
        let one = [p("/a/x.txt")];
        assert_eq!(drop_moves(&one, &p("/b"), false, false), Some(true));
        assert_eq!(drop_moves(&one, &p("/b"), true, false), Some(false));
        assert_eq!(drop_moves(&one, &p("/a"), false, false), None);
        assert_eq!(drop_moves(&one, &p("/a"), true, false), Some(false));
        // a folder can't go into itself or its own sub-folders
        assert_eq!(drop_moves(&[p("/a")], &p("/a"), false, false), None);
        assert_eq!(drop_moves(&[p("/a")], &p("/a/b"), true, false), None);
        assert_eq!(drop_moves(&[], &p("/b"), false, false), None);
        if cfg!(windows) {
            assert_eq!(drop_moves(&[p("C:\\x")], &p("D:\\"), false, false), Some(false));
            assert_eq!(drop_moves(&[p("C:\\x")], &p("D:\\"), false, true), Some(true));
        }
    }

    #[test]
    fn transfer_keeps_existing_files() {
        let base = std::env::temp_dir().join(format!("explorust-transfer-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("to")).unwrap();
        fs::write(base.join("a.txt"), "new").unwrap();
        fs::write(base.join("to/a.txt"), "old").unwrap();
        let (done, errors) = transfer(&[base.join("a.txt"), base.join("missing")], &base.join("to"), true);
        assert_eq!(done, vec![base.join("to/a (2).txt")]);
        assert_eq!(errors.len(), 1);
        assert!(!base.join("a.txt").exists());
        assert_eq!(fs::read_to_string(base.join("to/a.txt")).unwrap(), "old");
        let (done, errors) = transfer(&done, &base.join("to"), false);
        assert_eq!(done.len(), 1);
        assert!(errors.is_empty() && base.join("to/a (2).txt").exists());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn crumbs() {
        let c = breadcrumbs(Path::new("/usr/local/bin"));
        let labels: Vec<_> = c.iter().map(|x| x.0.as_str()).collect();
        assert_eq!(labels, vec!["/", "usr", "local", "bin"]);
    }
}

#[cfg(test)]
mod bench {
    use super::*;
    #[test]
    #[ignore]
    fn big_dir_speed() {
        let t = std::time::Instant::now();
        let mut v = list_dir(Path::new("/tmp/big"), false).unwrap();
        let t_list = t.elapsed();
        let t = std::time::Instant::now();
        sort_entries(&mut v, SortKey::Name, true);
        let t_sort = t.elapsed();
        eprintln!("entries={} list={:?} sort={:?}", v.len(), t_list, t_sort);
    }
}
