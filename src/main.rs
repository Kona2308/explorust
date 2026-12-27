#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod dnd;
mod exchange;
mod fsops;
mod lan;
mod lan_ui;
mod lang;
mod search;
mod standard;
mod theme;
#[cfg(test)]
mod ui_tests;
mod view;
mod win;

use eframe::egui::{self, Key, Vec2};
use fsops::{DriveInfo, Entry, SortKey};
use lang::tr;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use win::Icons;

const APP_NAME: &str = "Explorust";

// ------------------------------------------------------------------ types
#[derive(Clone, PartialEq, Debug)]
enum Location {
    ThisPc,
    /// Frequent folders and recent files
    Quick,
    Dir(PathBuf),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum View {
    Details,
    Medium,
    Large,
    ExtraLarge,
}

enum Cmd {
    Go(Location),
    Back,
    Forward,
    Up,
    Refresh,
    NewFolder,
    NewText,
    Cut,
    Copy,
    Paste,
    Rename,
    Delete,
    SelectAll,
    SelectOnly(PathBuf),
    SelectRange(PathBuf),
    /// Arrow keys: distance in items, and whether Shift extends the selection
    MoveCursor(isize, bool),
    InvertSelection,
    CopyPath,
    Properties,
    OpenNetwork,
    /// Window for sending files to another PC
    Lan,
    /// open folders and Win+E with this program
    Standard(bool),
    Toggle(PathBuf),
    ClearSelection,
    Open(PathBuf),
    EditAddress,
    /// Drag of an item: takes the whole selection when the item belongs to it
    StartDrag(PathBuf),
    DragOut(Vec<PathBuf>),
    Transfer(exchange::Dropped),
    SetSort(SortKey, Option<bool>),
}

struct RenameState {
    path: PathBuf,
    text: String,
    fresh: bool,
    is_dir: bool,
}

struct App {
    loc: Location,
    back: Vec<Location>,
    fwd: Vec<Location>,
    entries: Vec<Entry>,
    drives: Vec<DriveInfo>,
    known: Vec<(String, PathBuf)>,
    onedrive: Option<(String, PathBuf)>,
    selected: HashSet<PathBuf>,
    sort_key: SortKey,
    sort_asc: bool,
    search: String,
    editing_addr: bool,
    addr_fresh: bool,
    addr_text: String,
    clipboard: Option<(Vec<PathBuf>, bool)>,
    rename: Option<RenameState>,
    confirm_delete: Option<Vec<PathBuf>>,
    error: Option<String>,
    view: View,
    compact: bool,
    show_hidden: bool,
    pc_open: bool,
    groups_open: [bool; 2],
    /// widths of the name, date, type and size columns
    cols: [f32; 4],
    grid_cols: usize,
    anchor: Option<PathBuf>,
    cursor: Option<PathBuf>,
    scroll_to: Option<usize>,
    sub_cache: Option<(Location, Vec<(String, PathBuf)>)>,
    icons: Icons,
    show_preview: bool,
    preview_text: Option<(PathBuf, String)>,
    cmds: Vec<Cmd>,
    title_gen: u32,
    // --- performance caches
    ctx: egui::Context,
    visible: Vec<usize>,
    vis_dirty: bool,
    last_search: String,
    /// Folder content while the list shows search results
    base: Option<Vec<Entry>>,
    finder: Option<search::Search>,
    searched: String,
    search_again: bool,
    nav_gen: u32,
    crumbs: Vec<(String, Location)>,
    status_text: String,
    status_sel: String,
    status_dirty: bool,
    sel_entry: Option<Entry>,
    drive_rx: Option<mpsc::Receiver<Vec<DriveInfo>>>,
    quick_rx: Option<mpsc::Receiver<Vec<Entry>>>,
    // --- clipboard, dragging, background copies
    window: isize,
    clip_version: u32,
    drops: exchange::Shared,
    /// folders on screen that accept files; rebuilt every frame
    zones: Vec<(egui::Rect, PathBuf)>,
    drop_hover: Option<PathBuf>,
    drag: Option<Vec<PathBuf>>,
    band: Option<dnd::Band>,
    band_start: bool,
    band_scroll: Option<f32>,
    jobs: Vec<mpsc::Receiver<(PathBuf, Vec<PathBuf>, Vec<String>)>>,
    lan: lan_ui::Lan,
}

/// Last part of a path, or the path itself for a drive root.
fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| p.to_string_lossy().trim_end_matches(['\\', '/']).to_string())
}

