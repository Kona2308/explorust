//! Colours, fonts and small widgets, measured from the Windows 11 File Explorer (dark mode).

use eframe::egui::{
    self, pos2, vec2, Align2, Color32, FontFamily, FontId, Painter, Rect, Response, Sense, Shape, Stroke,
    StrokeKind, Vec2,
};

pub const BG: Color32 = Color32::from_rgb(25, 25, 25);
pub const BAR: Color32 = Color32::from_rgb(32, 32, 32);
pub const STATUS: Color32 = Color32::from_rgb(28, 28, 28);
pub const LINE: Color32 = Color32::from_rgb(43, 43, 43);
pub const BAR_LINE: Color32 = Color32::from_rgb(58, 58, 58);
pub const FIELD_LINE: Color32 = Color32::from_rgb(83, 83, 83);
pub const COL_LINE: Color32 = Color32::from_rgb(99, 99, 99);
pub const HOVER: Color32 = Color32::from_rgb(45, 45, 45);
pub const NAV_ACTIVE: Color32 = Color32::from_rgb(51, 51, 51);
pub const ROW_HOVER: Color32 = Color32::from_rgb(77, 77, 77);
pub const ROW_SELECT: Color32 = Color32::from_rgb(119, 119, 119);
pub const CHECK: Color32 = Color32::from_rgb(0, 95, 184);
pub const ICON_BLUE: Color32 = Color32::from_rgb(76, 194, 255);
pub const TEXT: Color32 = Color32::from_rgb(255, 255, 255);
pub const TEXT2: Color32 = Color32::from_rgb(222, 222, 222);
pub const MUTED: Color32 = Color32::from_rgb(140, 140, 140);
pub const DISABLED: Color32 = Color32::from_rgb(100, 100, 100);
pub const BAR_FREE: Color32 = Color32::from_rgb(230, 230, 230);
pub const BAR_USED: Color32 = Color32::from_rgb(38, 160, 218);
pub const BAR_FULL: Color32 = Color32::from_rgb(218, 38, 38);
const MENU_BG: Color32 = Color32::from_rgb(44, 44, 44);
const MENU_HOVER: Color32 = Color32::from_rgb(56, 56, 56);
const MENU_LINE: Color32 = Color32::from_rgb(64, 64, 64);

pub const FONT: f32 = 12.0;

/// Code points of "Segoe Fluent Icons" / "Segoe MDL2 Assets".
pub mod glyph {
    pub const BACK: &str = "\u{E72B}";
    pub const FORWARD: &str = "\u{E72A}";
    pub const UP: &str = "\u{E74A}";
    pub const DOWN: &str = "\u{E70D}";
    pub const CHEVRON_UP: &str = "\u{E70E}";
    pub const RIGHT: &str = "\u{E76C}";
    pub const REFRESH: &str = "\u{E72C}";
    pub const SEARCH: &str = "\u{E721}";
    pub const CLOSE: &str = "\u{E711}";
    pub const CHECK: &str = "\u{E73E}";
    pub const BULLET: &str = "\u{E915}";
    pub const FOLDER: &str = "\u{E8B7}";
    pub const DOCUMENT: &str = "\u{E8A5}";
    pub const OPEN: &str = "\u{E8E5}";
    pub const PATH: &str = "\u{E8C8}";
    pub const INFO: &str = "\u{E946}";
    pub const PASTE: &str = "\u{E77F}";
}

pub fn icon_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("icons".into()))
}

pub fn setup_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let mut load = |name: &str, file: &str| match std::fs::read(format!("C:\\Windows\\Fonts\\{file}")) {
        Ok(bytes) => {
            let data = std::sync::Arc::new(egui::FontData::from_owned(bytes));
            fonts.font_data.insert(name.to_string(), data);
            true
        }
        Err(_) => false,
    };
    let main = load("ui-main", "segoeui.ttf");
    let symbols = load("ui-symbols", "seguisym.ttf");
    let icons = load("ui-icons", "SegoeIcons.ttf") || load("ui-icons", "segmdl2.ttf");
    let text = fonts.families.entry(FontFamily::Proportional).or_default();
    if main {
        text.insert(0, "ui-main".into());
    }
    if symbols {
        text.push("ui-symbols".into());
    }
    let mut icon_family = text.clone();
    if icons {
        icon_family.insert(0, "ui-icons".into());
    }
    fonts.families.insert(FontFamily::Name("icons".into()), icon_family);
    ctx.set_fonts(fonts);
}

