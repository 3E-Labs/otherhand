//! The 3E look: the same tokens as the 3E Labs site (SUBSTRATE): white paper, near-black ink,
//! cobalt for the one thing to press, signal orange for status only, hairlines instead of shadows.
//!
//! Type is the site's too, all free to embed (SIL Open Font License, texts in assets/fonts):
//! Space Grotesk Bold for headings, Geist for text, Geist Mono for codes and the check words.
//! The 3E mark is the site's own logo drawing, shipped as a small coverage mask and tinted here.

use egui::{Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, RichText, Stroke, TextStyle, Vec2};
use std::sync::Arc;

pub const PAPER: Color32 = Color32::from_rgb(0xFF, 0xFF, 0xFF);
pub const PAPER_2: Color32 = Color32::from_rgb(0xFA, 0xFA, 0xF8);
pub const PAPER_3: Color32 = Color32::from_rgb(0xF4, 0xF4, 0xF1);
pub const INK: Color32 = Color32::from_rgb(0x0B, 0x0B, 0x0C);
pub const INK_SOFT: Color32 = Color32::from_rgb(0x6B, 0x6B, 0x68);
/// `line` on the site is ink at 10%; on white that is this grey.
pub const LINE: Color32 = Color32::from_rgb(0xE7, 0xE7, 0xE7);
pub const TRACE: Color32 = Color32::from_rgb(0xE4, 0xE4, 0xDF);
/// Cobalt: the main button, links, the session banner.
pub const ACCENT: Color32 = Color32::from_rgb(0x1F, 0x3C, 0xFF);
pub const COBALT_50: Color32 = Color32::from_rgb(0xF1, 0xF3, 0xFF);
pub const COBALT_100: Color32 = Color32::from_rgb(0xE2, 0xE7, 0xFF);
/// Signal orange: status only (a device that is on, "new", a step still to do).
pub const SIGNAL: Color32 = Color32::from_rgb(0xF2, 0x5C, 0x12);
/// The darker orange for text on white (AA contrast).
pub const SIGNAL_INK: Color32 = Color32::from_rgb(0xC2, 0x41, 0x0C);
pub const SIGNAL_50: Color32 = Color32::from_rgb(0xFF, 0xF4, 0xEC);
/// Something went wrong. Kept apart from signal orange so a failure never reads as a status.
pub const ERROR: Color32 = Color32::from_rgb(0xB3, 0x26, 0x1E);
pub const ERROR_50: Color32 = Color32::from_rgb(0xFD, 0xF0, 0xEF);

// Older names the screens use.
pub const MUTED: Color32 = INK_SOFT;
pub const GOOD: Color32 = ACCENT;
pub const BAD: Color32 = ERROR;
pub const WARN: Color32 = SIGNAL_INK;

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
        s.text_styles.insert(TextStyle::Heading, FontId::new(27.0, display_family()));
        s.text_styles.insert(TextStyle::Body, FontId::new(15.0, FontFamily::Proportional));
        s.text_styles.insert(TextStyle::Button, FontId::new(15.0, semibold_family()));
        s.text_styles.insert(TextStyle::Small, FontId::new(12.5, FontFamily::Proportional));
        s.text_styles.insert(TextStyle::Monospace, FontId::new(15.0, FontFamily::Monospace));
        s.spacing.item_spacing = Vec2::new(10.0, 10.0);
        s.spacing.button_padding = Vec2::new(16.0, 8.0);
        s.spacing.interact_size.y = 34.0;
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
        let r = CornerRadius::same(6);
        let w = &mut v.widgets;
        w.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
        w.noninteractive.fg_stroke = Stroke::new(1.0, INK);
        w.noninteractive.corner_radius = r;
        w.inactive.corner_radius = r;
        w.inactive.weak_bg_fill = PAPER;
        w.inactive.bg_fill = PAPER;
        w.inactive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(0xD0, 0xD0, 0xCC));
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

pub fn heading(t: impl Into<String>) -> RichText {
    RichText::new(t.into()).heading().color(INK)
}

pub fn title(t: impl Into<String>, size: f32) -> RichText {
    RichText::new(t.into()).family(display_family()).size(size).color(INK)
}

pub fn strong(t: impl Into<String>) -> RichText {
    RichText::new(t.into()).family(semibold_family()).color(INK)
}

