//! The look of the window: a true-black dark theme and a light one, both with a single accent colour, and the Inter
//! typeface.
//!
//! `apply` installs both as the egui visuals and Inter as the text font; `palette(ui)` gives the colours the drawing
//! code needs for things egui has no slot for (the installed dot, the log colours, the primary and the danger button).

use std::sync::Arc;

use eframe::egui::{self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Stroke, Visuals};

/// Inter Regular 4.1, by The Inter Project Authors, under the SIL Open Font License 1.1 (assets/fonts/Inter-LICENSE.txt).
/// It is used unchanged.
const INTER_REGULAR: &[u8] = include_bytes!("../../assets/fonts/Inter-Regular.ttf");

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

/// egui's own fonts with Inter in front of the proportional ones. What Inter does not have (▸ ▾ ⋯, emoji) falls back
/// to the fonts egui ships; the monospace font stays as it is.
fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert("Inter".to_owned(), Arc::new(FontData::from_static(INTER_REGULAR)));
    fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "Inter".to_owned());
    fonts
}

/// Inter is about 5% wider than the font egui starts with (and has a taller x-height, so it reads larger): at 12.5
/// instead of egui's 13 the names, counts and table columns take the room they did before.
const TEXT_SIZE: f32 = 12.5;

/// Install both themes and the font. egui picks the theme the system uses (and follows it when it changes).
pub fn apply(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    ctx.all_styles_mut(|style| {
        for text_style in [egui::TextStyle::Body, egui::TextStyle::Button] {
            if let Some(font) = style.text_styles.get_mut(&text_style) {
                font.size = TEXT_SIZE;
            }
        }
    });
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

    #[test]
    fn inter_comes_first_for_text_and_the_monospace_font_is_left_alone() {
        let defaults = FontDefinitions::default();
        let ours = fonts();
        let proportional = &ours.families[&FontFamily::Proportional];
        assert_eq!(proportional.first().map(String::as_str), Some("Inter"));
        assert_eq!(proportional[1..], defaults.families[&FontFamily::Proportional][..], "egui's fonts stay as the fallback");
        assert_eq!(ours.families[&FontFamily::Monospace], defaults.families[&FontFamily::Monospace]);
    }

    #[test]
    fn the_embedded_font_is_the_real_file_and_its_licence_travels_with_it() {
        assert_eq!(&INTER_REGULAR[..4], &[0, 1, 0, 0], "a TrueType file");
        assert!(INTER_REGULAR.len() > 300_000, "not a stub");
        let licence = include_str!("../../assets/fonts/Inter-LICENSE.txt");
        assert!(licence.contains("SIL OPEN FONT LICENSE Version 1.1") && licence.contains("The Inter Project Authors"));
    }

    #[test]
    fn text_with_symbols_inter_lacks_still_lays_out() {
        let ctx = egui::Context::default();
        apply(&ctx);
        let mut width = 0.0;
        ctx.run_ui(Default::default(), |ui| {
            let galley = ui.painter().layout_no_wrap("⌘K ▸ ▾ ⋯ → ● café".to_owned(), egui::FontId::proportional(14.0), Color32::WHITE);
            width = galley.size().x;
        })
        .drop_without_applying_deltas();
        assert!(width > 40.0, "got {width}");
    }
}