pub fn setup_style(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    let mut style = (*ctx.style()).clone();
    style.visuals = egui::Visuals::dark();
    let v = &mut style.visuals;
    v.panel_fill = BG;
    v.window_fill = MENU_BG;
    v.window_stroke = Stroke::new(1.0_f32, MENU_LINE);
    v.window_corner_radius = 8.0.into();
    v.menu_corner_radius = 8.0.into();
    v.extreme_bg_color = BG;
    v.selection.bg_fill = Color32::from_rgb(0, 120, 215);
    v.selection.stroke = Stroke::new(1.0_f32, TEXT);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, LINE);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    for (w, fill) in [
        (&mut v.widgets.inactive, Color32::TRANSPARENT),
        (&mut v.widgets.hovered, HOVER),
        (&mut v.widgets.active, Color32::from_rgb(40, 40, 40)),
        (&mut v.widgets.open, HOVER),
    ] {
        w.weak_bg_fill = fill;
        w.bg_stroke = Stroke::NONE;
        w.fg_stroke = Stroke::new(1.0_f32, TEXT);
        w.corner_radius = 4.0.into();
        w.expansion = 0.0;
    }
    style.spacing.menu_margin = egui::Margin::same(4);
    style.spacing.scroll.bar_width = 6.0;
    style.animation_time = 0.0; // no fade animations: snappier, fewer repaints
    for s in [egui::TextStyle::Body, egui::TextStyle::Button] {
        style.text_styles.insert(s, FontId::proportional(FONT));
    }
    ctx.set_style(style);
}

// ------------------------------------------------------------------ text

/// One line of text, shortened with "…" when it does not fit.
pub fn text_at(p: &Painter, left: f32, center_y: f32, max_w: f32, text: &str, size: f32, color: Color32) -> f32 {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), FontId::proportional(size), color);
    job.wrap = egui::text::TextWrapping {
        max_width: max_w.max(0.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let galley = p.layout_job(job);
    let w = galley.size().x;
    let pos = pos2(left, (center_y - galley.size().y * 0.5).round());
    p.galley(pos, galley, color);
    w
}

pub fn text_width(p: &Painter, text: &str) -> f32 {
    p.layout_no_wrap(text.to_string(), FontId::proportional(FONT), TEXT).size().x
}

pub fn glyph_at(p: &Painter, center: egui::Pos2, g: &str, size: f32, color: Color32) {
    p.text(center, Align2::CENTER_CENTER, g, icon_font(size), color);
}

/// Paints a shell icon centred in `r`, keeping its proportions.
pub fn paint_tex(p: &Painter, r: Rect, tex: Option<&egui::TextureHandle>, dim: bool) {
    let Some(tex) = tex else { return };
    let s = tex.size_vec2();
    let f = (r.width() / s.x).min(r.height() / s.y);
    let size = s * f;
    let ppp = p.ctx().pixels_per_point();
    let min = r.center() - size * 0.5;
    let min = pos2((min.x * ppp).round() / ppp, (min.y * ppp).round() / ppp);
    let tint = if dim { Color32::from_white_alpha(120) } else { Color32::WHITE };
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    p.image(tex.id(), Rect::from_min_size(min, size), uv, tint);
}

// ------------------------------------------------------------------ buttons

/// Clickable area with the usual rounded hover background.
pub fn hit(ui: &egui::Ui, rect: Rect, id: &str, enabled: bool, tip: &str) -> bool {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let resp = ui.interact(rect, ui.id().with(id), sense);
    if enabled && resp.hovered() {
        ui.painter().rect_filled(rect, 4.0, HOVER);
    }
    let resp = if tip.is_empty() { resp } else { resp.on_hover_text(tip) };
    enabled && resp.clicked()
}

/// Invisible menu button filling `rect`; the caller paints the face on top of it.
pub fn menu_at(ui: &mut egui::Ui, rect: Rect, id: impl std::hash::Hash, enabled: bool, add: impl FnOnce(&mut egui::Ui)) -> Response {
    let mut child = ui.new_child(egui::UiBuilder::new().id_salt(id).max_rect(rect));
    child.spacing_mut().button_padding = Vec2::ZERO;
    if !enabled {
        child.disable();
    }
    let button = egui::Button::new("").min_size(rect.size());
    egui::menu::menu_custom_button(&mut child, button, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        add(ui)
    })
    .response
}

