//! The Help window (the usage guide) and the About window.

use eframe::egui::{self, RichText, TextStyle};

use crate::gui::theme;
use crate::guide;
use crate::help_text::VERSION;

use super::BrewcatApp;
use super::packages::category_row;

impl BrewcatApp {
    pub(super) fn windows(&mut self, ctx: &egui::Context) {
        let mut help_open = self.show_help;
        if help_open {
            let mut copy = false;
            let section = &mut self.help_section;
            egui::Window::new("brewcat Help").open(&mut help_open).default_size([900.0, 620.0]).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("Copy diagnostics").clicked() {
                        copy = true;
                    }
                    ui.label(RichText::new("Copies a redacted report to paste into a GitHub issue.").weak());
                });
                ui.separator();
                guide_view(ui, section);
            });
            if copy {
                self.copy_diagnostics();
            }
        }
        self.show_help = help_open;

        let mut about_open = self.show_about;
        if about_open {
            egui::Window::new("About brewcat").open(&mut about_open).collapsible(false).resizable(false).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if let Some(tex) = &self.logo_tex {
                        ui.image((tex.id(), egui::Vec2::splat(96.0)));
                    }
                    ui.vertical(|ui| {
                        ui.label(RichText::new("brewcat").size(22.0).strong());
                        ui.label(format!("Version {VERSION}"));
                    });
                });
                ui.add_space(8.0);
                egui::Grid::new("about-grid").num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
                    for (k, v) in [
                        ("OS", self.about_os.as_str()),
                        ("Homebrew", self.about_brew.as_str()),
                        ("License", "MIT"),
                        ("Source", "github.com/1985epma/homebrew-brewcat"),
                    ] {
                        ui.label(RichText::new(format!("{k}:")).weak());
                        ui.label(v);
                        ui.end_row();
                    }
                });
            });
        }
        self.show_about = about_open;
    }
}

/// The usage guide: a menu of sections on the left and the chosen one on the right.
fn guide_view(ui: &mut egui::Ui, selected: &mut usize) {
    let p = theme::palette(ui);
    let sections = guide::sections();
    *selected = (*selected).min(sections.len().saturating_sub(1));
    let height = ui.available_height().max(320.0);
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(150.0);
            ui.set_min_height(height);
            ui.label(RichText::new(format!("brewcat {VERSION}")).weak());
            ui.add_space(4.0);
            for (i, section) in sections.iter().enumerate() {
                if category_row(ui, &section.title, None, *selected == i, p).clicked() {
                    *selected = i;
                }
            }
        });
        ui.separator();
        ui.vertical(|ui| {
            egui::ScrollArea::vertical().id_salt(("guide", *selected)).max_height(height).auto_shrink([false, false]).show(ui, |ui| {
                ui.set_max_width(ui.available_width().min(680.0));
                if let Some(section) = sections.get(*selected) {
                    ui.label(RichText::new(&section.title).size(22.0).strong());
                    ui.add_space(6.0);
                    for block in &section.blocks {
                        guide_block(ui, block, p);
                    }
                }
                ui.add_space(12.0);
            });
        });
    });
}

/// Draw one piece of the guide.
fn guide_block(ui: &mut egui::Ui, block: &guide::Block, p: theme::Palette) {
    use guide::Block;
    match block {
        Block::Heading(text) => {
            ui.add_space(12.0);
            ui.label(RichText::new(text).size(16.0).strong());
            ui.add_space(2.0);
        }
        Block::Para(text) => {
            ui.add(egui::Label::new(guide_text(ui, text, p)).wrap());
            ui.add_space(4.0);
        }
        Block::Step(n, text) => {
            ui.horizontal_top(|ui| {
                ui.add_sized([22.0, 18.0], egui::Label::new(RichText::new(format!("{n}.")).strong().color(p.accent)));
                ui.add(egui::Label::new(guide_text(ui, text, p)).wrap());
            });
            ui.add_space(2.0);
        }
        Block::Bullet(text) => {
            ui.horizontal_top(|ui| {
                ui.add_sized([22.0, 18.0], egui::Label::new(RichText::new("•").color(p.weak)));
                ui.add(egui::Label::new(guide_text(ui, text, p)).wrap());
            });
        }
        Block::Tip(text) => {
            ui.add_space(4.0);
            egui::Frame::new().fill(p.accent_soft).corner_radius(6.0).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(guide_text(ui, text, p)).wrap());
            });
            ui.add_space(4.0);
        }
        Block::Key(keys, what) => {
            ui.horizontal_top(|ui| {
                ui.allocate_ui(egui::vec2(190.0, 0.0), |ui| {
                    ui.set_min_width(190.0);
                    ui.label(RichText::new(keys).monospace().strong());
                });
                ui.add(egui::Label::new(what.as_str()).wrap());
            });
        }
        Block::Code(text) => {
            egui::Frame::new()
                .fill(p.log_bg)
                .stroke(egui::Stroke::new(1.0, p.line))
                .corner_radius(5.0)
                .inner_margin(egui::Margin::symmetric(10, 5))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(egui::Label::new(RichText::new(text).monospace().color(p.log_cmd)).selectable(true));
                });
        }
    }
}

/// Text of the guide with `code` spans drawn in monospace.
fn guide_text(ui: &egui::Ui, text: &str, p: theme::Palette) -> egui::text::LayoutJob {
    let body = TextStyle::Body.resolve(ui.style());
    let mono = TextStyle::Monospace.resolve(ui.style());
    let mut job = egui::text::LayoutJob::default();
    for (i, part) in text.split('`').enumerate().filter(|(_, part)| !part.is_empty()) {
        let code = i % 2 == 1;
        job.append(
            part,
            0.0,
            egui::text::TextFormat {
                font_id: if code { mono.clone() } else { body.clone() },
                color: if code { p.log_cmd } else { p.text },
                background: if code { p.hover } else { egui::Color32::TRANSPARENT },
                ..Default::default()
            },
        );
    }
    job
}
