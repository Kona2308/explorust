//! Drives the real interface with mouse and keyboard events, without a window.

use crate::{App, View};
use eframe::egui::{self, pos2, vec2, Event, Key, Modifiers, PointerButton, Pos2, Rect};
use std::path::PathBuf;

const ALPHA: Pos2 = pos2(252.0, 151.0);
const BETA: Pos2 = pos2(252.0, 172.0);
const A_TXT: Pos2 = pos2(246.0, 193.0);
const C_TXT: Pos2 = pos2(246.0, 235.0);

struct Ui {
    app: App,
    ctx: egui::Context,
    dir: PathBuf,
    time: f64,
    keys: Modifiers,
}

impl Ui {
    /// Two folders and three files: Alpha, Beta, a.txt, b.txt, c.txt
    fn new(name: &str) -> Ui {
        let dir = std::env::temp_dir().join(format!("explorust-ui-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["Alpha", "Beta"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        for f in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(dir.join(f), f).unwrap();
        }
        let ctx = egui::Context::default();
        let app = App::build(&ctx, 0);
        let mut ui = Ui { app, ctx, dir: dir.clone(), time: 0.0, keys: Modifiers::NONE };
        ui.app.go(crate::Location::Dir(dir));
        ui.frames(3);
        ui
    }

    fn frame(&mut self, events: Vec<Event>) {
        self.time += 0.05;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1084.0, 621.0))),
            time: Some(self.time),
            modifiers: self.keys,
            events,
            ..Default::default()
        };
        let app = &mut self.app;
        let _ = self.ctx.run(input, |ctx| app.frame(ctx));
    }

    fn frames(&mut self, n: usize) {
        (0..n).for_each(|_| self.frame(vec![]));
    }

    fn button(&mut self, pos: Pos2, button: PointerButton, pressed: bool) {
        let modifiers = self.keys;
        self.frame(vec![Event::PointerButton { pos, button, pressed, modifiers }]);
    }

    fn click(&mut self, pos: Pos2) {
        self.frame(vec![Event::PointerMoved(pos)]);
        self.button(pos, PointerButton::Primary, true);
        self.button(pos, PointerButton::Primary, false);
        self.frames(2);
    }

    fn drag(&mut self, from: Pos2, to: Pos2) {
        self.frame(vec![Event::PointerMoved(from)]);
        self.button(from, PointerButton::Primary, true);
        for i in 1..=5 {
            self.frame(vec![Event::PointerMoved(from + (to - from) * (i as f32 / 5.0))]);
        }
    }

    fn release(&mut self, pos: Pos2) {
        self.button(pos, PointerButton::Primary, false);
        for _ in 0..200 {
            self.frames(1);
            if self.app.jobs.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        self.frames(2);
        assert!(self.app.jobs.is_empty());
        assert_eq!(self.app.error, None);
    }

    fn key(&mut self, key: Key) {
        for pressed in [true, false] {
            let modifiers = self.keys;
            self.frame(vec![Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }]);
        }
        self.frames(2);
    }

    fn selected(&self) -> Vec<String> {
        let mut v: Vec<String> = self.app.selected.iter().map(|p| crate::file_name(p)).collect();
        v.sort();
        v
    }

    fn has(&self, path: &str) -> bool {
        self.dir.join(path).exists()
    }
}

