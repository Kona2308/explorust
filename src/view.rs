//! The visible parts of the window, laid out like the Windows 11 File Explorer.

use crate::dnd::Grid;
use crate::fsops::{self, Entry, SortKey};
use crate::lang::tr;
use crate::theme::*;
use crate::win::{self, Icons};
use crate::{file_name, App, Cmd, Location, RenameState, View, APP_NAME};
use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, FontId, Key, Layout, Rect, Sense, Stroke, StrokeKind,
};
use std::collections::HashSet;
use std::path::PathBuf;

/// What the user did with the inline rename box in this frame.
#[derive(Clone, Copy, PartialEq)]
enum Edit {
    Commit,
    Cancel,
}

fn px(ui: &egui::Ui, size: f32) -> u32 {
    (size * ui.ctx().pixels_per_point()).round() as u32
}

fn entry_icon<'a>(icons: &'a mut Icons, e: &Entry, px: u32, thumb: bool) -> Option<&'a egui::TextureHandle> {
    if e.is_dir {
        icons.place(&e.path.to_string_lossy(), px)
    } else {
        icons.file(&e.path, px, thumb, e.stamp())
    }
}

fn select_chars(out: &mut egui::text_edit::TextEditOutput, ctx: &egui::Context, to: usize) {
    use egui::text::{CCursor, CCursorRange};
    out.state
        .cursor
        .set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(to))));
    out.state.clone().store(ctx, out.response.id);
}

fn rename_box(ui: &mut egui::Ui, rect: Rect, st: &mut RenameState) -> Option<Edit> {
    ui.painter().rect_filled(rect, 0.0, BG);
    ui.painter()
        .rect_stroke(rect, 0.0, Stroke::new(1.0_f32, ICON_BLUE), StrokeKind::Inside);
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("rename")
            .max_rect(rect.shrink2(vec2(3.0, 1.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    let mut out = egui::TextEdit::singleline(&mut st.text)
        .id(egui::Id::new("rename-edit"))
        .frame(false)
        .margin(egui::Margin::ZERO)
        .desired_width(f32::INFINITY)
        .show(&mut child);
    if st.fresh {
        st.fresh = false;
        out.response.request_focus();
        let stem = match st.text.rfind('.') {
            Some(i) if i > 0 && !st.is_dir => &st.text[..i],
            _ => &st.text,
        };
        let n = stem.chars().count();
        select_chars(&mut out, ui.ctx(), n);
        return None;
    }
    if out.response.lost_focus() {
        let esc = ui.input(|i| i.key_pressed(Key::Escape));
        return Some(if esc { Edit::Cancel } else { Edit::Commit });
    }
    None
}

/// Selection, opening and context menu: the same for every view.
fn row_actions(
    ui: &egui::Ui,
    resp: &egui::Response,
    e: &Entry,
    sel: bool,
    editable: bool,
    draggable: bool,
    last: &Option<PathBuf>,
    searching: bool,
    cmds: &mut Vec<Cmd>,
) {
    if searching {
        resp.clone().on_hover_text(e.path.display().to_string());
    }
    if resp.secondary_clicked() && !sel {
        cmds.push(Cmd::SelectOnly(e.path.clone()));
    }
    // the keys as they were at the click; Ctrl may already be released at the end of the frame
    let m = ui.input(|i| {
        let click = i.events.iter().rev().find_map(|e| match e {
            egui::Event::PointerButton { pressed: false, modifiers, .. } => Some(*modifiers),
            _ => None,
        });
        click.unwrap_or(i.modifiers)
    });
    // egui also reports a double click for two quick clicks on different items
    if resp.double_clicked() && last.as_ref() == Some(&e.path) {
        cmds.push(Cmd::Open(e.path.clone()));
    } else if resp.clicked() {
        cmds.push(if m.shift {
            Cmd::SelectRange(e.path.clone())
        } else if m.command {
            Cmd::Toggle(e.path.clone())
        } else {
            Cmd::SelectOnly(e.path.clone())
        });
    }
    if draggable && resp.drag_started_by(egui::PointerButton::Primary) {
        cmds.push(Cmd::StartDrag(e.path.clone()));
    }
    resp.context_menu(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        if editable {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for (tool, tip, cmd) in [
                    (Tool::Cut, tr("Cut", "Ausschneiden"), Cmd::Cut),
                    (Tool::Copy, tr("Copy", "Kopieren"), Cmd::Copy),
                    (Tool::Rename, tr("Rename", "Umbenennen"), Cmd::Rename),
                    (Tool::Delete, tr("Delete", "Löschen"), Cmd::Delete),
                ] {
                    let (r, _) = ui.allocate_exact_size(vec2(40.0, 34.0), Sense::hover());
                    if hit(ui, r, tip, true, tip) {
                        cmds.push(cmd);
                        ui.close_menu();
                    }
                    tool_icon(ui.painter(), r.center(), tool, true);
                }
            });
            menu_sep(ui);
        }
        if menu_item(ui, glyph::OPEN, tr("Open", "Öffnen"), tr("Enter", "Eingabe"), true) {
            cmds.push(Cmd::Open(e.path.clone()));
        }
        if let Some(folder) = e.path.parent().filter(|_| searching) {
            if menu_item(ui, "", tr("Open file location", "Dateipfad öffnen"), "", true) {
                cmds.push(Cmd::Go(Location::Dir(folder.to_path_buf())));
                cmds.push(Cmd::SelectOnly(e.path.clone()));
            }
        }
        if menu_item(ui, glyph::PATH, tr("Copy as path", "Als Pfad kopieren"), "", true) {
            cmds.push(Cmd::CopyPath);
        }
        if editable && menu_item(ui, "", tr("Send to another PC…", "An anderen PC senden…"), "", true) {
            cmds.push(Cmd::Lan);
        }
        menu_sep(ui);
        if menu_item(ui, glyph::INFO, tr("Properties", "Eigenschaften"), "", true) {
            cmds.push(Cmd::Properties);
        }
    });
}

impl App {
    fn new_menu(ui: &mut egui::Ui, cmds: &mut Vec<Cmd>) {
        if menu_item(ui, glyph::FOLDER, tr("Folder", "Ordner"), "", true) {
            cmds.push(Cmd::NewFolder);
        }
        menu_sep(ui);
        if menu_item(ui, glyph::DOCUMENT, tr("Text Document", "Textdokument"), "", true) {
            cmds.push(Cmd::NewText);
        }
    }

    fn sort_menu(&mut self, ui: &mut egui::Ui) {
        for (k, label) in [
            (SortKey::Name, "Name"),
            (SortKey::Modified, tr("Date modified", "Änderungsdatum")),
            (SortKey::Kind, tr("Type", "Typ")),
            (SortKey::Size, tr("Size", "Größe")),
        ] {
            if menu_choice(ui, self.sort_key == k, label) {
                self.cmds.push(Cmd::SetSort(k, Some(self.sort_asc)));
            }
        }
        menu_sep(ui);
        for (asc, label) in [(true, tr("Ascending", "Aufsteigend")), (false, tr("Descending", "Absteigend"))] {
            if menu_choice(ui, self.sort_asc == asc, label) {
                self.cmds.push(Cmd::SetSort(self.sort_key, Some(asc)));
            }
        }
    }

