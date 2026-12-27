//! Mouse dragging inside the window: moving files and the selection rectangle.

use crate::exchange::{self, Dropped};
use crate::fsops;
use crate::lang::tr;
use crate::theme::*;
use crate::{App, Cmd};
use eframe::egui::{self, pos2, vec2, Color32, Key, Pos2, Rect, Stroke, StrokeKind};
use std::collections::HashSet;
use std::path::PathBuf;

/// Selection rectangle; positions are relative to the scrolled content.
pub struct Band {
    start: Pos2,
    /// Selection to keep while dragging with Ctrl
    base: HashSet<PathBuf>,
    hits: Vec<usize>,
}

/// Where the items of the current view lie, so that rows off screen can be hit as well.
pub struct Grid {
    pub left: f32,
    pub cell: egui::Vec2,
    pub item_w: f32,
    pub cols: usize,
    pub count: usize,
}

impl Grid {
    /// Indices of all items touched by `r` (in content coordinates).
    pub fn hits(&self, r: Rect) -> Vec<usize> {
        let mut out = Vec::new();
        if r.bottom() < 0.0 || self.count == 0 {
            return out;
        }
        let first = (r.top().max(0.0) / self.cell.y) as usize;
        let last = ((r.bottom() / self.cell.y) as usize).min((self.count - 1) / self.cols);
        for row in first..=last {
            for col in 0..self.cols {
                let x = self.left + col as f32 * self.cell.x;
                let i = row * self.cols + col;
                if i < self.count && r.left() <= x + self.item_w && r.right() >= x {
                    out.push(i);
                }
            }
        }
        out
    }
}

impl App {
    /// Starts, updates and paints the selection rectangle after the items were drawn.
    pub(crate) fn band_ui(&mut self, ui: &egui::Ui, view: Rect, scroll: f32, grid: Grid) {
        let (down, origin, pos, keep) = ui.input(|i| {
            let p = &i.pointer;
            (p.primary_down(), p.press_origin(), p.latest_pos(), i.modifiers.command)
        });
        let to_content = |p: Pos2| pos2(p.x - view.left(), p.y - view.top() + scroll);
        if std::mem::take(&mut self.band_start) {
            if let Some(o) = origin.filter(|o| view.contains(*o)) {
                let base = if keep { self.selected.clone() } else { HashSet::new() };
                // usize::MAX never matches a real hit list, so the first frame always applies
                self.band = Some(Band { start: to_content(o), base, hits: vec![usize::MAX] });
            }
        }
        if !down {
            self.band = None;
        }
        let (Some(band), Some(pos)) = (&mut self.band, pos) else { return };
        let r = Rect::from_two_pos(band.start, to_content(pos));
        let hits = grid.hits(r);
        if hits != band.hits {
            self.selected = band.base.clone();
            for &i in &hits {
                if let Some(e) = self.visible.get(i).and_then(|&i| self.entries.get(i)) {
                    self.selected.insert(e.path.clone());
                }
            }
            band.hits = hits;
            self.status_dirty = true;
        }
        let shown = r.translate(vec2(view.left(), view.top() - scroll));
        let p = ui.painter().with_clip_rect(view);
        p.rect_filled(shown, 0.0, Color32::from_rgba_unmultiplied(0, 120, 215, 70));
        p.rect_stroke(shown, 0.0, Stroke::new(1.0_f32, Color32::from_rgb(0, 120, 215)), StrokeKind::Inside);

        // scroll on while the pointer is held above or below the list
        let over = (pos.y - view.bottom()).max(0.0) + (pos.y - view.top()).min(0.0);
        if over != 0.0 {
            let max = (grid.count.div_ceil(grid.cols) as f32 * grid.cell.y - view.height()).max(0.0);
            let next = (scroll + over.clamp(-40.0, 40.0) * 0.5).clamp(0.0, max);
            if next != scroll {
                self.band_scroll = Some(next);
                ui.ctx().request_repaint();
            }
        }
    }