impl Drop for Ui {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn drag_file_into_folder() {
    let mut ui = Ui::new("drag");
    ui.drag(A_TXT, BETA);
    assert_eq!(ui.app.drop_hover, Some(ui.dir.join("Beta")));
    assert!(ui.has("a.txt"), "nothing happens before the button is released");
    ui.release(BETA);
    assert!(ui.has("Beta/a.txt") && !ui.has("a.txt"));
}

#[test]
fn drag_selection_with_ctrl_copies() {
    let mut ui = Ui::new("copy");
    ui.click(A_TXT);
    ui.keys = Modifiers::SHIFT;
    ui.click(C_TXT);
    assert_eq!(ui.selected(), ["a.txt", "b.txt", "c.txt"]);
    ui.keys = Modifiers::CTRL | Modifiers::COMMAND;
    ui.drag(A_TXT, ALPHA);
    ui.release(ALPHA);
    for f in ["a.txt", "b.txt", "c.txt"] {
        assert!(ui.has(f) && ui.has(&format!("Alpha/{f}")));
    }
}

#[test]
fn quick_clicks_on_two_files_open_nothing() {
    let mut ui = Ui::new("two");
    ui.click(ALPHA);
    ui.click(BETA);
    assert_eq!(ui.app.current_dir(), Some(ui.dir.as_path()));
    assert_eq!(ui.selected(), ["Beta"]);
}

#[test]
fn drag_cancelled_or_dropped_in_place() {
    let mut ui = Ui::new("cancel");
    ui.drag(A_TXT, BETA);
    ui.key(Key::Escape);
    ui.release(BETA);
    assert!(ui.has("a.txt") && !ui.has("Beta/a.txt"));
    // onto the empty part of its own folder
    ui.drag(A_TXT, pos2(400.0, 450.0));
    ui.release(pos2(400.0, 450.0));
    assert!(ui.has("a.txt") && !ui.has("a (2).txt"));
}

#[test]
fn selection_rectangle() {
    let mut ui = Ui::new("band");
    let start = pos2(600.0, 300.0);
    ui.drag(start, pos2(300.0, 210.0));
    assert_eq!(ui.selected(), ["b.txt", "c.txt"]);
    ui.frame(vec![Event::PointerMoved(pos2(300.0, 190.0))]);
    assert_eq!(ui.selected(), ["a.txt", "b.txt", "c.txt"]);
    ui.release(pos2(300.0, 190.0));
    assert_eq!(ui.selected().len(), 3, "the selection stays after releasing");
    assert!(ui.app.band.is_none());
    // the empty part of a row starts a rectangle too and moves nothing
    ui.click(pos2(400.0, 450.0));
    assert!(ui.selected().is_empty());
    ui.drag(pos2(450.0, 193.0), pos2(440.0, 172.0));
    assert_eq!(ui.selected(), ["Beta", "a.txt"]);
    ui.release(pos2(440.0, 172.0));
    assert!(ui.has("a.txt"));
}

#[test]
fn selection_rectangle_in_icon_view() {
    let mut ui = Ui::new("icons");
    ui.app.view = View::Large;
    ui.frames(2);
    ui.drag(pos2(690.0, 380.0), pos2(420.0, 200.0));
    assert_eq!(ui.selected(), ["a.txt", "b.txt"]);
    ui.release(pos2(420.0, 200.0));
}

#[test]
fn cut_files_are_pasted_once() {
    let mut ui = Ui::new("paste");
    ui.click(A_TXT);
    ui.keys = Modifiers::CTRL | Modifiers::COMMAND;
    ui.frame(vec![Event::Cut]);
    ui.keys = Modifiers::NONE;
    assert_eq!(ui.app.clipboard, Some((vec![ui.dir.join("a.txt")], true)));
    ui.app.go(crate::Location::Dir(ui.dir.join("Beta")));
    ui.frames(2);
    ui.frame(vec![Event::Paste("a.txt".into())]);
    ui.release(pos2(400.0, 450.0));
    assert!(ui.has("Beta/a.txt") && !ui.has("a.txt"));
    assert_eq!(ui.app.clipboard, None);
}

#[test]
fn menu_double_click_and_columns() {
    let mut ui = Ui::new("misc");
    ui.click(pos2(52.0, 27.0)); // "New"
    ui.click(pos2(102.0, 67.0)); // "Folder"
    assert!(ui.has("New folder"));
    assert!(ui.app.rename.is_some());
    ui.key(Key::Escape);
    let before = ui.app.cols[1];
    let grip = pos2(523.0, 120.0); // right half of the grip, next to the following header
    ui.drag(grip, grip + vec2(30.0, 0.0));
    ui.release(grip + vec2(30.0, 0.0));
    assert!(ui.app.cols[1] > before, "dragging the edge widens the column");
    for pressed in [true, false, true, false] {
        ui.frame(vec![Event::PointerMoved(BETA)]);
        ui.button(BETA, PointerButton::Primary, pressed);
    }
    ui.frames(2);
    assert_eq!(ui.app.current_dir(), Some(ui.dir.join("Beta").as_path()));
}

#[test]
fn send_to_another_window() {
    let (mut from, mut to) = (Ui::new("lan-from"), Ui::new("lan-to"));
    to.app.run(crate::Cmd::Lan);
    to.app.start_receiving(0);
    let r = to.app.lan.receiver.as_ref().unwrap();
    *r.target.lock().unwrap() = to.dir.clone();
    let (port, code) = (r.port, r.code.lock().unwrap().clone());
    from.click(A_TXT);
    from.app.run(crate::Cmd::Lan);
    from.app.lan.address = format!("127.0.0.1:{port}");
    from.app.lan_send();
    assert!(from.app.lan.transfers.is_empty(), "nothing is sent without a code");
    from.app.lan.code = code;
    from.app.lan_send();
    assert_eq!(from.app.lan.transfers.len(), 1);
    for _ in 0..500 {
        from.frames(1);
        to.frames(1);
        if !from.app.lan.busy() && to.app.lan.transfers.iter().any(|t| !t.running()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    from.frames(2);
    to.frames(2);
    assert!(to.has("a (2).txt") && to.has("a.txt") && from.has("a.txt"));
    assert_eq!(to.selected(), ["a (2).txt"]);
}

#[test]
fn ctrl_released_right_after_the_click_still_counts() {
    let mut ui = Ui::new("ctrl");
    ui.click(A_TXT);
    ui.time += 1.0;
    let modifiers = Modifiers::CTRL | Modifiers::COMMAND;
    let button = |pressed| Event::PointerButton { pos: C_TXT, button: PointerButton::Primary, pressed, modifiers };
    ui.frame(vec![Event::PointerMoved(C_TXT)]);
    ui.frame(vec![button(true)]);
    ui.frame(vec![button(false)]); // the frame itself has no key held any more
    ui.frames(2);
    assert_eq!(ui.selected(), ["a.txt", "c.txt"]);
}

#[test]
fn search_finds_files_in_subfolders() {
    let mut ui = Ui::new("search");
    std::fs::create_dir_all(ui.dir.join("Beta/tief/tiefer")).unwrap();
    std::fs::write(ui.dir.join("Beta/tief/tiefer/Urlaub A.TXT"), "x").unwrap();
    std::fs::write(ui.dir.join("Beta/anderes.pdf"), "x").unwrap();
    let shown = |ui: &mut Ui, query: &str| {
        ui.app.search = query.into();
        ui.frames(1);
        for _ in 0..500 {
            if ui.app.finder.as_ref().map_or(true, |f| !f.running) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            ui.frames(1);
        }
        ui.frames(2);
        let mut v: Vec<String> = ui.app.visible.iter().map(|&i| ui.app.entries[i].name.clone()).collect();
        v.sort();
        v
    };
    assert_eq!(shown(&mut ui, "urlaub"), ["Urlaub A.TXT"]);
    assert_eq!(shown(&mut ui, "a.txt"), ["Urlaub A.TXT", "a.txt"]);
    assert_eq!(shown(&mut ui, "*.txt"), ["Urlaub A.TXT", "a.txt", "b.txt", "c.txt"]);
    assert!(shown(&mut ui, "gibt es nicht").is_empty());
    // results survive a refresh, and the folder comes back afterwards
    ui.app.run(crate::Cmd::Refresh);
    assert_eq!(shown(&mut ui, "tief"), ["tief", "tiefer"]);
    assert_eq!(shown(&mut ui, ""), ["Alpha", "Beta", "a.txt", "b.txt", "c.txt"]);
    // going somewhere else ends the search
    shown(&mut ui, "urlaub");
    ui.app.go(crate::Location::Dir(ui.dir.join("Beta")));
    ui.frames(2);
    assert_eq!(shown(&mut ui, ""), ["anderes.pdf", "tief"]);
}

#[test]
fn search_patterns() {
    let m = crate::fsops::name_matches;
    assert!(m("Bild 1.PNG", "bild") && m("Bild 1.PNG", "*.png") && m("Bild 1.PNG", "bild ?.*"));
    assert!(m("aXbXc", "a*b*c") && m("abc", "***") && m("aab", "*ab"));
    assert!(!m("Bild 1.png.txt", "*.png") && !m("Bild 10.png", "bild ?.png") && !m("", "?"));
}

#[test]
fn typing_in_the_search_field_keeps_every_letter() {
    let mut ui = Ui::new("typing");
    ui.app.go(crate::Location::Quick); // the view changes with the first letter
    ui.frames(2);
    ui.click(pos2(950.0, 81.0));
    for c in "explorust".chars() {
        ui.frame(vec![Event::Text(c.to_string())]);
        std::thread::sleep(std::time::Duration::from_millis(60));
        ui.frames(3);
    }
    assert_eq!(ui.app.search, "explorust");
}
