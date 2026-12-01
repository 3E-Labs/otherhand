//! The 3E look: white paper, near-black ink, cobalt for the one thing to press, signal orange only
//! for "needs you", soft tinted panels with large corners, and four type sizes: title, section,
//! body, small.
//!
//! Type is the site's too, all free to embed (SIL Open Font License, texts in assets/fonts):
//! Space Grotesk Bold for headings, Geist for text, Geist Mono for codes and the check words.
//! The 3E mark is the site's own logo drawing, shipped as a small coverage mask and tinted here.
//! The device and button icons are drawn in code (no icon font, nothing extra to license).

use egui::{Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, RichText, Shape, Stroke, TextStyle, Vec2};
use std::sync::Arc;

pub const PAPER: Color32 = Color32::from_rgb(0xFF, 0xFF, 0xFF);
pub const PAPER_2: Color32 = Color32::from_rgb(0xFA, 0xFA, 0xF8);
pub const PAPER_3: Color32 = Color32::from_rgb(0xF4, 0xF4, 0xF1);
/// A calm tinted panel: the background of cards and of the device list.
pub const PANEL: Color32 = Color32::from_rgb(0xF6, 0xF7, 0xFA);
pub const INK: Color32 = Color32::from_rgb(0x0B, 0x0B, 0x0C);
pub const INK_SOFT: Color32 = Color32::from_rgb(0x5E, 0x62, 0x6B);
/// Hairline for the few places that need one (inputs, outlined buttons).
pub const LINE: Color32 = Color32::from_rgb(0xE3, 0xE5, 0xEA);
pub const BUTTON_LINE: Color32 = Color32::from_rgb(0xBF, 0xC5, 0xD2);
/// Cobalt: the one primary button on a screen, links, the chosen option.
pub const ACCENT: Color32 = Color32::from_rgb(0x1F, 0x3C, 0xFF);
pub const COBALT_50: Color32 = Color32::from_rgb(0xF1, 0xF3, 0xFF);
pub const COBALT_100: Color32 = Color32::from_rgb(0xE2, 0xE7, 0xFF);
/// Signal orange: only for "needs you" (a step still to do, a banner asking for a decision).
pub const SIGNAL: Color32 = Color32::from_rgb(0xF2, 0x5C, 0x12);
/// The darker orange for text on white (AA contrast).
pub const SIGNAL_INK: Color32 = Color32::from_rgb(0xC2, 0x41, 0x0C);
pub const SIGNAL_50: Color32 = Color32::from_rgb(0xFF, 0xF4, 0xEC);
/// Something went wrong. Kept apart from signal orange so a failure never reads as a request.
pub const ERROR: Color32 = Color32::from_rgb(0xB3, 0x26, 0x1E);
pub const ERROR_50: Color32 = Color32::from_rgb(0xFD, 0xF0, 0xEF);

/// The four sizes the screens use, and nothing else.
pub const T_TITLE: f32 = 26.0;
pub const T_SECTION: f32 = 18.0;
pub const T_BODY: f32 = 15.0;
pub const T_SMALL: f32 = 13.0;

/// Large corners: cards and tiles, notices, buttons.
pub const RADIUS_CARD: u8 = 18;
pub const RADIUS_NOTICE: u8 = 14;
pub const RADIUS_BUTTON: u8 = 12;

pub fn display_family() -> FontFamily {
    FontFamily::Name("display".into())
}

pub fn semibold_family() -> FontFamily {
    FontFamily::Name("semibold".into())
}

pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let faces: [(&str, &'static [u8]); 4] = [
        ("geist", include_bytes!("../assets/fonts/Geist-Regular.ttf")),
        ("geist-semibold", include_bytes!("../assets/fonts/Geist-SemiBold.ttf")),
        ("geist-mono", include_bytes!("../assets/fonts/GeistMono-Regular.ttf")),
        ("space-grotesk", include_bytes!("../assets/fonts/SpaceGrotesk-Bold.ttf")),
    ];
    for (name, bytes) in faces {
        fonts.font_data.insert(name.to_owned(), Arc::new(FontData::from_static(bytes)));
    }
    // The built-in fonts stay behind ours as fallbacks (check marks, arrows).
    let tail = |fonts: &FontDefinitions, f: &FontFamily| fonts.families.get(f).cloned().unwrap_or_default();
    let prop_tail = tail(&fonts, &FontFamily::Proportional);
    let mono_tail = tail(&fonts, &FontFamily::Monospace);
    let with = |first: &str, rest: &[String]| {
        let mut v = vec![first.to_owned()];
        v.extend(rest.iter().cloned());
        v
    };
    fonts.families.insert(FontFamily::Proportional, with("geist", &prop_tail));
    fonts.families.insert(FontFamily::Monospace, with("geist-mono", &mono_tail));
    fonts.families.insert(semibold_family(), with("geist-semibold", &prop_tail));
    fonts.families.insert(display_family(), with("space-grotesk", &prop_tail));
    ctx.set_fonts(fonts);

    ctx.set_theme(egui::Theme::Light);
    ctx.all_styles_mut(|s| {
        s.text_styles.insert(TextStyle::Heading, FontId::new(T_TITLE, display_family()));
        s.text_styles.insert(TextStyle::Body, FontId::new(T_BODY, FontFamily::Proportional));
        s.text_styles.insert(TextStyle::Button, FontId::new(T_BODY, semibold_family()));
        s.text_styles.insert(TextStyle::Small, FontId::new(T_SMALL, FontFamily::Proportional));
        s.text_styles.insert(TextStyle::Monospace, FontId::new(T_BODY, FontFamily::Monospace));
        // Roomy: the screens should breathe.
        s.spacing.item_spacing = Vec2::new(12.0, 12.0);
        s.spacing.button_padding = Vec2::new(20.0, 10.0);
        s.spacing.interact_size.y = 44.0;
        let v = &mut s.visuals;
        v.override_text_color = Some(INK);
        v.panel_fill = PAPER;
        v.window_fill = PAPER;
        v.extreme_bg_color = PAPER_2;
        v.faint_bg_color = PAPER_2;
        v.code_bg_color = PAPER_3;
        v.window_stroke = Stroke::new(1.0, LINE);
        v.selection.bg_fill = COBALT_100;
        v.selection.stroke = Stroke::new(1.0, ACCENT);
        v.hyperlink_color = ACCENT;
        let r = CornerRadius::same(RADIUS_BUTTON);
        let w = &mut v.widgets;
        w.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
        w.noninteractive.fg_stroke = Stroke::new(1.0, INK);
        w.noninteractive.corner_radius = r;
        w.inactive.corner_radius = r;
        w.inactive.weak_bg_fill = PAPER;
        w.inactive.bg_fill = PAPER;
        w.inactive.bg_stroke = Stroke::new(1.0, BUTTON_LINE);
        w.inactive.fg_stroke = Stroke::new(1.0, INK);
        w.hovered.corner_radius = r;
        w.hovered.weak_bg_fill = COBALT_50;
        w.hovered.bg_fill = COBALT_50;
        w.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
        w.hovered.fg_stroke = Stroke::new(1.0, INK);
        w.active.corner_radius = r;
        w.active.weak_bg_fill = COBALT_100;
        w.active.bg_fill = COBALT_100;
        w.active.bg_stroke = Stroke::new(1.0, ACCENT);
        w.active.fg_stroke = Stroke::new(1.0, INK);
        w.open.corner_radius = r;
    });
}

// ---- text -------------------------------------------------------------------------------------

/// The screen's question or name. Size is one of the four scale sizes.
pub fn title(t: impl Into<String>, size: f32) -> RichText {
    RichText::new(t.into()).family(display_family()).size(size).color(INK)
}

/// A section label inside a screen ("When a device connects").
pub fn section(t: impl Into<String>) -> RichText {
    RichText::new(t.into()).family(semibold_family()).size(T_SECTION).color(INK)
}

pub fn strong(t: impl Into<String>) -> RichText {
    RichText::new(t.into()).family(semibold_family()).size(T_BODY).color(INK)
}