fn not_found(p: &Path) -> String {
    match tr("en", "de") {
        "de" => format!("\"{}\" wurde nicht gefunden. Überprüfen Sie die Schreibweise.", p.display()),
        _ => format!("Can't find '{}'. Check the spelling and try again.", p.display()),
    }
}

fn friendly_error(e: &std::io::Error, p: &Path) -> String {
    match e.kind() {
        std::io::ErrorKind::PermissionDenied => {
            format!("{}\n\n{}", tr("Access is denied.", "Zugriff verweigert."), p.display())
        }
        std::io::ErrorKind::NotFound => not_found(p),
        _ => format!("{}\n\n{}", p.display(), e),
    }
}

// ------------------------------------------------------------------ app
impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut app = Self::build(&cc.egui_ctx, win::style_title_bar(cc));
        // "explorust.exe <folder>" opens that folder
        if let Some(p) = std::env::args_os().nth(1).map(PathBuf::from).and_then(standard::folder_arg) {
            app.go(Location::Dir(p));
            app.back.clear();
        }
        // Windows starts us inside the folder, which could then not be deleted or renamed
        if let Some(dir) = std::env::var_os("SystemRoot") {
            let _ = std::env::set_current_dir(dir);
        }
        app
    }

    /// `window` is the native handle; 0 (in tests) leaves clipboard and other windows alone.
    fn build(ctx: &egui::Context, window: isize) -> Self {
        theme::setup_fonts(ctx);
        theme::setup_style(ctx);
        let drops = exchange::Shared::default();
        exchange::accept_drops(window, ctx, &drops);
        egui_extras::install_image_loaders(ctx);
        let known: Vec<(String, PathBuf)> = [
            (tr("Pictures", "Bilder"), dirs::picture_dir()),
            ("Desktop", dirs::desktop_dir()),
            (tr("Documents", "Dokumente"), dirs::document_dir()),
            ("Downloads", dirs::download_dir()),
            (tr("Music", "Musik"), dirs::audio_dir()),
            ("Videos", dirs::video_dir()),
        ]
        .into_iter()
        .filter_map(|(n, p)| p.filter(|p| p.is_dir()).map(|p| (n.to_string(), p)))
        .collect();
        let onedrive = std::env::var_os("OneDrive")
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
            .map(|p| {
                let name = file_name(&p);
                (if name == "OneDrive" { "OneDrive - Personal".to_string() } else { name }, p)
            });
        let mut app = App {
            loc: Location::ThisPc,
            back: vec![],
            fwd: vec![],
            entries: vec![],
            drives: vec![],
            known,
            onedrive,
            selected: HashSet::new(),
            sort_key: SortKey::Name,
            sort_asc: true,
            search: String::new(),
            editing_addr: false,
            addr_fresh: false,
            addr_text: String::new(),
            clipboard: None,
            rename: None,
            confirm_delete: None,
            error: None,
            view: View::Details,
            compact: true,
            show_hidden: false,
            pc_open: true,
            groups_open: [true; 2],
            cols: [270.0, 144.0, 120.0, 80.0],
            grid_cols: 1,
            anchor: None,
            cursor: None,
            scroll_to: None,
            sub_cache: None,
            icons: Icons::new(ctx),
            show_preview: true,
            preview_text: None,
            cmds: vec![],
            title_gen: u32::MAX,
            ctx: ctx.clone(),
            visible: vec![],
            vis_dirty: true,
            last_search: String::new(),
            base: None,
            finder: None,
            searched: String::new(),
            search_again: false,
            nav_gen: 0,
            crumbs: vec![],
            status_text: String::new(),
            status_sel: String::new(),
            status_dirty: true,
            sel_entry: None,
            drive_rx: None,
            quick_rx: None,
            window,
            clip_version: 0,
            drops,
            zones: vec![],
            drop_hover: None,
            drag: None,
            band: None,
            band_start: false,
            band_scroll: None,
            jobs: vec![],
            lan: Default::default(),
        };
        app.rebuild_crumbs();
        app.request_drives();
        app
    }

    /// Disk information can be slow (sleeping disks, card readers, network drives),
    /// so it is collected on a worker thread and never blocks the UI.
    fn request_drives(&mut self) {
        if self.drive_rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let drives = fsops::list_drives();
            let _ = tx.send(drives);
            ctx.request_repaint();
        });
        self.drive_rx = Some(rx);
    }

    fn poll_drives(&mut self) {
        let res = self.drive_rx.as_ref().map(|rx| rx.try_recv());
        match res {
            Some(Ok(d)) => {
                self.drives = d;
                self.drive_rx = None;
                self.status_dirty = true;
                self.rebuild_crumbs(); // drive names are known now
            }
            Some(Err(mpsc::TryRecvError::Disconnected)) => self.drive_rx = None,
            _ => {}
        }
    }

    /// Quick access may point at sleeping or network drives, so it is read on a worker thread too.
    fn request_quick(&mut self) {
        let (tx, rx) = mpsc::channel();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let mut list: Vec<Entry> = win::quick_access().into_iter().filter_map(fsops::entry_for).collect();
            list.sort_by_key(|e| !e.is_dir); // stable: keeps the order Windows uses
            let _ = tx.send(list);
            ctx.request_repaint();
        });
        self.quick_rx = Some(rx);
    }

    fn poll_quick(&mut self) {
        let Some(list) = self.quick_rx.as_ref().and_then(|rx| rx.try_recv().ok()) else { return };
        self.quick_rx = None;
        if self.loc == Location::Quick {
            self.entries = list;
            self.base = None;
            self.search_again = true;
            self.vis_dirty = true;
        }
    }

    pub(crate) fn loc_name(&self, loc: &Location) -> String {
        match loc {
            Location::ThisPc => tr("This PC", "Dieser PC").to_string(),
            Location::Quick => tr("Quick access", "Schnellzugriff").to_string(),
            Location::Dir(p) => self
                .known
                .iter()
                .find(|(_, k)| k == p)
                .map(|(n, _)| n.clone())
                .or_else(|| self.drives.iter().find(|d| d.mount == *p).map(|d| d.title.clone()))
                .unwrap_or_else(|| file_name(p)),
        }
    }

    /// Name the shell knows the current location by; used for its icon.
    pub(crate) fn loc_source(&self) -> String {
        match &self.loc {
            Location::ThisPc => win::SHELL_PC.to_string(),
            Location::Quick => win::SHELL_QUICK.to_string(),
            Location::Dir(p) => p.to_string_lossy().to_string(),
        }
    }

    /// Entry of the navigation pane that contains the current folder.
    pub(crate) fn nav_target(&self) -> Option<PathBuf> {
        let cur = self.current_dir()?;
        self.known
            .iter()
            .map(|(_, p)| p)
            .chain(self.onedrive.iter().map(|(_, p)| p))
            .chain(self.drives.iter().map(|d| &d.mount))
            .filter(|p| cur.starts_with(p))
            .max_by_key(|p| p.components().count())
            .cloned()
    }

    fn rebuild_crumbs(&mut self) {
        let mut crumbs = vec![Location::ThisPc];
        match &self.loc {
            Location::ThisPc => {}
            Location::Quick => crumbs = vec![Location::Quick],
            Location::Dir(p) => {
                // like Windows: "This PC > Documents > ..." instead of "C: > Users > ..."
                let root = self
                    .known
                    .iter()
                    .map(|(_, k)| k)
                    .filter(|k| p.starts_with(k))
                    .max_by_key(|k| k.components().count());
                let parts = fsops::breadcrumbs(p).into_iter().map(|(_, pb)| pb);
                crumbs.extend(
                    parts
                        .filter(|pb| root.is_none_or(|r| pb.starts_with(r)))
                        .map(Location::Dir),
                );
            }
        }
        self.crumbs = crumbs.into_iter().map(|l| (self.loc_name(&l), l)).collect();
    }

    fn recompute_visible(&mut self) {
        let q = self.search.trim().to_lowercase();
        self.visible.clear();
        if q.is_empty() {
            self.visible.extend(0..self.entries.len());
        } else {
            for (i, e) in self.entries.iter().enumerate() {
                if fsops::name_matches(&e.name, &q) {
                    self.visible.push(i);
                }
            }
        }
        // Never keep hidden items selected: Delete/Cut/Copy must only touch what is on screen.
        if !q.is_empty() && !self.selected.is_empty() {
            let shown: HashSet<&PathBuf> = self
                .visible
                .iter()
                .filter_map(|&i| self.entries.get(i))
                .map(|e| &e.path)
                .collect();
            self.selected.retain(|p| shown.contains(p));
        }
        if let Some(st) = &self.rename {
            let shown = self.visible.iter().any(|&i| self.entries[i].path == st.path);
            if !shown {
                self.rename = None;
            }
        }
        self.last_search.clone_from(&self.search);
        self.vis_dirty = false;
        self.status_dirty = true;
    }

    /// Status text and single-selection info are only rebuilt when something changed,
    /// never once per frame.
    fn recompute_status(&mut self) {
        let total = match self.loc {
            Location::ThisPc if !self.searching() => self.known.len() + self.drives.len(),
            _ => self.visible.len(),
        };
        self.status_text = fsops::fmt_items(total);
        self.status_sel.clear();
        self.sel_entry = None;
        self.status_dirty = false;
        let n = self.selected.len();
        if n == 0 {
            return;
        }
        self.status_sel = format!("{} {}", fsops::fmt_items(n), tr("selected", "ausgewählt"));
        let chosen: Vec<&Entry> = self.entries.iter().filter(|e| self.selected.contains(&e.path)).collect();
        if !chosen.is_empty() && chosen.iter().all(|e| !e.is_dir) {
            let size = chosen.iter().map(|e| e.size).sum();
            self.status_sel.push_str(&format!(" ({})", fsops::fmt_capacity(size)));
        }
        if let [one] = chosen.as_slice() {
            self.sel_entry = Some((*one).clone());
        }
    }

    fn current_dir(&self) -> Option<&Path> {
        match &self.loc {
            Location::Dir(p) => Some(p.as_path()),
            _ => None,
        }
    }

    fn load(&mut self, loc: &Location) -> Result<(), String> {
        match loc {
            Location::ThisPc => {
                self.request_drives();
                self.entries.clear();
            }
            Location::Quick => {
                self.entries.clear();
                self.request_quick();
            }
            Location::Dir(p) => {
                let mut e = fsops::list_dir(p, self.show_hidden).map_err(|er| friendly_error(&er, p))?;
                fsops::sort_entries(&mut e, self.sort_key, self.sort_asc);
                self.entries = e;
            }
        }
        // a search goes on with the new content
        self.base = None;
        self.search_again = true;
        self.vis_dirty = true;
        Ok(())
    }

    fn reload(&mut self) {
        let loc = self.loc.clone();
        if let Err(e) = self.load(&loc) {
            self.error = Some(e);
            // folder vanished: fall back to This PC
            self.entries.clear();
            self.loc = Location::ThisPc;
            self.vis_dirty = true;
            self.rebuild_crumbs();
            self.request_drives();
        }
        let existing: HashSet<PathBuf> = self.entries.iter().map(|e| e.path.clone()).collect();
        if self.current_dir().is_some() {
            self.selected.retain(|p| existing.contains(p));
        }
        self.preview_text = None;
        self.sub_cache = None;
        self.status_dirty = true;
    }

    fn after_move(&mut self) {
        self.nav_gen = self.nav_gen.wrapping_add(1);
        self.rebuild_crumbs();
        self.status_dirty = true;
        self.sub_cache = None;
        self.anchor = None;
        self.cursor = None;
        self.scroll_to = None;
        self.selected.clear();
        self.search.clear();
        self.editing_addr = false;
        self.preview_text = None;
        self.rename = None;
    }

    fn go(&mut self, loc: Location) {
        if loc == self.loc {
            self.reload();
            return;
        }
        match self.load(&loc) {
            Ok(()) => {
                let old = std::mem::replace(&mut self.loc, loc);
                self.back.push(old);
                self.fwd.clear();
                self.after_move();
            }
            Err(e) => {
                // restore listing of current location
                let cur = self.loc.clone();
                let _ = self.load(&cur);
                self.error = Some(e);
            }
        }
    }

    fn go_back(&mut self) {
        if let Some(target) = self.back.last().cloned() {
            match self.load(&target) {
                Ok(()) => {
                    self.back.pop();
                    let old = std::mem::replace(&mut self.loc, target);
                    self.fwd.push(old);
                    self.after_move();
                }
                Err(e) => {
                    let cur = self.loc.clone();
                    let _ = self.load(&cur);
                    self.error = Some(e);
                }
            }
        }
    }

    fn go_forward(&mut self) {
        if let Some(target) = self.fwd.last().cloned() {
            match self.load(&target) {
                Ok(()) => {
                    self.fwd.pop();
                    let old = std::mem::replace(&mut self.loc, target);
                    self.back.push(old);
                    self.after_move();
                }
                Err(e) => {
                    let cur = self.loc.clone();
                    let _ = self.load(&cur);
                    self.error = Some(e);
                }
            }
        }
    }

    fn go_up(&mut self) {
        if let Location::Dir(p) = &self.loc {
            let target = match p.parent() {
                Some(par) if !par.as_os_str().is_empty() => Location::Dir(par.to_path_buf()),
                _ => Location::ThisPc,
            };
            self.go(target);
        }
    }

    fn selected_paths(&self) -> Vec<PathBuf> {
        self.entries
            .iter()
            .filter(|e| self.selected.contains(&e.path))
            .map(|e| e.path.clone())
            .collect()
    }

    fn single_selection(&self) -> Option<PathBuf> {
        if self.selected.len() == 1 {
            self.selected.iter().next().cloned()
        } else {
            None
        }
    }

    fn start_rename(&mut self) {
        if self.current_dir().is_none() {
            return;
        }
        if let Some(p) = self.single_selection() {
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            self.scroll_to = self.index_of(&p);
            let is_dir = p.is_dir();
            self.rename = Some(RenameState { path: p, text: name, fresh: true, is_dir });
        }
    }

    fn finish_rename(&mut self, st: RenameState) {
        let new_name = st.text.trim().to_string();
        let old_name = st
            .path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if new_name == old_name {
            return;
        }
        if let Err(e) = fsops::validate_name(&new_name) {
            self.error = Some(e);
            return;
        }
        let Some(parent) = st.path.parent() else { return };
        let target = parent.join(&new_name);
        if target.exists() && !old_name.eq_ignore_ascii_case(&new_name) {
            self.error = Some(match tr("en", "de") {
                "de" => format!("Hier ist bereits ein Element mit dem Namen \"{new_name}\" vorhanden."),
                _ => format!("A file or folder named '{new_name}' already exists here."),
            });
            return;
        }
        match std::fs::rename(&st.path, &target) {
            Ok(()) => {
                self.reload();
                self.selected.clear();
                self.selected.insert(target);
            }
            Err(e) => self.error = Some(friendly_error(&e, &st.path)),
        }
    }

    fn new_item(&mut self, folder: bool) {
        let Some(dir) = self.current_dir().map(|d| d.to_path_buf()) else { return };
        let (name, is_dir) = if folder {
            (tr("New folder", "Neuer Ordner"), true)
        } else {
            (tr("New Text Document.txt", "Neues Textdokument.txt"), false)
        };
        let path = fsops::unique_numbered(&dir, name, is_dir);
        let res = if folder {
            std::fs::create_dir(&path)
        } else {
            std::fs::File::create(&path).map(|_| ())
        };
        match res {
            Ok(()) => {
                self.search.clear();
                self.reload();
                self.selected.clear();
                self.selected.insert(path.clone());
                let text = path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                self.recompute_visible();
                self.scroll_to = self.index_of(&path);
                self.rename = Some(RenameState { path, text, fresh: true, is_dir: folder });
            }
            Err(e) => self.error = Some(friendly_error(&e, &dir)),
        }
    }

    /// Takes over files that another program put on the clipboard.
    fn sync_clipboard(&mut self) {
        let version = exchange::clipboard_version();
        if version != self.clip_version {
            self.clip_version = version;
            self.clipboard = exchange::clipboard_files(self.window);
        }
    }

    fn paste(&mut self) {
        self.sync_clipboard();
        let Some(dir) = self.current_dir().map(|d| d.to_path_buf()) else { return };
        let Some((paths, cut)) = self.clipboard.clone() else { return };
        if paths.iter().any(|p| dir.starts_with(p)) {
            self.error = Some(
                tr("A folder can't be pasted into itself.", "Ein Ordner kann nicht in sich selbst eingefügt werden.")
                    .to_string(),
            );
            return;
        }
        if cut {
            // cut files can be pasted only once
            self.clipboard = None;
            exchange::clear_clipboard(self.window);
        }
        self.transfer(exchange::Dropped { paths, target: dir, moves: cut });
    }

    fn delete_confirmed(&mut self, paths: Vec<PathBuf>) {
        let mut errors = Vec::new();
        for p in &paths {
            if let Err(e) = trash::delete(p) {
                errors.push(format!(
                    "{}: {}",
                    p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
                    e
                ));
            }
        }
        self.reload();
        self.selected.clear();
        if !errors.is_empty() {
            self.error = Some(format!(
                "{}\n{}",
                tr("Couldn't delete everything:", "Es konnte nicht alles gelöscht werden:"),
                errors.join("\n")
            ));
        }
    }

    fn open_path(&mut self, p: PathBuf) {
        if p.is_dir() {
            self.go(Location::Dir(p));
        } else if self.window == 0 {
            // tests never start other programs
        } else if let Err(e) = opener::open(&p) {
            self.error = Some(format!(
                "{}\n{}\n\n{}",
                tr("Couldn't open", "Konnte nicht geöffnet werden:"),
                p.display(),
                e
            ));
        }
    }

    fn index_of(&self, p: &Path) -> Option<usize> {
        self.visible.iter().position(|&i| self.entries.get(i).is_some_and(|e| e.path == p))
    }

    /// Shift+click: selects everything between the last clicked item and `p`.
    fn select_range(&mut self, p: PathBuf) {
        let Some(to) = self.index_of(&p) else { return };
        let from = self.anchor.as_ref().and_then(|a| self.index_of(a)).unwrap_or(to);
        self.selected = self.visible[from.min(to)..=from.max(to)]
            .iter()
            .map(|&i| self.entries[i].path.clone())
            .collect();
        if self.anchor.is_none() {
            self.anchor = Some(p.clone());
        }
        self.cursor = Some(p);
    }

    fn move_cursor(&mut self, delta: isize, extend: bool) {
        if self.visible.is_empty() {
            return;
        }
        let last = self.visible.len() - 1;
        let to = match self.cursor.as_ref().and_then(|c| self.index_of(c)) {
            Some(i) => i.saturating_add_signed(delta).min(last),
            None if delta == isize::MAX => last,
            None => 0,
        };
        let p = self.entries[self.visible[to]].path.clone();
        self.scroll_to = Some(to);
        self.run(if extend { Cmd::SelectRange(p) } else { Cmd::SelectOnly(p) });
    }

    fn run(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Go(l) => self.go(l),
            Cmd::Back => self.go_back(),
            Cmd::Forward => self.go_forward(),
            Cmd::Up => self.go_up(),
            Cmd::Refresh => {
                self.icons.refresh();
                self.reload();
                self.request_drives();
            }
            Cmd::NewFolder => self.new_item(true),
            Cmd::NewText => self.new_item(false),
            Cmd::Cut | Cmd::Copy => {
                let cut = matches!(cmd, Cmd::Cut);
                let paths = self.selected_paths();
                if !paths.is_empty() && self.current_dir().is_some() {
                    if exchange::set_clipboard_files(self.window, &paths, cut) {
                        self.clip_version = exchange::clipboard_version();
                        self.clipboard = Some((paths, cut));
                    } else {
                        let text = tr("The clipboard is in use by another program.", "Die Zwischenablage wird gerade von einem anderen Programm benutzt.");
                        self.error = Some(text.to_string());
                    }
                }
            }
            Cmd::Paste => self.paste(),
            Cmd::Rename => self.start_rename(),
            Cmd::Delete => {
                let paths = self.selected_paths();
                if !paths.is_empty() && self.current_dir().is_some() {
                    self.confirm_delete = Some(paths);
                }
            }
            Cmd::SelectAll => {
                if self.vis_dirty {
                    self.recompute_visible();
                }
                self.selected = self
                    .visible
                    .iter()
                    .filter_map(|&i| self.entries.get(i))
                    .map(|e| e.path.clone())
                    .collect();
            }
            Cmd::SelectOnly(p) => {
                self.selected.clear();
                self.anchor = Some(p.clone());
                self.cursor = Some(p.clone());
                self.selected.insert(p);
            }
            Cmd::SelectRange(p) => self.select_range(p),
            Cmd::MoveCursor(delta, extend) => self.move_cursor(delta, extend),
            Cmd::InvertSelection => {
                self.selected = self
                    .visible
                    .iter()
                    .filter_map(|&i| self.entries.get(i))
                    .filter(|e| !self.selected.contains(&e.path))
                    .map(|e| e.path.clone())
                    .collect();
            }
            Cmd::CopyPath => {
                let list: Vec<String> = self.selected.iter().map(|p| format!("\"{}\"", p.display())).collect();
                self.ctx.copy_text(list.join("\r\n"));
            }
            Cmd::Properties => {
                let target = self.single_selection().or_else(|| self.current_dir().map(Path::to_path_buf));
                if let Some(p) = target {
                    if !win::show_properties(&p) {
                        self.error = Some(not_found(&p));
                    }
                }
            }
            Cmd::Lan => self.open_lan(),
            // tests leave the settings of Windows alone
            Cmd::Standard(on) if self.window != 0 => {
                if let Err(e) = standard::set(on) {
                    self.error = Some(e);
                }
            }
            Cmd::Standard(_) => {}
            Cmd::OpenNetwork => {
                // browsing the network is left to Windows itself
                if let Err(e) = std::process::Command::new("explorer.exe").arg("shell:NetworkPlacesFolder").spawn() {
                    self.error = Some(e.to_string());
                }
            }
            Cmd::Toggle(p) => {
                self.anchor = Some(p.clone());
                self.cursor = Some(p.clone());
                if !self.selected.remove(&p) {
                    self.selected.insert(p);
                }
            }
            Cmd::ClearSelection => self.selected.clear(),
            Cmd::Open(p) => self.open_path(p),
            Cmd::EditAddress => {
                self.addr_text = match &self.loc {
                    Location::Dir(p) => p.to_string_lossy().to_string(),
                    other => self.loc_name(other),
                };
                self.editing_addr = true;
                self.addr_fresh = true;
            }
            Cmd::StartDrag(p) => {
                if !self.selected.contains(&p) {
                    self.run(Cmd::SelectOnly(p));
                }
                self.drag = Some(self.selected_paths());
            }
            Cmd::DragOut(paths) => {
                exchange::drag_out(self.window, &paths);
                self.reload();
            }
            Cmd::Transfer(job) => self.transfer(job),
            Cmd::SetSort(k, asc) => {
                match asc {
                    Some(a) => {
                        self.sort_key = k;
                        self.sort_asc = a;
                    }
                    None => {
                        if self.sort_key == k {
                            self.sort_asc = !self.sort_asc;
                        } else {
                            self.sort_key = k;
                            self.sort_asc = true;
                        }
                    }
                }
                fsops::sort_entries(&mut self.entries, self.sort_key, self.sort_asc);
                if let Some(base) = &mut self.base {
                    fsops::sort_entries(base, self.sort_key, self.sort_asc);
                }
                self.vis_dirty = true;
            }
        }
    }

    // -------------------------------------------------------------- keys
    fn handle_keys(&mut self, ctx: &egui::Context) {
        let paste_key = exchange::take_paste_key();
        if self.rename.is_some() || self.confirm_delete.is_some() || self.error.is_some() {
            return;
        }
        if ctx.wants_keyboard_input() {
            return;
        }
        let (copy, cut, paste, all, f2, del, f5, bs, enter, alt_l, alt_r, alt_u, addr, newf) = ctx.input(|i| {
            let cmdk = i.modifiers.command;
            let has = |f: fn(&egui::Event) -> bool| i.events.iter().any(f);
            (
                has(|e| matches!(e, egui::Event::Copy)) || (cmdk && i.key_pressed(Key::C)),
                has(|e| matches!(e, egui::Event::Cut)) || (cmdk && i.key_pressed(Key::X)),
                has(|e| matches!(e, egui::Event::Paste(_))) || (cmdk && i.key_pressed(Key::V)),
                cmdk && i.key_pressed(Key::A),
                i.key_pressed(Key::F2),
                i.key_pressed(Key::Delete),
                i.key_pressed(Key::F5),
                i.key_pressed(Key::Backspace),
                i.key_pressed(Key::Enter),
                i.modifiers.alt && i.key_pressed(Key::ArrowLeft),
                i.modifiers.alt && i.key_pressed(Key::ArrowRight),
                i.modifiers.alt && i.key_pressed(Key::ArrowUp),
                (cmdk && i.key_pressed(Key::L)) || (i.modifiers.alt && i.key_pressed(Key::D)),
                cmdk && i.modifiers.shift && i.key_pressed(Key::N),
            )
        });
        let step = self.grid_cols as isize;
        let (mv, shift) = ctx.input(|i| {
            let grid = step > 1;
            let mv = [
                (Key::ArrowDown, step),
                (Key::ArrowUp, -step),
                (Key::ArrowRight, if grid { 1 } else { 0 }),
                (Key::ArrowLeft, if grid { -1 } else { 0 }),
                (Key::Home, isize::MIN),
                (Key::End, isize::MAX),
            ]
            .into_iter()
            .find(|&(k, d)| d != 0 && !i.modifiers.alt && i.key_pressed(k))
            .map(|(_, d)| d);
            (mv, i.modifiers.shift)
        });
        let mut push = |c: Cmd| self.cmds.push(c);
        if let Some(d) = mv {
            push(Cmd::MoveCursor(d, shift));
        }
        if copy {
            push(Cmd::Copy);
        }
        if cut {
            push(Cmd::Cut);
        }
        if paste || paste_key {
            push(Cmd::Paste);
        }
        if all {
            push(Cmd::SelectAll);
        }
        if f2 {
            push(Cmd::Rename);
        }
        if del {
            push(Cmd::Delete);
        }
        if f5 {
            push(Cmd::Refresh);
        }
        if bs || alt_u {
            push(Cmd::Up);
        }
        if alt_l {
            push(Cmd::Back);
        }
        if alt_r {
            push(Cmd::Forward);
        }
        if addr {
            push(Cmd::EditAddress);
        }
        if newf {
            push(Cmd::NewFolder);
        }
        if enter {
            if let Some(p) = self.single_selection() {
                self.cmds.push(Cmd::Open(p));
            }
        }
    }

    fn update_title(&mut self, ctx: &egui::Context) {
        if self.title_gen == self.nav_gen {
            return;
        }
        self.title_gen = self.nav_gen;
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(self.loc_name(&self.loc)));
        self.icons.request_window_icon(&self.loc_source());
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.frame(ctx);
    }
}