pub fn muted(t: impl Into<String>) -> RichText {
    RichText::new(t.into()).color(INK_SOFT)
}

pub fn small(t: impl Into<String>) -> RichText {
    RichText::new(t.into()).small().color(INK_SOFT)
}

/// The small uppercase mono label the site puts above a block.
pub fn eyebrow(t: impl AsRef<str>) -> RichText {
    RichText::new(t.as_ref().to_uppercase()).family(FontFamily::Monospace).size(11.5).color(INK_SOFT)
}

pub fn mono(t: impl Into<String>) -> RichText {
    RichText::new(t.into()).family(FontFamily::Monospace).color(INK)
}

// ---- parts ------------------------------------------------------------------------------------

/// A block with a hairline border on white.
pub fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new().fill(PAPER).stroke(Stroke::new(1.0, LINE)).corner_radius(10).inner_margin(Margin::same(16)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
}

/// A card with a coloured bar on its left: what is going on, in words, where it happened.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Info,
    Todo,
    Error,
    Ok,
}

pub fn notice(ui: &mut egui::Ui, tone: Tone, add: impl FnOnce(&mut egui::Ui)) {
    let (bar, fill) = match tone {
        Tone::Info => (ACCENT, COBALT_50),
        Tone::Todo => (SIGNAL, SIGNAL_50),
        Tone::Error => (ERROR, ERROR_50),
        Tone::Ok => (ACCENT, COBALT_50),
    };
    let frame = egui::Frame::new().fill(fill).corner_radius(8).inner_margin(Margin { left: 18, right: 14, top: 12, bottom: 12 });
    let resp = frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
    let r = resp.response.rect;
    let bar_rect = egui::Rect::from_min_max(r.min, egui::pos2(r.min.x + 4.0, r.max.y));
    ui.painter().rect_filled(bar_rect, CornerRadius { nw: 8, sw: 8, ne: 0, se: 0 }, bar);
}

pub fn primary(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).family(semibold_family()).color(Color32::WHITE))
        .fill(ACCENT)
        .stroke(Stroke::new(1.0, ACCENT))
        .corner_radius(6)
        .min_size(Vec2::new(0.0, 38.0))
}

pub fn secondary(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).family(semibold_family()).color(INK)).corner_radius(6).min_size(Vec2::new(0.0, 38.0))
}

pub fn danger(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).family(semibold_family()).color(Color32::WHITE))
        .fill(ERROR)
        .stroke(Stroke::new(1.0, ERROR))
        .corner_radius(6)
        .min_size(Vec2::new(0.0, 38.0))
}

/// A small filled dot. On the site orange dots mean "live"; a device that is on gets one.
pub fn dot(ui: &mut egui::Ui, c: Color32, filled: bool) {
    let (r, _) = ui.allocate_exact_size(Vec2::splat(12.0), egui::Sense::hover());
    if filled {
        ui.painter().circle_filled(r.center(), 4.5, c);
    } else {
        ui.painter().circle_stroke(r.center(), 4.0, Stroke::new(1.5, c));
    }
}

/// A short label in a rounded outline ("This device", "Key holder", "New").
pub fn chip(ui: &mut egui::Ui, text: &str, color: Color32) {
    egui::Frame::new()
        .stroke(Stroke::new(1.0, color))
        .corner_radius(4)
        .inner_margin(Margin::symmetric(6, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(text.to_uppercase()).family(FontFamily::Monospace).size(10.5).color(color));
        });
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

/// The top of every screen: the mark, the name, and what this screen is.
pub fn header(ui: &mut egui::Ui, right: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        mark(ui, 30.0, ACCENT);
        ui.add_space(2.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.label(title("otherhand", 21.0));
            ui.label(eyebrow("by 3E Labs"));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), right);
    });
}

/// A small drawn check mark (the fonts have no reliable one).
pub fn tick(ui: &mut egui::Ui) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(14.0, 14.0), egui::Sense::hover());
    let c = r.center();
    let st = Stroke::new(2.0, ACCENT);
    ui.painter().line_segment([c + Vec2::new(-5.0, 0.5), c + Vec2::new(-1.5, 4.0)], st);
    ui.painter().line_segment([c + Vec2::new(-1.5, 4.0), c + Vec2::new(5.5, -4.0)], st);
}