pub fn muted(t: impl Into<String>) -> RichText {
    RichText::new(t.into()).size(T_BODY).color(INK_SOFT)
}

pub fn small(t: impl Into<String>) -> RichText {
    RichText::new(t.into()).size(T_SMALL).color(INK_SOFT)
}

// ---- parts ------------------------------------------------------------------------------------

/// A calm tinted panel with no border.
pub fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new().fill(PANEL).corner_radius(RADIUS_CARD).inner_margin(Margin::same(22)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
}

/// A choice the person picks by clicking the whole panel. Returns true when it was clicked.
/// The chosen one is cobalt-outlined; the others stay plain.
pub fn choice(ui: &mut egui::Ui, chosen: bool, title_text: &str, body: &str) -> bool {
    let (fill, stroke) = if chosen { (COBALT_50, Stroke::new(1.5, ACCENT)) } else { (PANEL, Stroke::new(1.0, PANEL)) };
    let resp = egui::Frame::new().fill(fill).stroke(stroke).corner_radius(RADIUS_CARD).inner_margin(Margin::symmetric(20, 16)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.label(strong(title_text));
                ui.label(small(body));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if chosen {
                    tick(ui);
                } else {
                    ui.label(RichText::new("›").size(22.0).color(INK_SOFT));
                }
            });
        });
    });
    ui.interact(resp.response.rect, resp.response.id.with("choice"), egui::Sense::click()).clicked()
}

/// A round line icon tile for a device: the system's icon in cobalt on white.
pub fn icon_tile(ui: &mut egui::Ui, kind: OsKind) {
    egui::Frame::new().fill(PAPER).stroke(Stroke::new(1.0, LINE)).corner_radius(RADIUS_BUTTON).inner_margin(Margin::same(9)).show(ui, |ui| {
        os_icon(ui, kind, 22.0);
    });
}

/// Which system this copy of otherhand runs on, for its own icon.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OsKind {
    Mac,
    Windows,
    Linux,
    Computer,
}

pub fn os_here() -> OsKind {
    if cfg!(target_os = "macos") {
        OsKind::Mac
    } else if cfg!(windows) {
        OsKind::Windows
    } else if cfg!(target_os = "linux") {
        OsKind::Linux
    } else {
        OsKind::Computer
    }
}