impl App {
    fn frame(&mut self, ctx: &egui::Context) {
        self.poll_drives();
        self.poll_quick();
        self.icons.poll(ctx);
        self.poll_jobs(ctx);
        self.poll_lan(ctx);
        self.sync_clipboard();
        self.zones.clear();
        self.update_search();
        if self.vis_dirty || self.search != self.last_search {
            self.recompute_visible();
        }
        if self.status_dirty {
            self.recompute_status();
        }
        self.handle_keys(ctx);
        self.toolbar_ui(ctx);
        self.address_ui(ctx);
        self.status_ui(ctx);
        self.nav_ui(ctx);
        if self.show_preview {
            self.preview_ui(ctx);
        }
        self.content_ui(ctx);
        self.lan_ui(ctx);
        self.drag_ui(ctx);
        self.dialogs_ui(ctx);
        self.update_title(ctx);

        let cmds = std::mem::take(&mut self.cmds);
        let had = !cmds.is_empty();
        for c in cmds {
            self.run(c);
        }
        if had {
            self.status_dirty = true;
        }
        // one extra frame only when cached data changed; otherwise the app idles at 0% CPU
        if had || self.vis_dirty || self.status_dirty || self.search != self.last_search {
            ctx.request_repaint();
        }
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(APP_NAME)
            // no default icon: win.rs sets the one of the File Explorer
            .with_icon(egui::IconData::default())
            .with_inner_size(Vec2::new(1100.0, 660.0))
            .with_min_inner_size(Vec2::new(720.0, 400.0))
            // replaced by our own drop target, which knows the folder under the pointer
            .with_drag_and_drop(false),
        #[cfg(windows)]
        event_loop_builder: Some(Box::new(|builder| {
            use winit::platform::windows::EventLoopBuilderExtWindows;
            builder.with_msg_hook(|msg| {
                exchange::watch_paste_key(msg);
                false
            });
        })),
        ..Default::default()
    };
    eframe::run_native(APP_NAME, options, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}