pub fn checkbox(p: &Painter, r: Rect, on: bool) {
    if on {
        p.rect_filled(r, 3.0, CHECK);
        glyph_at(p, r.center(), glyph::CHECK, 9.0, TEXT);
    } else {
        p.rect_filled(r, 3.0, Color32::from_rgb(243, 243, 243));
    }
}

// ------------------------------------------------------------------ menus

const MENU_W: f32 = 250.0;

pub fn menu_item(ui: &mut egui::Ui, icon: &str, label: &str, shortcut: &str, enabled: bool) -> bool {
    ui.set_min_width(MENU_W);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width().min(MENU_W), 28.0), sense);
    let p = ui.painter();
    if enabled && resp.hovered() {
        p.rect_filled(r, 4.0, MENU_HOVER);
    }
    let col = if enabled { TEXT } else { DISABLED };
    glyph_at(p, pos2(r.left() + 18.0, r.center().y), icon, 14.0, col);
    let key_w = if shortcut.is_empty() { 0.0 } else { text_width(p, shortcut) + 12.0 };
    text_at(p, r.left() + 38.0, r.center().y, r.width() - 46.0 - key_w, label, FONT, col);
    if key_w > 0.0 {
        text_at(p, r.right() - key_w, r.center().y, key_w, shortcut, FONT, MUTED);
    }
    let clicked = enabled && resp.clicked();
    if clicked {
        ui.close_menu();
    }
    clicked
}

pub fn menu_choice(ui: &mut egui::Ui, on: bool, label: &str) -> bool {
    menu_item(ui, if on { glyph::BULLET } else { "" }, label, "", true)
}

pub fn menu_check(ui: &mut egui::Ui, on: bool, label: &str) -> bool {
    menu_item(ui, if on { glyph::CHECK } else { "" }, label, "", true)
}

pub fn menu_sep(ui: &mut egui::Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width().min(MENU_W), 7.0), Sense::hover());
    ui.painter().hline(r.x_range(), r.center().y.round() + 0.5, Stroke::new(1.0_f32, MENU_LINE));
}

// ------------------------------------------------------------------ command bar icons

#[derive(Clone, Copy, PartialEq)]
pub enum Tool {
    New,
    Cut,
    Copy,
    Paste,
    Rename,
    Share,
    Delete,
    Sort,
    ViewList,
    ViewIcons,
    More,
}