/// Simple line icons, drawn here: a laptop (Mac), four panes (Windows), a penguin (Linux), a
/// monitor for any other device.
pub fn os_icon(ui: &mut egui::Ui, kind: OsKind, size: f32) {
    let (r, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    let p = ui.painter();
    let st = Stroke::new(1.6, ACCENT);
    let s = size;
    let at = |x: f32, y: f32| r.min + Vec2::new(x * s, y * s);
    let rect = |x0: f32, y0: f32, x1: f32, y1: f32| egui::Rect::from_min_max(at(x0, y0), at(x1, y1));
    match kind {
        OsKind::Mac => {
            // Screen, then a short base.
            p.rect_stroke(rect(0.18, 0.14, 0.82, 0.68), CornerRadius::same(2), st, egui::StrokeKind::Inside);
            p.line_segment([at(0.06, 0.82), at(0.94, 0.82)], st);
            p.line_segment([at(0.06, 0.82), at(0.14, 0.72)], st);
            p.line_segment([at(0.94, 0.82), at(0.86, 0.72)], st);
        }
        OsKind::Windows => {
            // Four panes, one a little apart.
            for (x, y) in [(0.12, 0.12), (0.54, 0.12), (0.12, 0.54), (0.54, 0.54)] {
                p.rect_stroke(rect(x, y, x + 0.34, y + 0.34), CornerRadius::same(1), st, egui::StrokeKind::Inside);
            }
        }
        OsKind::Linux => {
            // A penguin: a head, a body and a beak.
            let head = at(0.5, 0.26);
            p.circle_stroke(head, 0.14 * s, st);
            let body = egui::Rect::from_center_size(at(0.5, 0.64), Vec2::new(0.5 * s, 0.56 * s));
            p.rect_stroke(body, CornerRadius::same(((0.25 * s) as u8).max(2)), st, egui::StrokeKind::Inside);
            p.add(Shape::convex_polygon(vec![at(0.42, 0.30), at(0.58, 0.30), at(0.5, 0.38)], SIGNAL, Stroke::NONE));
            p.line_segment([at(0.36, 0.92), at(0.44, 0.92)], st);
            p.line_segment([at(0.56, 0.92), at(0.64, 0.92)], st);
        }
        OsKind::Computer => {
            p.rect_stroke(rect(0.1, 0.14, 0.9, 0.7), CornerRadius::same(3), st, egui::StrokeKind::Inside);
            p.line_segment([at(0.5, 0.7), at(0.5, 0.84)], st);
            p.line_segment([at(0.3, 0.86), at(0.7, 0.86)], st);
        }
    }
}

/// The settings icon: three sliders.
pub fn sliders_icon(ui: &mut egui::Ui, size: f32) {
    let (r, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    let p = ui.painter();
    let st = Stroke::new(1.5, INK_SOFT);
    for (y, knob) in [(0.22, 0.30), (0.5, 0.70), (0.78, 0.45)] {
        let yy = r.min.y + y * size;
        p.line_segment([egui::pos2(r.min.x + 0.08 * size, yy), egui::pos2(r.max.x - 0.08 * size, yy)], st);
        p.circle_filled(egui::pos2(r.min.x + knob * size, yy), 0.1 * size, PAPER);
        p.circle_stroke(egui::pos2(r.min.x + knob * size, yy), 0.1 * size, st);
    }
}

/// Dots for "step 2 of 4": the finished steps and the current one in cobalt, the rest grey.
pub fn progress(ui: &mut egui::Ui, total: usize, current: usize) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 7.0;
        for i in 0..total {
            let (r, _) = ui.allocate_exact_size(Vec2::splat(9.0), egui::Sense::hover());
            let c = if i < current {
                COBALT_100
            } else if i == current {
                ACCENT
            } else {
                LINE
            };
            ui.painter().circle_filled(r.center(), 4.5, c);
        }
    });
}

/// A calm status line: a dot and words. Cobalt for "this is on", grey for "not right now",
/// red for "this has a problem".
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Online,
    Offline,
    Here,
    Problem,
}

pub fn status(ui: &mut egui::Ui, s: Status, text: &str) {
    let (c, filled, ink) = match s {
        Status::Online | Status::Here => (ACCENT, true, INK),
        Status::Offline => (INK_SOFT, false, INK_SOFT),
        Status::Problem => (ERROR, true, ERROR),
    };
    ui.horizontal(|ui| {
        dot(ui, c, filled);
        ui.label(RichText::new(text).size(T_SMALL).color(ink).family(semibold_family()));
    });
}

/// A block that needs a glance: a tinted panel with a rule on the left. Orange is only for "needs
/// you"; red only for a failure; cobalt-tinted for plain information.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Info,
    Todo,
    Error,
    Ok,
}

pub fn notice(ui: &mut egui::Ui, tone: Tone, add: impl FnOnce(&mut egui::Ui)) {
    let (bar, fill) = match tone {
        Tone::Info => (None, PANEL),
        Tone::Todo => (Some(SIGNAL), SIGNAL_50),
        Tone::Error => (Some(ERROR), ERROR_50),
        Tone::Ok => (Some(ACCENT), COBALT_50),
    };
    let frame = egui::Frame::new().fill(fill).corner_radius(RADIUS_NOTICE).inner_margin(Margin { left: 22, right: 18, top: 14, bottom: 14 });
    let resp = frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
    if let Some(bar) = bar {
        let r = resp.response.rect;
        let bar_rect = egui::Rect::from_min_max(r.min + Vec2::new(0.0, 10.0), egui::pos2(r.min.x + 4.0, r.max.y - 10.0));
        ui.painter().rect_filled(bar_rect, CornerRadius::same(2), bar);
    }
}

