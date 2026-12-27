//! Search below a folder, or on all drives, on background threads.

use crate::fsops::{self, Entry};
use crate::{App, Location};
use eframe::egui;
use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

pub(crate) const LIMIT: usize = 5000;
/// Typing goes on: do not start for every letter
const DELAY: Duration = Duration::from_millis(200);
const BATCH: Duration = Duration::from_millis(150);

/// Runs until it is dropped or finished.
pub(crate) struct Search {
    rx: mpsc::Receiver<Vec<Entry>>,
    stop: Arc<AtomicBool>,
    found: Arc<AtomicUsize>,
    pub(crate) running: bool,
}

impl Drop for Search {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

impl Search {
    /// `roots`: folders to search, all drives when empty. `known` is on screen already.
    fn start(ctx: &egui::Context, roots: Vec<PathBuf>, known: HashSet<PathBuf>, query: String, hidden: bool) -> Search {
        let (tx, rx) = mpsc::channel();
        let s = Search { rx, stop: Default::default(), found: Default::default(), running: true };
        let (stop, found, ctx) = (s.stop.clone(), s.found.clone(), ctx.clone());
        std::thread::spawn(move || {
            std::thread::sleep(DELAY);
            if stop.load(Relaxed) {
                return;
            }
            let roots = if roots.is_empty() { fsops::list_drives().into_iter().map(|d| d.mount).collect() } else { roots };
            // every drive on its own, so a slow one does not hold up the others
            std::thread::scope(|threads| {
                for root in roots {
                    let (tx, stop, found, ctx, known, query) = (tx.clone(), &stop, &found, &ctx, &known, &query);
                    threads.spawn(move || walk(root, known, query, hidden, stop, found, &|batch| {
                        let _ = tx.send(batch);
                        ctx.request_repaint();
                    }));
                }
            });
            drop(tx);
            ctx.request_repaint();
        });
        s
    }

    pub(crate) fn limited(&self) -> bool {
        self.found.load(Relaxed) >= LIMIT
    }
}

/// Nearby folders first. Links are listed but not followed, they could lead in circles.
fn walk(root: PathBuf, known: &HashSet<PathBuf>, query: &str, hidden: bool, stop: &AtomicBool, found: &AtomicUsize, send: &dyn Fn(Vec<Entry>)) {
    let mut folders = VecDeque::from([root]);
    let mut batch = Vec::new();
    let mut sent = Instant::now();
    while let Some(dir) = folders.pop_front() {
        let Ok(list) = std::fs::read_dir(&dir) else { continue };
        for ent in list.flatten() {
            if stop.load(Relaxed) {
                return;
            }
            let Ok(meta) = ent.metadata() else { continue };
            let path = ent.path();
            if !hidden && fsops::is_hidden(&path, &meta) {
                continue;
            }
            let name = ent.file_name().to_string_lossy().into_owned();
            if fsops::name_matches(&name, query) && !known.contains(&path) {
                let entry = if meta.file_type().is_symlink() {
                    fsops::entry_for(path.clone())
                } else {
                    let size = if meta.is_dir() { 0 } else { meta.len() };
                    Some(Entry::new(name, path.clone(), meta.is_dir(), size, meta.modified().ok()))
                };
                if let Some(e) = entry {
                    if found.fetch_add(1, Relaxed) >= LIMIT {
                        send(batch);
                        return;
                    }
                    batch.push(e);
                }
            }
            if meta.is_dir() {
                folders.push_back(path);
            }
        }
        if !batch.is_empty() && sent.elapsed() > BATCH {
            send(std::mem::take(&mut batch));
            sent = Instant::now();
        }
    }
    send(batch);
}

impl App {
    /// The list shows search results instead of the folder
    pub(crate) fn searching(&self) -> bool {
        self.base.is_some()
    }

    /// False only for the overview of "This PC", which is no list of files
    pub(crate) fn listing(&self) -> bool {
        self.loc != Location::ThisPc || self.searching()
    }

    /// Starts, updates and ends the search; call once per frame.
    pub(crate) fn update_search(&mut self) {
        let query = self.search.trim().to_lowercase();
        if query != self.searched || self.search_again {
            self.search_again = false;
            self.finder = None;
            if query.is_empty() {
                if let Some(base) = self.base.take() {
                    self.entries = base;
                }
            } else {
                let base = self.base.take().unwrap_or_else(|| std::mem::take(&mut self.entries));
                self.entries = base.clone();
                let roots = match &self.loc {
                    Location::Dir(d) => vec![d.clone()],
                    Location::Quick => dirs::home_dir().into_iter().collect(),
                    Location::ThisPc => vec![],
                };
                let known = base.iter().map(|e| e.path.clone()).collect();
                self.finder = Some(Search::start(&self.ctx, roots, known, query.clone(), self.show_hidden));
                self.base = Some(base);
            }
            fsops::sort_entries(&mut self.entries, self.sort_key, self.sort_asc);
            self.searched = query;
            self.vis_dirty = true;
        }
        let Some(finder) = &mut self.finder else { return };
        let mut new = Vec::new();
        while finder.running {
            match finder.rx.try_recv() {
                Ok(batch) => new.extend(batch),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    finder.running = false;
                    self.status_dirty = true;
                }
            }
        }
        if !new.is_empty() {
            self.entries.extend(new);
            fsops::sort_entries(&mut self.entries, self.sort_key, self.sort_asc);
            self.vis_dirty = true;
        }
    }
}