    /// Follows files being dragged, by this window or by another program, and drops them.
    pub(crate) fn drag_ui(&mut self, ctx: &egui::Context) {
        let mut shown: Option<(Pos2, usize, Option<PathBuf>, bool)> = None;
        if let Some(paths) = self.drag.take() {
            let (down, released, pos, m, esc) = ctx.input(|i| {
                let p = &i.pointer;
                (p.primary_down(), p.primary_released(), p.interact_pos(), i.modifiers, i.key_pressed(Key::Escape))
            });
            let over = pos.and_then(|p| exchange::zone_at(&self.zones, p)).cloned();
            let hit = over.and_then(|t| fsops::drop_moves(&paths, &t, m.command, m.shift).map(|mv| (t, mv)));
            if esc {
                // cancelled: the rest of the mouse movement does nothing
            } else if released || !down {
                if let (true, Some((target, moves))) = (released, hit) {
                    self.cmds.push(Cmd::Transfer(Dropped { paths, target, moves }));
                }
            } else if exchange::dragging_outside(self.window) {
                self.cmds.push(Cmd::DragOut(paths));
            } else {
                if let Some(pos) = pos {
                    let moves = hit.as_ref().is_some_and(|h| h.1);
                    shown = Some((pos, paths.len(), hit.map(|h| h.0), moves));
                }
                self.drag = Some(paths);
            }
        }
        {
            let mut s = self.drops.lock().unwrap();
            s.zones.clone_from(&self.zones);
            s.scale = ctx.pixels_per_point();
            if let Some(h) = &s.hover {
                shown = Some((h.pos, h.count, h.target.clone(), h.moves));
            }
            self.cmds.extend(s.dropped.drain(..).map(Cmd::Transfer));
        }

        let target = shown.as_ref().and_then(|s| s.2.clone());
        if target != self.drop_hover {
            self.drop_hover = target;
            ctx.request_repaint(); // the highlight is painted with the rows
        }
        let Some((pos, count, target, moves)) = shown else { return };
        let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("drag-badge"));
        let p = ctx.layer_painter(layer);
        let mut text = fsops::fmt_items(count);
        if let Some(t) = &target {
            let name = self.loc_name(&crate::Location::Dir(t.clone()));
            text = match (tr("en", "de"), moves) {
                ("de", true) => format!("{text} nach {name} verschieben"),
                ("de", false) => format!("{text} nach {name} kopieren"),
                (_, true) => format!("Move {text} to {name}"),
                (_, false) => format!("Copy {text} to {name}"),
            };
        }
        let w = text_width(&p, &text).min(360.0) + 16.0;
        let screen = ctx.screen_rect();
        let min = pos2(
            (pos.x + 14.0).min(screen.right() - w - 4.0),
            (pos.y + 18.0).min(screen.bottom() - 28.0),
        );
        let r = Rect::from_min_size(min, vec2(w, 24.0));
        p.rect_filled(r, 4.0, Color32::from_rgb(44, 44, 44));
        p.rect_stroke(r, 4.0, Stroke::new(1.0_f32, FIELD_LINE), StrokeKind::Inside);
        text_at(&p, r.left() + 8.0, r.center().y, 360.0, &text, FONT, if target.is_some() { TEXT } else { MUTED });
    }

    /// Runs copying and moving in the background so that large files never freeze the window.
    pub(crate) fn transfer(&mut self, job: Dropped) {
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let (done, errors) = fsops::transfer(&job.paths, &job.target, job.moves);
            let _ = tx.send((job.target, done, errors));
            ctx.request_repaint();
        });
        self.jobs.push(rx);
    }

    pub(crate) fn poll_jobs(&mut self, ctx: &egui::Context) {
        let mut finished = Vec::new();
        self.jobs.retain(|rx| match rx.try_recv() {
            Ok(r) => {
                finished.push(r);
                false
            }
            Err(e) => e == std::sync::mpsc::TryRecvError::Empty,
        });
        for (target, done, errors) in finished {
            self.reload();
            if self.current_dir() == Some(target.as_path()) && !done.is_empty() {
                self.selected = done.into_iter().collect();
            }
            if !errors.is_empty() {
                self.error = Some(errors.join("\n"));
            }
        }
        if (!self.jobs.is_empty() || self.lan.busy()) && ctx.input(|i| i.viewport().close_requested()) {
            // closing now would leave a half-written file behind
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            let text = tr(
                "Files are still being copied. Please close the window when that is done.",
                "Es werden noch Dateien übertragen. Bitte das Fenster erst danach schließen.",
            );
            self.error = Some(text.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn band_hits() {
        let rect = |x0, y0, x1, y1| Rect::from_min_max(pos2(x0, y0), pos2(x1, y1));
        let list = Grid { left: 14.0, cell: vec2(500.0, 20.0), item_w: 500.0, cols: 1, count: 5 };
        assert_eq!(list.hits(rect(20.0, 25.0, 30.0, 65.0)), vec![1, 2, 3]);
        assert_eq!(list.hits(rect(20.0, 95.0, 30.0, 900.0)), vec![4]);
        assert!(list.hits(rect(20.0, 200.0, 30.0, 300.0)).is_empty());
        assert!(list.hits(rect(0.0, 0.0, 10.0, 90.0)).is_empty());
        let icons = Grid { left: 10.0, cell: vec2(100.0, 100.0), item_w: 90.0, cols: 3, count: 5 };
        assert_eq!(icons.hits(rect(120.0, 50.0, 350.0, 150.0)), vec![1, 2, 4]);
        assert_eq!(icons.hits(rect(-50.0, -50.0, 20.0, 10.0)), vec![0]);
    }
}
