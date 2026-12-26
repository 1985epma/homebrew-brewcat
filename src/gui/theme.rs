//! The look of the window: a true-black dark theme and a light one, both with a single accent colour.
//!
//! `apply` installs both as the egui visuals; `palette(ui)` gives the colours the drawing code needs for things
//! egui has no slot for (the installed dot, the log colours, the primary and the danger button).

use eframe::egui::{self, Color32, CornerRadius, Stroke, Visuals};

/// The colours of one theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub bg: Color32,
    pub panel: Color32,
    pub line: Color32,
    pub text: Color32,
    pub weak: Color32,
    pub accent: Color32,
    pub accent_soft: Color32,
    pub ok: Color32,
    pub danger: Color32,
    pub danger_soft: Color32,
    pub hover: Color32,
    /// The "cask" and "formula" badges.
    pub cask: Color32,
    pub cask_bg: Color32,
    pub formula: Color32,
    pub formula_bg: Color32,
    /// Text on a button filled with the accent.
    pub on_accent: Color32,
    pub log_bg: Color32,
    pub log_out: Color32,
    pub log_cmd: Color32,
    pub log_info: Color32,
    pub log_err: Color32,
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

pub const DARK: Palette = Palette {
    bg: rgb(0x000000),
    panel: rgb(0x0B0B0B),
    line: rgb(0x262626),
    text: rgb(0xEDEDED),
    weak: rgb(0x8A8A8A),
    accent: rgb(0x3B82F6),
    accent_soft: rgb(0x0F2547),
    ok: rgb(0x4ADE80),
    danger: rgb(0xF87171),
    danger_soft: rgb(0x3A0D0D),
    hover: rgb(0x161616),
    cask: rgb(0xC4B5FD),
    cask_bg: rgb(0x25134A),
    formula: rgb(0x7DD3FC),
    formula_bg: rgb(0x0A2A3F),
    on_accent: rgb(0xFFFFFF),
    log_bg: rgb(0x000000),
    log_out: rgb(0xD4D4D4),
    log_cmd: rgb(0x7DD3FC),
    log_info: rgb(0x4ADE80),
    log_err: rgb(0xF87171),
};

pub const LIGHT: Palette = Palette {
    bg: rgb(0xF8FAFC),
    panel: rgb(0xFFFFFF),
    line: rgb(0xE2E8F0),
    text: rgb(0x1E293B),
    weak: rgb(0x64748B),
    accent: rgb(0x2563EB),
    accent_soft: rgb(0xDBEAFE),
    ok: rgb(0x15803D),
    danger: rgb(0xB91C1C),
    danger_soft: rgb(0xFEE2E2),
    hover: rgb(0xF1F5F9),
    cask: rgb(0x6D28D9),
    cask_bg: rgb(0xEDE9FE),
    formula: rgb(0x0369A1),
    formula_bg: rgb(0xE0F2FE),
    on_accent: rgb(0xFFFFFF),
    log_bg: rgb(0x0F172A),
    log_out: rgb(0xE2E8F0),
    log_cmd: rgb(0x7DD3FC),
    log_info: rgb(0x4ADE80),
    log_err: rgb(0xF87171),
};

/// The palette of the theme `ui` is drawn in.
pub fn palette(ui: &egui::Ui) -> Palette {
    palette_for(ui.visuals().dark_mode)
}

pub fn palette_for(dark: bool) -> Palette {
    if dark { DARK } else { LIGHT }
}

fn visuals(p: Palette, base: Visuals) -> Visuals {
    let mut v = base;
    let radius = CornerRadius::same(6);
    v.override_text_color = Some(p.text);
    v.weak_text_color = Some(p.weak);
    v.panel_fill = p.bg;
    v.window_fill = p.panel;
    v.window_stroke = Stroke::new(1.0, p.line);
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = radius;
    v.extreme_bg_color = p.panel;
    v.text_edit_bg_color = Some(p.panel);
    v.faint_bg_color = p.hover;
    v.code_bg_color = p.hover;
    v.hyperlink_color = p.accent;
    v.error_fg_color = p.danger;
    v.selection.bg_fill = p.accent_soft;
    v.selection.stroke = Stroke::new(1.0, p.accent);

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.panel;
    w.noninteractive.weak_bg_fill = p.panel;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.line);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    w.noninteractive.corner_radius = radius;

    w.inactive.bg_fill = p.panel;
    w.inactive.weak_bg_fill = p.panel;
    w.inactive.bg_stroke = Stroke::new(1.0, p.line);
    w.inactive.fg_stroke = Stroke::new(1.0, p.text);
    w.inactive.corner_radius = radius;

    w.hovered.bg_fill = p.hover;
    w.hovered.weak_bg_fill = p.hover;
    w.hovered.bg_stroke = Stroke::new(1.0, p.weak);
    w.hovered.fg_stroke = Stroke::new(1.5, p.text);
    w.hovered.corner_radius = radius;
    w.hovered.expansion = 0.0;

    w.active.bg_fill = p.accent_soft;
    w.active.weak_bg_fill = p.accent_soft;
    w.active.bg_stroke = Stroke::new(1.0, p.accent);
    w.active.fg_stroke = Stroke::new(1.5, p.text);
    w.active.corner_radius = radius;
    w.active.expansion = 0.0;

    w.open.bg_fill = p.hover;
    w.open.weak_bg_fill = p.hover;
    w.open.bg_stroke = Stroke::new(1.0, p.line);
    w.open.fg_stroke = Stroke::new(1.0, p.text);
    w.open.corner_radius = radius;
    v
}

/// Install both themes. egui picks the one the system uses (and follows it when it changes).
pub fn apply(ctx: &egui::Context) {
    ctx.set_visuals_of(egui::Theme::Dark, visuals(DARK, Visuals::dark()));
    ctx.set_visuals_of(egui::Theme::Light, visuals(LIGHT, Visuals::light()));
}

/// A button filled with the accent colour: the one action the panel is about.
pub fn primary_button(ui: &egui::Ui, label: &str, width: f32) -> egui::Button<'static> {
    let p = palette(ui);
    egui::Button::new(egui::RichText::new(label.to_string()).color(p.on_accent).strong())
        .fill(p.accent)
        .stroke(Stroke::NONE)
        .min_size(egui::vec2(width, 0.0))
}

/// A button for a destructive action: red text, nothing filled until it is hovered.
pub fn danger_button(ui: &egui::Ui, label: &str, width: f32) -> egui::Button<'static> {
    let p = palette(ui);
    egui::Button::new(egui::RichText::new(label.to_string()).color(p.danger)).min_size(egui::vec2(width, 0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_theme_is_true_black() {
        assert_eq!(DARK.bg, Color32::BLACK);
        assert_eq!(visuals(DARK, Visuals::dark()).panel_fill, Color32::BLACK);
    }

    #[test]
    fn palette_follows_the_mode() {
        assert_eq!(palette_for(true), DARK);
        assert_eq!(palette_for(false), LIGHT);
        assert_ne!(DARK.text, DARK.bg);
        assert_ne!(LIGHT.text, LIGHT.bg);
    }
}