/// The one primary button on a screen: filled cobalt.
pub fn primary(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).family(semibold_family()).color(Color32::WHITE))
        .fill(ACCENT)
        .stroke(Stroke::new(1.0, ACCENT))
        .corner_radius(RADIUS_BUTTON)
        .min_size(Vec2::new(0.0, 46.0))
}

/// Every other button: outlined, black text.
pub fn secondary(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).family(semibold_family()).color(INK))
        .fill(PAPER)
        .stroke(Stroke::new(1.0, BUTTON_LINE))
        .corner_radius(RADIUS_BUTTON)
        .min_size(Vec2::new(0.0, 44.0))
}

/// A quiet action: cobalt words, no box ("Back", "Later", "Show me how").
pub fn plain(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).family(semibold_family()).color(ACCENT)).frame(false)
}

/// Removing something: outlined in red, never filled.
pub fn danger(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).family(semibold_family()).color(ERROR))
        .fill(PAPER)
        .stroke(Stroke::new(1.0, ERROR))
        .corner_radius(RADIUS_BUTTON)
        .min_size(Vec2::new(0.0, 44.0))
}

/// A small filled dot, or a ring when `filled` is false.
pub fn dot(ui: &mut egui::Ui, c: Color32, filled: bool) {
    let (r, _) = ui.allocate_exact_size(Vec2::splat(12.0), egui::Sense::hover());
    if filled {
        ui.painter().circle_filled(r.center(), 4.5, c);
    } else {
        ui.painter().circle_stroke(r.center(), 4.0, Stroke::new(1.5, c));
    }
}

// ---- the 3E mark ------------------------------------------------------------------------------

const MARKS: [(u32, u32, &[u8]); 4] = [
    (30, 23, include_bytes!("../assets/mark/mark-30.a8")),
    (60, 46, include_bytes!("../assets/mark/mark-60.a8")),
    (88, 68, include_bytes!("../assets/mark/mark-88.a8")),
    (176, 136, include_bytes!("../assets/mark/mark-176.a8")),
];

/// Draw the 3E logo `width` points wide in one colour. Returns the rectangle used.
pub fn mark(ui: &mut egui::Ui, width: f32, tint: Color32) -> egui::Rect {
    let ppp = ui.ctx().pixels_per_point();
    let want = width * ppp;
    // The smallest mask that is at least as wide as the screen pixels it fills.
    let (mw, mh, bytes) = *MARKS.iter().find(|m| m.0 as f32 >= want - 0.5).unwrap_or(&MARKS[3]);
    let id = egui::Id::new(("3e-mark", mw));
    let tex: egui::TextureHandle = match ui.ctx().data(|d| d.get_temp::<egui::TextureHandle>(id)) {
        Some(t) => t,
        None => {
            let px: Vec<Color32> = bytes.iter().map(|a| Color32::from_white_alpha(*a)).collect();
            let img = egui::ColorImage::new([mw as usize, mh as usize], px);
            let t = ui.ctx().load_texture("3e-mark", img, egui::TextureOptions::LINEAR);
            ui.ctx().data_mut(|d| d.insert_temp(id, t.clone()));
            t
        }
    };
    let height = width * mh as f32 / mw as f32;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::hover());
    ui.painter().image(tex.id(), rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), tint);
    rect
}

/// The top of every screen: the mark and the name.
pub fn header(ui: &mut egui::Ui, right: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        mark(ui, 26.0, ACCENT);
        ui.add_space(2.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.label(title("otherhand", 20.0));
            ui.label(small("by 3E Labs"));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), right);
    });
}

/// A small drawn check mark (the fonts have no reliable one).
pub fn tick(ui: &mut egui::Ui) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(16.0, 16.0), egui::Sense::hover());
    let c = r.center();
    let st = Stroke::new(2.0, ACCENT);
    ui.painter().line_segment([c + Vec2::new(-5.0, 0.5), c + Vec2::new(-1.5, 4.0)], st);
    ui.painter().line_segment([c + Vec2::new(-1.5, 4.0), c + Vec2::new(5.5, -4.0)], st);
}