    fn view_menu(&mut self, ui: &mut egui::Ui) {
        for (v, label) in [
            (View::ExtraLarge, tr("Extra large icons", "Extra große Symbole")),
            (View::Large, tr("Large icons", "Große Symbole")),
            (View::Medium, tr("Medium icons", "Mittelgroße Symbole")),
            (View::Details, "Details"),
        ] {
            if menu_choice(ui, self.view == v, label) {
                self.view = v;
            }
        }
        menu_sep(ui);
        if menu_check(ui, self.compact, tr("Compact view", "Kompaktansicht")) {
            self.compact = !self.compact;
        }
        if menu_check(ui, self.show_preview, tr("Preview pane", "Vorschaufenster")) {
            self.show_preview = !self.show_preview;
        }
        if menu_check(ui, self.show_hidden, tr("Hidden items", "Ausgeblendete Elemente")) {
            self.show_hidden = !self.show_hidden;
            self.cmds.push(Cmd::Refresh);
        }
    }

    pub(crate) fn toolbar_ui(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("toolbar")
            .exact_height(54.0)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(BAR))
            .show(ctx, |ui| {
                let full = ui.max_rect();
                let cy = full.top() + 27.0;
                let p = ui.painter().clone();
                p.hline(full.x_range(), full.bottom() - 0.5, Stroke::new(1.0_f32, BAR_LINE));

                let in_dir = self.current_dir().is_some();
                let has_sel = in_dir && !self.selected.is_empty();
                let one = in_dir && self.selected.len() == 1;
                let can_paste = in_dir && self.clipboard.is_some();

                let separator = |x: f32| p.vline(x + 0.5, cy - 16.0..=cy + 16.0, Stroke::new(1.0_f32, BAR_LINE));
                // face of a drop-down button: icon, label, chevron. Returns its rectangle.
                let face_rect = |x: f32, label: &str| {
                    Rect::from_min_size(pos2(x, cy - 20.0), vec2(37.0 + text_width(&p, label) + 28.0, 40.0))
                };
                let face = |r: Rect, icon: Tool, label: &str, on: bool| {
                    tool_icon(&p, pos2(r.left() + 20.0, cy - 1.0), icon, on);
                    let col = if on { TEXT } else { DISABLED };
                    let w = text_at(&p, r.left() + 37.0, cy, 400.0, label, FONT, col);
                    glyph_at(&p, pos2(r.left() + 37.0 + w + 11.0, cy), glyph::DOWN, 8.0, if on { MUTED } else { DISABLED });
                };

                let x = full.left();
                let label = tr("New", "Neu");
                let r = face_rect(x + 8.0, label);
                menu_at(ui, r, "new", in_dir, |ui| Self::new_menu(ui, &mut self.cmds));
                face(r, Tool::New, label, in_dir);
                let mut x = r.right() + 5.0;
                separator(x);

                x += 7.0;
                for (icon, on, tip, cmd) in [
                    (Tool::Cut, has_sel, tr("Cut (Ctrl+X)", "Ausschneiden (Strg+X)"), Some(Cmd::Cut)),
                    (Tool::Copy, has_sel, tr("Copy (Ctrl+C)", "Kopieren (Strg+C)"), Some(Cmd::Copy)),
                    (Tool::Paste, can_paste, tr("Paste (Ctrl+V)", "Einfügen (Strg+V)"), Some(Cmd::Paste)),
                    (Tool::Rename, one, tr("Rename (F2)", "Umbenennen (F2)"), Some(Cmd::Rename)),
                    (Tool::Share, true, tr("Send to another PC (Wi-Fi)", "An anderen PC senden (WLAN)"), Some(Cmd::Lan)),
                    (Tool::Delete, has_sel, tr("Delete (Del)", "Löschen (Entf)"), Some(Cmd::Delete)),
                ] {
                    let r = Rect::from_min_size(pos2(x, cy - 20.0), vec2(40.0, 40.0));
                    if hit(ui, r, tip, on, tip) {
                        self.cmds.extend(cmd);
                    }
                    tool_icon(&p, pos2(r.center().x, cy - 1.0), icon, on);
                    x += 48.0;
                }
                x -= 2.0;
                separator(x);

                x += 4.0;
                let label = tr("Sort", "Sortieren");
                let r = face_rect(x, label);
                menu_at(ui, r, "sort", true, |ui| self.sort_menu(ui));
                face(r, Tool::Sort, label, true);
                x = r.right() + 4.0;

                let label = tr("View", "Anzeigen");
                let r = face_rect(x, label);
                menu_at(ui, r, "view", true, |ui| self.view_menu(ui));
                let list = self.view == View::Details && self.listing();
                face(r, if list { Tool::ViewList } else { Tool::ViewIcons }, label, true);
                x = r.right() + 4.0;
                separator(x);

                x += 4.0;
                let r = Rect::from_min_size(pos2(x, cy - 20.0), vec2(40.0, 40.0));
                menu_at(ui, r, "more", true, |ui| {
                    let listed = self.listing();
                    if menu_item(ui, "", tr("Select all", "Alles auswählen"), tr("Ctrl+A", "Strg+A"), listed) {
                        self.cmds.push(Cmd::SelectAll);
                    }
                    if menu_item(ui, "", tr("Select none", "Nichts auswählen"), "", true) {
                        self.cmds.push(Cmd::ClearSelection);
                    }
                    if menu_item(ui, "", tr("Invert selection", "Auswahl umkehren"), "", listed) {
                        self.cmds.push(Cmd::InvertSelection);
                    }
                    menu_sep(ui);
                    if menu_item(ui, glyph::INFO, tr("Properties", "Eigenschaften"), "", true) {
                        self.cmds.push(Cmd::Properties);
                    }
                    menu_sep(ui);
                    let on = crate::standard::active();
                    if menu_check(ui, on, tr("Use as default file explorer", "Als Standard-Explorer verwenden")) {
                        self.cmds.push(Cmd::Standard(!on));
                    }
                });
                tool_icon(&p, r.center(), Tool::More, true);
            });
    }

    // -------------------------------------------------------------- address row
    pub(crate) fn address_ui(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("address")
            .exact_height(55.0)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(BG))
            .show(ctx, |ui| {
                let full = ui.max_rect();
                let cy = full.top() + 27.0;
                let p = ui.painter().clone();
                let button = |x: f32, w: f32| Rect::from_center_size(pos2(full.left() + x, cy), vec2(w, 32.0));
                let col = |on: bool| if on { TEXT } else { DISABLED };

                let (can_back, can_fwd) = (!self.back.is_empty(), !self.fwd.is_empty());
                let can_up = self.current_dir().is_some();
                for (x, g, on, tip, cmd) in [
                    (21.0, glyph::BACK, can_back, tr("Back (Alt+Left)", "Zurück (Alt+Links)"), Cmd::Back),
                    (56.0, glyph::FORWARD, can_fwd, tr("Forward (Alt+Right)", "Vorwärts (Alt+Rechts)"), Cmd::Forward),
                    (115.0, glyph::UP, can_up, tr("Up (Alt+Up)", "Nach oben (Alt+Oben)"), Cmd::Up),
                ] {
                    let r = button(x, 30.0);
                    if hit(ui, r, tip, on, tip) {
                        self.cmds.push(cmd);
                    }
                    glyph_at(&p, r.center(), g, 14.0, col(on));
                }
                let r = button(86.0, 22.0);
                menu_at(ui, r, "recent", can_back, |ui| self.recent_menu(ui));
                glyph_at(&p, r.center(), glyph::DOWN, 9.0, col(can_back));

                // ---- address field
                let search_w = (full.width() * 0.25).clamp(150.0, 250.0);
                let search = Rect::from_min_max(
                    pos2(full.right() - 12.0 - search_w, cy - 17.0),
                    pos2(full.right() - 12.0, cy + 17.0),
                );
                let bar = Rect::from_min_max(pos2(full.left() + 137.0, cy - 17.0), pos2(search.left() - 12.0, cy + 17.0));
                p.rect_stroke(bar, 0.0, Stroke::new(1.0_f32, FIELD_LINE), StrokeKind::Inside);
                let refresh = Rect::from_min_size(pos2(bar.right() - 37.0, bar.top() + 2.0), vec2(34.0, 30.0));
                if hit(ui, refresh, "refresh", true, tr("Refresh (F5)", "Aktualisieren (F5)")) {
                    self.cmds.push(Cmd::Refresh);
                }
                glyph_at(&p, refresh.center(), glyph::REFRESH, 13.0, TEXT);
                let history = refresh.translate(vec2(-37.0, 0.0));
                menu_at(ui, history, "history", can_back, |ui| self.recent_menu(ui));
                glyph_at(&p, history.center(), glyph::DOWN, 9.0, col(can_back));

                let source = self.loc_source();
                let icon = self.icons.place(&source, px(ui, 16.0));
                let ir = Rect::from_min_size(pos2(bar.left() + 8.0, cy - 9.0), vec2(16.0, 16.0));
                paint_tex(&p, ir, icon, false);
                let inner = Rect::from_min_max(pos2(bar.left() + 27.0, bar.top()), pos2(history.left() - 2.0, bar.bottom()));
                if self.editing_addr {
                    self.address_edit(ui, inner);
                } else {
                    self.crumbs_ui(ui, inner);
                }

                // ---- search field
                p.rect_stroke(search, 0.0, Stroke::new(1.0_f32, FIELD_LINE), StrokeKind::Inside);
                glyph_at(&p, pos2(search.left() + 21.0, cy), glyph::SEARCH, 12.0, MUTED);
                let place = self.crumbs.last().map(|c| c.0.clone()).unwrap_or_default();
                let hint = match tr("en", "de") {
                    "de" => format!("{place} durchsuchen"),
                    _ => format!("Search {place}"),
                };
                let clear_w = if self.search.is_empty() { 8.0 } else { 34.0 };
                let field = Rect::from_min_max(
                    pos2(search.left() + 41.0, search.top()),
                    pos2(search.right() - clear_w, search.bottom()),
                );
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt("search")
                        .max_rect(field)
                        .layout(Layout::left_to_right(Align::Center)),
                );
                child.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .id(egui::Id::new("search-edit"))
                        .frame(false)
                        .margin(egui::Margin::ZERO)
                        .desired_width(f32::INFINITY)
                        .hint_text(egui::RichText::new(hint).color(MUTED)),
                );
                if !self.search.is_empty() {
                    let r = Rect::from_center_size(pos2(search.right() - 18.0, cy), vec2(26.0, 26.0));
                    if hit(ui, r, "clear-search", true, tr("Clear", "Löschen")) {
                        self.search.clear();
                    }
                    glyph_at(&p, r.center(), glyph::CLOSE, 10.0, TEXT);
                }
            });
    }

    fn recent_menu(&mut self, ui: &mut egui::Ui) {
        let mut seen: Vec<&Location> = Vec::new();
        for l in self.back.iter().rev() {
            if *l != self.loc && !seen.contains(&l) && seen.len() < 12 {
                seen.push(l);
            }
        }
        for l in seen {
            if menu_item(ui, glyph::FOLDER, &self.loc_name(l), "", true) {
                self.cmds.push(Cmd::Go(l.clone()));
            }
        }
    }

    fn address_edit(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("address-edit")
                .max_rect(rect.shrink2(vec2(4.0, 0.0)))
                .layout(Layout::left_to_right(Align::Center)),
        );
        let mut out = egui::TextEdit::singleline(&mut self.addr_text)
            .desired_width(f32::INFINITY)
            .frame(false)
            .margin(egui::Margin::ZERO)
            .show(&mut child);
        if self.addr_fresh {
            self.addr_fresh = false;
            out.response.request_focus();
            let n = self.addr_text.chars().count();
            select_chars(&mut out, ui.ctx(), n);
            return;
        }
        if !out.response.lost_focus() {
            return;
        }
        self.editing_addr = false;
        let (enter, esc) = ui.input(|i| (i.key_pressed(Key::Enter), i.key_pressed(Key::Escape)));
        if !enter || esc {
            return;
        }
        match fsops::parse_address(&self.addr_text) {
            fsops::Addr::ThisPc => self.cmds.push(Cmd::Go(Location::ThisPc)),
            fsops::Addr::Path(p) if p.exists() => self.cmds.push(Cmd::Open(p)),
            fsops::Addr::Path(p) => self.error = Some(crate::not_found(&p)),
        }
    }

    fn crumbs_ui(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        let crumbs = self.crumbs.clone();
        let widths: Vec<f32> = crumbs.iter().map(|(n, _)| text_width(&p, n) + 10.0 + 14.0).collect();
        // drop leading parts that do not fit
        let mut start = 0;
        while start + 1 < crumbs.len() && widths[start..].iter().sum::<f32>() > rect.width() - 40.0 {
            start += 1;
        }
        let cy = rect.center().y;
        let mut x = rect.left();
        let chevron = |ui: &mut egui::Ui, x: f32, id: usize, add: &mut dyn FnMut(&mut egui::Ui)| {
            let r = Rect::from_min_size(pos2(x, cy - 14.0), vec2(14.0, 28.0));
            menu_at(ui, r, ("crumb-menu", id), true, |ui| add(ui));
            glyph_at(&p, r.center(), glyph::RIGHT, 8.0, TEXT);
        };
        chevron(ui, x, 0, &mut |ui| {
            for l in [Location::Quick, Location::ThisPc] {
                if menu_item(ui, glyph::FOLDER, &self.loc_name(&l), "", true) {
                    self.cmds.push(Cmd::Go(l));
                }
            }
        });
        x += 15.0;
        for (i, (name, loc)) in crumbs.iter().enumerate().skip(start) {
            let r = Rect::from_min_size(pos2(x, cy - 14.0), vec2(widths[i] - 14.0, 28.0));
            if hit(ui, r.intersect(rect), &format!("crumb{i}"), true, "") {
                self.cmds.push(Cmd::Go(loc.clone()));
            }
            if let Location::Dir(d) = loc {
                if self.drop_hover.as_ref() == Some(d) {
                    p.rect_filled(r, 4.0, HOVER);
                }
                self.zones.push((r.intersect(rect), d.clone()));
            }
            text_at(&p, x + 4.0, cy, rect.right() - x - 4.0, name, FONT, TEXT);
            x = r.right();
            if x + 14.0 < rect.right() && *loc != Location::Quick {
                chevron(ui, x, i + 1, &mut |ui| self.children_menu(ui, loc));
            }
            x += 14.0;
        }
        // empty space inside the bar: click to type a path
        if x < rect.right() {
            let rest = Rect::from_min_max(pos2(x, rect.top()), rect.max);
            if ui.interact(rest, ui.id().with("addr-empty"), Sense::click()).clicked() {
                self.cmds.push(Cmd::EditAddress);
            }
        }
    }

    /// Sub-folders of a breadcrumb, read once when its menu opens.
    fn children_menu(&mut self, ui: &mut egui::Ui, loc: &Location) {
        if !matches!(&self.sub_cache, Some((l, _)) if l == loc) {
            let list = match loc {
                Location::Dir(d) => {
                    let mut e = fsops::list_dir(d, self.show_hidden).unwrap_or_default();
                    e.retain(|e| e.is_dir);
                    fsops::sort_entries(&mut e, SortKey::Name, true);
                    e.into_iter().map(|e| (e.name, e.path)).collect()
                }
                _ => {
                    let drives = self.drives.iter().map(|d| (d.title.clone(), d.mount.clone()));
                    self.known.iter().cloned().chain(drives).collect()
                }
            };
            self.sub_cache = Some((loc.clone(), list));
        }
        let Some((_, list)) = &self.sub_cache else { return };
        if list.is_empty() {
            menu_item(ui, "", tr("(empty)", "(leer)"), "", false);
        }
        egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
            for (name, path) in list {
                if menu_item(ui, glyph::FOLDER, name, "", true) {
                    self.cmds.push(Cmd::Go(Location::Dir(path.clone())));
                }
            }
        });
    }

    // -------------------------------------------------------------- navigation pane
    pub(crate) fn nav_ui(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("nav")
            .resizable(true)
            .default_width(177.0)
            .width_range(110.0..=420.0)
            .frame(egui::Frame::new().fill(BG))
            .show(ctx, |ui| {
                let active = self.nav_target();
                let hovering = ui.rect_contains_pointer(ui.max_rect());
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.add_space(7.0);
                    let icon_px = px(ui, 16.0);
                    let icons = &mut self.icons;
                    let cmds = &mut self.cmds;
                    let zones = &mut self.zones;
                    let drop_hover = self.drop_hover.as_deref();
                    let mut row = |ui: &mut egui::Ui, source: &str, label: &str, child: bool, on: bool| {
                        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
                        // shell locations ("::{...}") are no folders that files could go to
                        let folder = (!source.contains("::")).then(|| PathBuf::from(source));
                        let target = folder.is_some() && folder.as_deref() == drop_hover;
                        zones.extend(folder.map(|f| (rect.intersect(ui.clip_rect()), f)));
                        let p = ui.painter();
                        let back = rect.shrink2(vec2(2.0, 0.0));
                        if on {
                            p.rect_filled(back, 0.0, NAV_ACTIVE);
                        } else if resp.hovered() || target {
                            p.rect_filled(back, 0.0, HOVER);
                        }
                        let x = rect.left() + if child { 34.0 } else { 26.0 };
                        let ir = Rect::from_min_size(pos2(x, rect.center().y - 8.0), vec2(16.0, 16.0));
                        paint_tex(p, ir, icons.place(source, icon_px), false);
                        let clip = p.with_clip_rect(rect.shrink2(vec2(3.0, 0.0)).intersect(ui.clip_rect()));
                        let galley = clip.layout_no_wrap(label.to_string(), FontId::proportional(FONT), TEXT);
                        clip.galley(pos2(x + 21.0, (rect.center().y - galley.size().y * 0.5).round()), galley, TEXT);
                        (resp.clicked(), rect)
                    };

                    if row(ui, win::SHELL_QUICK, tr("Quick access", "Schnellzugriff"), false, self.loc == Location::Quick).0 {
                        cmds.push(Cmd::Go(Location::Quick));
                    }
                    ui.add_space(8.0);
                    if let Some((name, path)) = &self.onedrive {
                        let on = active.as_ref() == Some(path);
                        if row(ui, &path.to_string_lossy(), name, false, on).0 {
                            cmds.push(Cmd::Go(Location::Dir(path.clone())));
                        }
                        ui.add_space(8.0);
                    }
                    let (clicked, rect) =
                        row(ui, win::SHELL_PC, tr("This PC", "Dieser PC"), false, self.loc == Location::ThisPc);
                    if hovering || !self.pc_open {
                        let r = Rect::from_center_size(pos2(rect.left() + 13.0, rect.center().y), vec2(18.0, 20.0));
                        if ui.interact(r, ui.id().with("pc-open"), Sense::click()).clicked() {
                            self.pc_open = !self.pc_open;
                        }
                        let g = if self.pc_open { glyph::DOWN } else { glyph::RIGHT };
                        glyph_at(ui.painter(), r.center(), g, 8.0, MUTED);
                    }
                    if clicked {
                        cmds.push(Cmd::Go(Location::ThisPc));
                    }
                    if self.pc_open {
                        let drives = self.drives.iter().map(|d| (&d.title, &d.mount));
                        for (name, path) in self.known.iter().map(|(n, p)| (n, p)).chain(drives) {
                            let on = active.as_ref() == Some(path);
                            if row(ui, &path.to_string_lossy(), name, true, on).0 {
                                cmds.push(Cmd::Go(Location::Dir(path.clone())));
                            }
                        }
                    }
                    ui.add_space(8.0);
                    if row(ui, win::SHELL_NETWORK, tr("Network", "Netzwerk"), false, false).0 {
                        cmds.push(Cmd::OpenNetwork);
                    }
                    ui.add_space(8.0);
                });
            });
    }

    // -------------------------------------------------------------- status bar
    pub(crate) fn status_ui(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("status")
            .exact_height(24.0)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(STATUS))
            .show(ctx, |ui| {
                let full = ui.max_rect();
                let cy = full.center().y;
                let mut x = full.left() + 14.0;
                let busy = if self.jobs.is_empty() && !self.lan.busy() { "" } else { tr("Transferring files…", "Dateien werden übertragen…") };
                let search = match &self.finder {
                    Some(f) if f.limited() => tr("Only the first 5000 results", "Nur die ersten 5000 Treffer"),
                    Some(f) if f.running => tr("Searching…", "Suche läuft…"),
                    _ => "",
                };
                for part in [self.status_text.as_str(), self.status_sel.as_str(), search, busy] {
                    if part.is_empty() {
                        continue;
                    }
                    x += text_at(ui.painter(), x, cy, full.right() - 70.0 - x, part, FONT, TEXT2) + 10.0;
                    ui.painter()
                        .vline(x.round() + 0.5, cy - 6.0..=cy + 6.0, Stroke::new(1.0_f32, TEXT2));
                    x += 11.0;
                }
                let details = self.view == View::Details && self.listing();
                for (off, on, tip, view) in [
                    (37.0, details, "Details", View::Details),
                    (15.0, !details, tr("Large icons", "Große Symbole"), View::Large),
                ] {
                    let r = Rect::from_center_size(pos2(full.right() - off, cy), vec2(22.0, 22.0));
                    if hit(ui, r, tip, true, tip) {
                        self.view = view;
                    }
                    let p = ui.painter();
                    if on {
                        p.rect_filled(r, 0.0, Color32::from_rgb(76, 76, 76));
                        p.rect_stroke(r, 0.0, Stroke::new(1.0_f32, Color32::from_rgb(110, 110, 110)), StrokeKind::Inside);
                    }
                    let c = pos2(r.center().x.round(), r.center().y.round());
                    let frame = Rect::from_center_size(c, vec2(13.0, 11.0));
                    if view == View::Details {
                        for dy in [-5.0, -2.0, 1.0, 4.0] {
                            p.rect_filled(Rect::from_min_size(pos2(c.x - 7.0, c.y + dy), vec2(14.0, 1.0)), 0.0, TEXT);
                        }
                    } else {
                        p.rect_stroke(frame, 0.0, Stroke::new(1.0_f32, TEXT), StrokeKind::Inside);
                        p.rect_filled(frame.shrink(2.5), 0.0, TEXT);
                    }
                }
            });
    }

    // -------------------------------------------------------------- preview pane
    pub(crate) fn preview_ui(&mut self, ctx: &egui::Context) {
        let entry_opt = self.sel_entry.take();
        egui::SidePanel::right("preview")
            .resizable(true)
            .default_width((ctx.screen_rect().width() * 0.335).round())
            .width_range(150.0..=1200.0)
            .frame(egui::Frame::new().fill(BAR).inner_margin(egui::Margin::same(8)))
            .show(ctx, |ui| {
                const IMAGES: [&str; 6] = ["png", "jpg", "jpeg", "gif", "bmp", "webp"];
                const TEXTS: [&str; 22] = [
                    "txt", "md", "rs", "toml", "json", "log", "csv", "xml", "html", "css", "js", "py", "ini", "cfg",
                    "yml", "yaml", "bat", "java", "c", "h", "cpp", "lock",
                ];
                let message = |ui: &mut egui::Ui, text: &str| {
                    ui.centered_and_justified(|ui| ui.label(text));
                };
                let Some(entry) = entry_opt.as_ref() else {
                    message(ui, tr("Select a file to preview.", "Wählen Sie eine Datei für die Vorschau aus."));
                    return;
                };
                let path = &entry.path;
                let ext = path
                    .extension()
                    .map(|e| e.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                if !entry.is_dir && IMAGES.contains(&ext.as_str()) && entry.size < 30 * 1024 * 1024 {
                    ui.centered_and_justified(|ui| {
                        ui.add(egui::Image::new(format!("file://{}", path.display())).shrink_to_fit())
                    });
                } else if !entry.is_dir && TEXTS.contains(&ext.as_str()) {
                    if !matches!(&self.preview_text, Some((p, _)) if p == path) {
                        let text = std::fs::File::open(path)
                            .and_then(|f| {
                                use std::io::Read;
                                let mut buf = Vec::new();
                                f.take(8192).read_to_end(&mut buf)?;
                                Ok(String::from_utf8_lossy(&buf).to_string())
                            })
                            .unwrap_or_default();
                        self.preview_text = Some((path.clone(), text));
                    }
                    egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
                        if let Some((_, text)) = &self.preview_text {
                            let text = egui::RichText::new(text.as_str()).monospace().size(FONT);
                            ui.add(egui::Label::new(text).extend());
                        }
                    });
                } else {
                    message(ui, tr("No preview available.", "Es ist keine Vorschau verfügbar."));
                }
            });
        self.sel_entry = entry_opt;
    }

    // -------------------------------------------------------------- content
    pub(crate) fn content_ui(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG))
            .show(ctx, |ui| {
                if !self.listing() {
                    self.this_pc_ui(ui);
                    return;
                }
                self.background(ui);
                match self.view {
                    View::Details => self.details_ui(ui),
                    v => self.icons_ui(ui, v),
                }
            });
    }

    fn this_pc_ui(&mut self, ui: &mut egui::Ui) {
        let area = ui.available_rect_before_wrap();
        if ui.interact(area, ui.id().with("pc-bg"), Sense::click()).clicked() {
            self.cmds.push(Cmd::ClearSelection);
        }
        let icon_px = px(ui, 48.0);
        let App { known, drives, selected, icons, cmds, groups_open, zones, drop_hover, .. } = self;

        let section = |ui: &mut egui::Ui, text: String, open: &mut bool| {
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
            if resp.clicked() {
                *open = !*open;
            }
            let cy = r.top() + 18.0;
            let g = if *open { glyph::DOWN } else { glyph::RIGHT };
            glyph_at(ui.painter(), pos2(r.left() + 11.0, cy), g, 9.0, MUTED);
            let w = text_at(ui.painter(), r.left() + 20.0, cy, r.width() - 30.0, &text, 15.0, TEXT);
            let x0 = r.left() + 20.0 + w + 7.0;
            if x0 < r.right() - 8.0 {
                ui.painter()
                    .hline(x0..=r.right() - 8.0, cy.round() + 0.5, Stroke::new(1.0_f32, LINE));
            }
        };
        let mut cell = |ui: &mut egui::Ui, path: &PathBuf| {
            let (rect, resp) = ui.allocate_exact_size(vec2(290.0, 60.0), Sense::click());
            let back = Rect::from_min_max(rect.min + vec2(26.0, 1.0), rect.max - vec2(0.0, 1.0));
            zones.push((back.intersect(ui.clip_rect()), path.clone()));
            if selected.contains(path) {
                ui.painter().rect_filled(back, 0.0, ROW_SELECT);
            } else if resp.hovered() || drop_hover.as_ref() == Some(path) {
                ui.painter().rect_filled(back, 0.0, ROW_HOVER);
            }
            let ir = Rect::from_min_size(rect.min + vec2(72.0, 4.0), vec2(48.0, 48.0));
            paint_tex(ui.painter(), ir, icons.place(&path.to_string_lossy(), icon_px), false);
            if resp.double_clicked() && selected.contains(path) {
                cmds.push(Cmd::Go(Location::Dir(path.clone())));
            } else if resp.clicked() || resp.secondary_clicked() {
                cmds.push(Cmd::SelectOnly(path.clone()));
            }
            resp.context_menu(|ui| {
                if menu_item(ui, glyph::OPEN, tr("Open", "Öffnen"), tr("Enter", "Eingabe"), true) {
                    cmds.push(Cmd::Go(Location::Dir(path.clone())));
                }
                if menu_item(ui, glyph::INFO, tr("Properties", "Eigenschaften"), "", true) {
                    cmds.push(Cmd::Properties);
                }
            });
            rect
        };

        egui::ScrollArea::vertical()
            .id_salt("this-pc")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                section(ui, format!("{} ({})", tr("Folders", "Ordner"), known.len()), &mut groups_open[0]);
                if groups_open[0] {
                    ui.horizontal_wrapped(|ui| {
                        for (name, path) in known.iter() {
                            let r = cell(ui, path);
                            text_at(ui.painter(), r.left() + 125.0, r.top() + 20.0, 160.0, name, FONT, TEXT);
                        }
                    });
                }
                let title = tr("Devices and drives", "Geräte und Laufwerke");
                ui.add_space(2.0);
                section(ui, format!("{title} ({})", drives.len()), &mut groups_open[1]);
                if groups_open[1] {
                    ui.horizontal_wrapped(|ui| {
                        for d in drives.iter() {
                            let r = cell(ui, &d.mount);
                            let p = ui.painter();
                            let x = r.left() + 125.0;
                            text_at(p, x, r.top() + 12.0, 162.0, &d.title, FONT, TEXT);
                            let bar = Rect::from_min_size(pos2(x - 1.0, r.top() + 21.0), vec2(164.0, 13.0));
                            p.rect_filled(bar, 0.0, Color32::from_rgb(188, 188, 188));
                            let inner = bar.shrink(1.0);
                            p.rect_filled(inner, 0.0, BAR_FREE);
                            let used = d.total.saturating_sub(d.free) as f32 / d.total.max(1) as f32;
                            let fill = vec2((inner.width() * used.clamp(0.0, 1.0)).round(), inner.height());
                            let col = if used > 0.9 { BAR_FULL } else { BAR_USED };
                            p.rect_filled(Rect::from_min_size(inner.min, fill), 0.0, col);
                            let (free, total) = (fsops::fmt_capacity(d.free), fsops::fmt_capacity(d.total));
                            let info = format!("{free} {} {total}", tr("free of", "frei von"));
                            text_at(p, x, r.top() + 43.0, 162.0, &info, FONT, TEXT2);
                        }
                    });
                }
                ui.add_space(8.0);
            });
    }

    /// Empty area behind the items: click clears the selection, right-click shows the folder menu.
    fn background(&mut self, ui: &mut egui::Ui) {
        let area = ui.available_rect_before_wrap();
        let bg = ui.interact(area, ui.id().with("content-bg"), Sense::click_and_drag());
        self.band_start = bg.drag_started_by(egui::PointerButton::Primary);
        if let Some(d) = self.current_dir().map(|d| d.to_path_buf()) {
            self.zones.push((area, d));
        }
        if bg.clicked() {
            self.cmds.push(Cmd::ClearSelection);
        }
        bg.context_menu(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let in_dir = self.current_dir().is_some();
            ui.spacing_mut().button_padding = vec2(12.0, 6.0);
            ui.menu_button(tr("View", "Anzeigen"), |ui| self.view_menu(ui));
            ui.menu_button(tr("Sort by", "Sortieren nach"), |ui| self.sort_menu(ui));
            if in_dir {
                ui.menu_button(tr("New", "Neu"), |ui| Self::new_menu(ui, &mut self.cmds));
            }
            menu_sep(ui);
            let can_paste = in_dir && self.clipboard.is_some();
            if menu_item(ui, glyph::PASTE, tr("Paste", "Einfügen"), tr("Ctrl+V", "Strg+V"), can_paste) {
                self.cmds.push(Cmd::Paste);
            }
            if menu_item(ui, glyph::REFRESH, tr("Refresh", "Aktualisieren"), "F5", true) {
                self.cmds.push(Cmd::Refresh);
            }
            menu_sep(ui);
            if menu_item(ui, glyph::INFO, tr("Properties", "Eigenschaften"), "", in_dir) {
                self.cmds.push(Cmd::ClearSelection);
                self.cmds.push(Cmd::Properties);
            }
        });
    }

    fn empty_message(&self, ui: &mut egui::Ui) {
        let msg = if self.finder.as_ref().is_some_and(|f| f.running) {
            tr("Searching…", "Suche läuft…")
        } else if self.entries.is_empty() && !self.searching() {
            tr("This folder is empty.", "Dieser Ordner ist leer.")
        } else {
            tr("No items match your search.", "Es wurden keine Suchergebnisse gefunden.")
        };
        ui.add_space(16.0);
        ui.vertical_centered(|ui| ui.label(egui::RichText::new(msg).color(TEXT2)));
    }

    /// Column headers. Returns the left edge and width of every column.
    fn header_ui(&mut self, ui: &mut egui::Ui) -> [(f32, f32); 4] {
        let avail = ui.available_width();
        let (h, _) = ui.allocate_exact_size(vec2(avail, 30.0), Sense::hover());
        let mut widths = self.cols;
        // a narrow window shortens the name first, so date, type and size stay readable
        widths[0] = widths[0].min(avail - widths[1] - widths[2] - widths[3]).max(170.0);
        let mut x = h.left();
        let cols = widths.map(|w| {
            let c = (x, w);
            x += w;
            c
        });

        let all = !self.visible.is_empty() && self.selected.len() == self.visible.len();
        let labels = [
            (SortKey::Name, "Name"),
            (SortKey::Modified, tr("Date modified", "Änderungsdatum")),
            (SortKey::Kind, if self.searching() { tr("Folder", "Ordner") } else { tr("Type", "Typ") }),
            (SortKey::Size, tr("Size", "Größe")),
        ];
        for (i, (key, label)) in labels.into_iter().enumerate() {
            let (x, w) = cols[i];
            let pad = if i == 0 { 28.0 } else { 0.0 };
            let cell = Rect::from_min_size(pos2(x + pad, h.top()), vec2(w - pad, 26.0));
            let resp = ui.interact(cell, ui.id().with(("hdr", i)), Sense::click());
            let p = ui.painter();
            if resp.hovered() {
                p.rect_filled(cell, 0.0, HOVER);
            }
            text_at(p, cell.left() + 6.0, h.top() + 12.0, cell.width() - 12.0, label, FONT, TEXT2);
            if self.sort_key == key {
                let g = if self.sort_asc { glyph::CHEVRON_UP } else { glyph::DOWN };
                glyph_at(p, pos2(x + w * 0.5, h.top() + 4.0), g, 8.0, MUTED);
            }
            // the folder column of search results can't be sorted
            if resp.clicked() && !(key == SortKey::Kind && self.searching()) {
                self.cmds.push(Cmd::SetSort(key, None));
            }
            let edge = x + w;
            p.vline(edge.round() + 0.5, h.top()..=h.top() + 25.0, Stroke::new(1.0_f32, COL_LINE));
        }
        // after all headers, so that the next header does not cover half of the grip
        for (i, (x, w)) in cols.into_iter().enumerate() {
            let edge = x + w;
            let grip = Rect::from_min_size(pos2(edge - 4.0, h.top()), vec2(8.0, 26.0));
            let drag = ui
                .interact(grip, ui.id().with(("grip", i)), Sense::drag())
                .on_hover_and_drag_cursor(egui::CursorIcon::ResizeHorizontal);
            if drag.dragged() {
                self.cols[i] = (w + drag.drag_delta().x).clamp(50.0, 900.0);
            }
        }
        let r = Rect::from_min_size(pos2(h.left() + 12.0, h.top() + 6.0), vec2(12.0, 12.0));
        if ui.interact(r.expand(5.0), ui.id().with("check-all"), Sense::click()).clicked() {
            self.cmds.push(if all { Cmd::ClearSelection } else { Cmd::SelectAll });
        }
        checkbox(ui.painter(), r, all);
        cols
    }

    fn cut_paths(&self) -> HashSet<PathBuf> {
        match &self.clipboard {
            Some((p, true)) => p.iter().cloned().collect(),
            _ => HashSet::new(),
        }
    }

    fn end_rename(&mut self, st: Option<RenameState>, edit: Option<Edit>) {
        match (st, edit) {
            (Some(st), Some(Edit::Commit)) => self.finish_rename(st),
            (Some(_), Some(Edit::Cancel)) => {}
            (st, _) => self.rename = st,
        }
    }

    fn details_ui(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing.y = 0.0;
        let cols = self.header_ui(ui);
        self.grid_cols = 1;
        if self.visible.is_empty() {
            self.empty_message(ui);
            return;
        }
        let row_h = if self.compact { 21.0 } else { 32.0 };
        let here = self.current_dir().map(|d| d.to_path_buf());
        let icon_px = px(ui, 16.0);
        let cut = self.cut_paths();
        let editable = self.current_dir().is_some();
        let searching = self.searching();
        let scroll_to = self.scroll_to.take();
        let mut rename = self.rename.take();
        let mut edit = None;
        let left = ui.max_rect().left();
        let right = (cols[3].0 + cols[3].1).min(ui.max_rect().right());
        let count = self.visible.len();
        let mut area = egui::ScrollArea::vertical().drag_to_scroll(false);
        if let Some(y) = self.band_scroll.take() {
            area = area.vertical_scroll_offset(y);
        }
        let App { visible, entries, selected, icons, cmds, nav_gen, zones, drop_hover, band_start, cursor, .. } = self;

        let out = area
            .id_salt(("details", *nav_gen))
            .auto_shrink([false, false])
            .show_rows(ui, row_h, visible.len(), |ui, range| {
                if let Some(i) = scroll_to {
                    let y = ui.cursor().top() + (i as f32 - range.start as f32) * row_h;
                    ui.scroll_to_rect(Rect::from_min_size(pos2(left, y), vec2(1.0, row_h)), None);
                }
                for vi in range {
                    let Some(e) = entries.get(visible[vi]) else { continue };
                    let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), row_h), Sense::hover());
                    let rect = Rect::from_min_max(pos2(left + 14.0, line.top()), pos2(right, line.bottom()));
                    let resp = ui.interact(rect, ui.id().with(("row", vi)), Sense::click_and_drag());
                    let check = Rect::from_center_size(pos2(left + 23.0, rect.center().y), vec2(12.0, 12.0));
                    let toggle = ui.interact(check.expand(4.0), ui.id().with(("check", vi)), Sense::click());
                    let mut hover = resp.hovered() || toggle.hovered();
                    if e.is_dir {
                        hover |= drop_hover.as_ref() == Some(&e.path);
                        zones.push((rect.intersect(ui.clip_rect()), e.path.clone()));
                    }
                    let sel = selected.contains(&e.path);
                    let p = ui.painter();
                    if sel {
                        p.rect_filled(rect, 0.0, ROW_SELECT);
                    } else if hover {
                        p.rect_filled(rect, 0.0, ROW_HOVER);
                    }
                    if sel || hover {
                        checkbox(p, check, sel);
                    }
                    let cy = rect.center().y;
                    let dim = cut.contains(&e.path);
                    let ir = Rect::from_min_size(pos2(left + 32.0, cy - 8.0), vec2(16.0, 16.0));
                    paint_tex(p, ir, entry_icon(icons, e, icon_px, false), dim);
                    let col = if dim { MUTED } else { TEXT };
                    let name_w = cols[0].1 - 56.0;
                    let text_w = text_at(p, left + 52.0, cy, name_w, &e.name, FONT, col);
                    let col = if dim { MUTED } else { TEXT2 };
                    // search results say where they are; the icon already shows the type
                    let folder = e.path.parent().filter(|_| searching).map(|f| {
                        let inside = here.as_deref().and_then(|h| f.strip_prefix(h).ok());
                        inside.unwrap_or(f).display().to_string()
                    });
                    for (i, text) in [(1, e.date()), (2, folder.as_deref().unwrap_or_else(|| e.kind()))] {
                        text_at(p, cols[i].0 + 7.0, cy, cols[i].1 - 12.0, text, FONT, col);
                    }
                    if !e.is_dir {
                        let w = text_width(p, e.size_text()).min(cols[3].1 - 12.0);
                        text_at(p, cols[3].0 + cols[3].1 - 7.0 - w, cy, w + 1.0, e.size_text(), FONT, col);
                    }
                    if toggle.clicked() {
                        cmds.push(Cmd::Toggle(e.path.clone()));
                    }
                    // like Windows: dragging the name moves the file, dragging the empty part of a row selects
                    let on_name = ui
                        .input(|i| i.pointer.press_origin())
                        .is_some_and(|o| (left + 30.0..=left + 54.0 + text_w).contains(&o.x));
                    let band = !sel && !on_name;
                    *band_start |= band && resp.drag_started_by(egui::PointerButton::Primary);
                    row_actions(ui, &resp, e, sel, editable, !band, cursor, searching, cmds);
                    if let Some(st) = rename.as_mut().filter(|st| st.path == e.path) {
                        let w = (text_width(ui.painter(), &st.text) + 20.0).clamp(60.0, name_w.max(60.0) + 6.0);
                        let r = Rect::from_min_size(pos2(left + 48.0, cy - 10.0), vec2(w, 20.0));
                        edit = rename_box(ui, r, st);
                    }
                }
            });
        let grid = Grid { left: 14.0, cell: vec2(right - left, row_h), item_w: right - left - 14.0, cols: 1, count };
        self.band_ui(ui, out.inner_rect, out.state.offset.y, grid);
        self.end_rename(rename, edit);
    }

    fn icons_ui(&mut self, ui: &mut egui::Ui, view: View) {
        if self.visible.is_empty() {
            self.empty_message(ui);
            return;
        }
        let (icon, cell_w) = match view {
            View::ExtraLarge => (256.0, 272.0),
            View::Large => (96.0, 114.0),
            _ => (48.0, 90.0),
        };
        let cell_h = icon + 46.0;
        let count = (((ui.available_width() - 16.0) / cell_w).floor() as usize).max(1);
        self.grid_cols = count;
        let rows = self.visible.len().div_ceil(count);
        let icon_px = px(ui, icon);
        let cut = self.cut_paths();
        let editable = self.current_dir().is_some();
        let searching = self.searching();
        let scroll_to = self.scroll_to.take();
        let mut rename = self.rename.take();
        let mut edit = None;
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        let left = ui.max_rect().left() + 12.0;
        let total = self.visible.len();
        let mut area = egui::ScrollArea::vertical().drag_to_scroll(false);
        if let Some(y) = self.band_scroll.take() {
            area = area.vertical_scroll_offset(y);
        }
        let App { visible, entries, selected, icons, cmds, nav_gen, zones, drop_hover, cursor, .. } = self;

        // only the rows that are on screen are laid out and painted
        let out = area
            .id_salt(("icons", *nav_gen))
            .auto_shrink([false, false])
            .show_rows(ui, cell_h, rows, |ui, range| {
                if let Some(i) = scroll_to {
                    let y = ui.cursor().top() + ((i / count) as f32 - range.start as f32) * cell_h;
                    ui.scroll_to_rect(Rect::from_min_size(pos2(left, y), vec2(1.0, cell_h)), None);
                }
                for row in range {
                    let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), cell_h), Sense::hover());
                    for c in 0..count {
                        let vi = row * count + c;
                        let Some(e) = visible.get(vi).and_then(|&i| entries.get(i)) else { break };
                        let min = pos2(left + c as f32 * cell_w, line.top() + 2.0);
                        let rect = Rect::from_min_size(min, vec2(cell_w - 4.0, cell_h - 4.0));
                        let resp = ui.interact(rect, ui.id().with(("cell", vi)), Sense::click_and_drag());
                        let check = Rect::from_min_size(rect.min + vec2(4.0, 4.0), vec2(12.0, 12.0));
                        let toggle = ui.interact(check.expand(3.0), ui.id().with(("check", vi)), Sense::click());
                        let mut hover = resp.hovered() || toggle.hovered();
                        if e.is_dir {
                            hover |= drop_hover.as_ref() == Some(&e.path);
                            zones.push((rect.intersect(ui.clip_rect()), e.path.clone()));
                        }
                        let sel = selected.contains(&e.path);
                        let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
                        if sel {
                            p.rect_filled(rect, 0.0, ROW_SELECT);
                        } else if hover {
                            p.rect_filled(rect, 0.0, ROW_HOVER);
                        }
                        let dim = cut.contains(&e.path);
                        let ir = Rect::from_min_size(
                            pos2(rect.center().x - icon * 0.5, rect.top() + 4.0),
                            vec2(icon, icon),
                        );
                        paint_tex(&p, ir, entry_icon(icons, e, icon_px, true), dim);
                        if sel || hover {
                            checkbox(&p, check, sel);
                        }
                        let col = if dim { MUTED } else { TEXT };
                        let mut job = egui::text::LayoutJob::simple(
                            e.name.clone(),
                            FontId::proportional(FONT),
                            col,
                            rect.width() - 6.0,
                        );
                        job.wrap.max_rows = 2;
                        job.wrap.break_anywhere = !e.name.contains(' ');
                        job.halign = Align::Center;
                        let galley = p.layout_job(job);
                        p.galley(pos2(rect.center().x, ir.bottom() + 3.0), galley, col);
                        if toggle.clicked() {
                            cmds.push(Cmd::Toggle(e.path.clone()));
                        }
                        row_actions(ui, &resp, e, sel, editable, true, cursor, searching, cmds);
                        if let Some(st) = rename.as_mut().filter(|st| st.path == e.path) {
                            let r = Rect::from_min_size(pos2(rect.left(), ir.bottom() + 2.0), vec2(rect.width(), 20.0));
                            edit = rename_box(ui, r, st);
                        }
                    }
                }
            });
        let grid = Grid { left: 12.0, cell: vec2(cell_w, cell_h), item_w: cell_w - 4.0, cols: count, count: total };
        self.band_ui(ui, out.inner_rect, out.state.offset.y, grid);
        self.end_rename(rename, edit);
    }

    // -------------------------------------------------------------- dialogs
    pub(crate) fn dialogs_ui(&mut self, ctx: &egui::Context) {
        // Returns the index of the pressed button, first button on the right.
        fn dialog(ctx: &egui::Context, title: &str, text: &str, buttons: &[&str]) -> Option<usize> {
            let mut hit = None;
            egui::Window::new(egui::RichText::new(title).size(14.0))
                .id(egui::Id::new("dialog"))
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.set_width(380.0);
                    ui.add_space(4.0);
                    ui.label(text);
                    ui.add_space(12.0);
                    let row = vec2(ui.available_width(), 28.0);
                    ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
                        for (i, label) in buttons.iter().enumerate() {
                            let b = egui::Button::new(*label)
                                .min_size(vec2(88.0, 26.0))
                                .fill(Color32::from_rgb(62, 62, 62));
                            if ui.add(b).clicked() {
                                hit = Some(i);
                            }
                        }
                    });
                });
            hit
        }
        let (enter, esc) = ctx.input(|i| (i.key_pressed(Key::Enter), i.key_pressed(Key::Escape)));

        if let Some(paths) = self.confirm_delete.clone() {
            let what = match paths.as_slice() {
                [one] => format!("\"{}\"", file_name(one)),
                many => fsops::fmt_items(many.len()),
            };
            let text = match tr("en", "de") {
                "de" => format!("Möchten Sie {what} in den Papierkorb verschieben?"),
                _ => format!("Move {what} to the Recycle Bin?"),
            };
            let buttons = [tr("Cancel", "Abbrechen"), tr("Delete", "Löschen")];
            let pressed = dialog(ctx, tr("Delete", "Löschen"), &text, &buttons);
            if pressed == Some(1) {
                self.confirm_delete = None;
                self.delete_confirmed(paths);
            } else if pressed.is_some() || esc {
                self.confirm_delete = None;
            }
        }
        if let Some(msg) = self.error.clone() {
            let pressed = dialog(ctx, APP_NAME, &msg, &[tr("Close", "Schließen")]);
            if pressed.is_some() || enter || esc {
                self.error = None;
            }
        }
    }
}