/// The two-coloured 16x16 line icons of the Windows 11 command bar.
pub fn tool_icon(p: &Painter, center: egui::Pos2, icon: Tool, enabled: bool) {
    let (main, blue) = if enabled {
        (Color32::from_rgb(224, 224, 224), ICON_BLUE)
    } else {
        (Color32::from_rgb(92, 92, 92), Color32::from_rgb(44, 92, 120))
    };
    let o = center - vec2(8.0, 8.0);
    let at = |x: f32, y: f32| pos2(o.x + x, o.y + y);
    let path = |pts: &[(f32, f32)], c: Color32| {
        p.add(Shape::line(pts.iter().map(|&(x, y)| at(x, y)).collect(), Stroke::new(1.1_f32, c)));
    };
    let boxed = |x0: f32, y0: f32, x1: f32, y1: f32, c: Color32| {
        p.rect_stroke(
            Rect::from_min_max(at(x0, y0), at(x1, y1)),
            2.0,
            Stroke::new(1.1_f32, c),
            StrokeKind::Middle,
        );
    };
    match icon {
        Tool::New => {
            p.circle_stroke(at(8.0, 8.0), 7.2, Stroke::new(1.1_f32, main));
            path(&[(8.0, 4.8), (8.0, 11.2)], blue);
            path(&[(4.8, 8.0), (11.2, 8.0)], blue);
        }
        Tool::Cut => {
            path(&[(3.5, 0.5), (10.6, 11.0)], main);
            path(&[(12.5, 0.5), (5.4, 11.0)], main);
            p.circle_stroke(at(3.7, 13.0), 2.4, Stroke::new(1.1_f32, blue));
            p.circle_stroke(at(12.3, 13.0), 2.4, Stroke::new(1.1_f32, blue));
        }
        Tool::Copy => {
            path(&[(2.5, 3.0), (2.5, 13.5), (4.0, 15.2), (11.0, 15.2)], main);
            boxed(4.6, 0.8, 13.6, 13.0, blue);
        }
        Tool::Paste => {
            path(&[(5.0, 15.2), (1.6, 15.2), (1.6, 2.2), (4.0, 2.2)], main);
            path(&[(10.0, 2.2), (12.4, 2.2), (12.4, 4.4)], main);
            boxed(4.2, 0.8, 9.8, 3.4, main);
            boxed(7.0, 5.6, 14.4, 15.2, blue);
        }
        Tool::Rename => {
            path(&[(9.0, 3.2), (0.8, 3.2), (0.8, 12.8), (9.0, 12.8)], main);
            path(&[(13.0, 3.2), (15.4, 3.2), (15.4, 12.8), (13.0, 12.8)], main);
            path(&[(11.0, 0.8), (11.0, 15.2)], blue);
            path(&[(9.0, 0.8), (13.0, 0.8)], blue);
            path(&[(9.0, 15.2), (13.0, 15.2)], blue);
            path(&[(3.2, 8.0), (8.6, 8.0)], blue);
        }
        Tool::Share => {
            path(&[(6.0, 2.6), (1.4, 2.6), (1.4, 14.8), (13.0, 14.8), (13.0, 11.6)], main);
            path(
                &[
                    (9.6, 1.0),
                    (15.0, 5.8),
                    (9.6, 10.4),
                    (9.6, 7.8),
                    (4.4, 10.8),
                    (6.0, 5.8),
                    (9.6, 3.8),
                    (9.6, 1.0),
                ],
                blue,
            );
        }
        Tool::Delete => {
            path(&[(0.8, 3.0), (15.2, 3.0)], main);
            path(&[(5.8, 3.0), (6.2, 0.9), (9.8, 0.9), (10.2, 3.0)], main);
            path(&[(2.6, 3.0), (3.8, 15.2), (12.2, 15.2), (13.4, 3.0)], main);
            path(&[(6.4, 6.2), (6.4, 12.0)], main);
            path(&[(9.6, 6.2), (9.6, 12.0)], main);
        }
        Tool::Sort => {
            path(&[(4.6, 14.4), (4.6, 1.6)], main);
            path(&[(0.8, 5.4), (4.6, 1.6), (8.0, 5.0)], main);
            path(&[(11.4, 1.6), (11.4, 14.4)], blue);
            path(&[(8.0, 11.0), (11.4, 14.4), (15.2, 10.6)], blue);
        }
        Tool::ViewList => {
            for y in [2.5, 6.5, 10.5, 14.5] {
                path(&[(0.0, y), (16.0, y)], main);
            }
        }
        Tool::ViewIcons => {
            for y in [1.6, 9.6] {
                boxed(0.8, y, 5.2, y + 4.4, main);
                path(&[(8.4, y + 2.2), (15.6, y + 2.2)], main);
            }
        }
        Tool::More => {
            for x in [2.0, 8.0, 14.0] {
                p.circle_filled(at(x, 8.0), 1.5, main);
            }
        }
    }
}
