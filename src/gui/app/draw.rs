//! Drawing the frame: the top bar, the status bar, the log panel and the toast, and the keyboard shortcuts.

use std::time::Instant;

use eframe::egui::{self, Align, Layout, RichText, TextStyle};

use crate::brewrunner::Tag;
use crate::gui::dialogs;
use crate::gui::theme;
use crate::help_text::VERSION;
use crate::{catalog, sys};

use super::{BrewcatApp, Tab};

/// What the right end of the top bar takes (status text, Help, ⋯), in points: the search box leaves this much free.
const TOP_BAR_RIGHT: f32 = 290.0;

impl BrewcatApp {
    pub fn draw(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        // A question on the screen takes the keyboard: the shortcuts would act on what the dialog covers.
        if self.dialogs.is_empty() {
            if ctx.input(|i| i.key_pressed(egui::Key::F1)) {
                self.show_help = true;
            }
            self.search_shortcuts(&ctx);
        }
        egui::Panel::top("topbar").show(ui, |ui| self.top_bar(ui));
        // The first bottom panel added sits lowest: the status bar is always there, the log opens above it.
        egui::Panel::bottom("statusbar").show(ui, |ui| self.status_bar(ui));
        if self.log_open {
            egui::Panel::bottom("logpanel").resizable(true).default_size(150.0).min_size(100.0).show(ui, |ui| self.log_panel(ui));
        }
        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.tab, Tab::Packages, "📦 Packages");
                ui.selectable_value(&mut self.tab, Tab::Skills, "🧠 Skills");
                ui.selectable_value(&mut self.tab, Tab::Mcp, "🔌 MCP");
            });
            ui.separator();
            match self.tab {
                Tab::Packages => self.packages_tab(ui),
                Tab::Skills => self.skills_tab(ui),
                Tab::Mcp => self.mcp_tab(ui),
            }
        });
        self.windows(&ctx);
        self.draw_toast(&ctx);
        if let Some(dialog) = self.dialogs.front_mut()
            && let Some(answer) = dialogs::show(&ctx, dialog)
        {
            self.answer_front(answer);
        }
        // A click or a key press changes what the panels drawn BEFORE the table or the buttons show (the details of the
        // selected row, the highlighted category, "Add to list"/"Remove from list"). Draw once more right away, or
        // the screen would keep showing the old state until the mouse moves again.
        if ctx.input(|i| {
            i.pointer.any_pressed()
                || i.pointer.any_released()
                || i.events
                    .iter()
                    .any(|e| matches!(e, egui::Event::Key { pressed: true, .. } | egui::Event::Text(_) | egui::Event::Paste(_)))
        }) {
            ctx.request_repaint();
        }
    }

    /// ⌘K (Ctrl+K elsewhere) or `/` jumps to the search box. `/` only when nothing else is being typed into.
    fn search_shortcuts(&mut self, ctx: &egui::Context) {
        let nothing_focused = ctx.memory(|m| m.focused().is_none());
        let (command_k, slash) = ctx.input_mut(|i| {
            let command_k = i.consume_key(egui::Modifiers::COMMAND, egui::Key::K);
            let slash = nothing_focused && self.tab == Tab::Packages && i.consume_key(egui::Modifiers::NONE, egui::Key::Slash);
            if slash {
                // The key also arrives as text: without this the "/" would be typed into the box it just focused.
                i.events.retain(|e| !matches!(e, egui::Event::Text(t) if t == "/"));
            }
            (command_k, slash)
        });
        let (tab1, tab2, tab3, refresh) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::COMMAND, egui::Key::Num1),
                i.consume_key(egui::Modifiers::COMMAND, egui::Key::Num2),
                i.consume_key(egui::Modifiers::COMMAND, egui::Key::Num3),
                i.consume_key(egui::Modifiers::COMMAND, egui::Key::R),
            )
        });
        if tab1 {
            self.tab = Tab::Packages;
        } else if tab2 {
            self.tab = Tab::Skills;
        } else if tab3 {
            self.tab = Tab::Mcp;
        }
        if refresh && !self.busy && !self.loading_installed {
            self.refresh_installed();
        }
        if command_k || slash {
            self.tab = Tab::Packages;
            ctx.memory_mut(|m| m.request_focus(search_id()));
        }
    }

    fn draw_toast(&mut self, ctx: &egui::Context) {
        let Some(toast) = self.toast.clone() else { return };
        let now = Instant::now();
        if now >= toast.until {
            self.toast = None;
            return;
        }
        let p = theme::palette_for(ctx.global_style().visuals.dark_mode);
        let edge = if toast.ok { p.ok } else { p.danger };
        egui::Area::new(egui::Id::unique("brewcat-toast"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::RIGHT_BOTTOM, [-16.0, -48.0])
            .show(ctx, |ui| {
                egui::Frame::new().fill(p.panel).stroke(egui::Stroke::new(1.0, edge)).corner_radius(8.0).inner_margin(10.0).show(
                    ui,
                    |ui| {
                        ui.set_max_width(420.0);
                        ui.add(egui::Label::new(RichText::new(&toast.text).color(p.text)).wrap());
                    },
                );
            });
        ctx.request_repaint_after(toast.until - now);
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui);
        ui.add_space(6.0);
        let total = ui.available_width();
        ui.horizontal(|ui| {
            if let Some(tex) = &self.logo_tex {
                ui.image((tex.id(), egui::Vec2::splat(30.0)));
            }
            ui.label(RichText::new("brewcat").size(20.0).strong());
            ui.label(RichText::new(format!("v{VERSION}")).color(p.weak));
            if self.tab == Tab::Packages {
                // Centred, but never into the status, Help and ⋯ on the right (the longest status is "brew NOT found · Linux").
                let room = total - ui.min_rect().width() - 12.0 - TOP_BAR_RIGHT;
                let width = 380.0_f32.min((total * 0.4).max(200.0)).min(room.max(120.0));
                let before = (total - width) / 2.0 - ui.min_rect().width();
                ui.add_space(before.max(12.0));
                let hint = format!("Search {} packages…   {}", catalog::catalog().items.len(), if sys::is_mac() { "⌘K" } else { "Ctrl+K" });
                let edit = egui::TextEdit::singleline(&mut self.model.search)
                    .id(search_id())
                    .hint_text(RichText::new(hint).color(p.weak))
                    .desired_width(width)
                    .margin(egui::vec2(8.0, 5.0));
                let response = ui.add(edit);
                if response.changed() {
                    self.on_search_changed();
                }
                // Esc empties the box (egui already took the focus away from it).
                if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) && !self.model.search.is_empty() {
                    self.model.search.clear();
                    self.on_search_changed();
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.menu_button("⋯", |ui| {
                    if ui.button("Refresh status").clicked() {
                        self.refresh_installed();
                        ui.close();
                    }
                    if ui.add_enabled(self.brew.is_some() && !self.busy, egui::Button::new("brew update")).clicked() {
                        self.run_brew(vec![vec!["update".to_string()]]);
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("About").clicked() {
                        self.open_about();
                        ui.close();
                    }
                });
                if ui.button("?  Help").on_hover_text("How to use brewcat (F1)").clicked() {
                    self.show_help = true;
                }
                let os = if sys::is_mac() { "macOS" } else { "Linux" };
                let (dot, text) =
                    if self.brew.is_some() { (p.ok, format!("brew ok · {os}")) } else { (p.danger, format!("brew NOT found · {os}")) };
                ui.label(RichText::new(text).color(p.weak));
                ui.label(RichText::new("●").color(dot));
            });
        });
        ui.add_space(6.0);
    }

    /// The strip that is always at the bottom: the log toggle, what is going on, and the log actions.
    fn status_bar(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui);
        ui.add_space(3.0);
        if self.busy || self.planning {
            ui.add(egui::ProgressBar::new(0.0).animate(true).desired_height(4.0));
        }
        ui.horizontal(|ui| {
            let chip = if self.log_open { "▾ Log" } else { "▸ Log" };
            if ui.selectable_label(self.log_open, chip).clicked() {
                self.log_open = !self.log_open;
            }
            let failed = self.status.starts_with('⚠') || !self.failed_cmds.is_empty();
            ui.label(RichText::new(&self.status).color(if failed { p.danger } else { p.weak }));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let can_retry = !self.failed_cmds.is_empty() && self.brew.is_some() && !self.busy && !self.planning;
                if ui.add_enabled(can_retry, egui::Button::new("Retry failed")).clicked() {
                    self.retry_failed();
                }
                if ui.add_enabled(!self.log_lines.is_empty(), egui::Button::new("Copy log")).clicked() {
                    self.copy_log();
                }
            });
        });
        ui.add_space(3.0);
    }

    fn log_panel(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui);
        egui::Frame::new().fill(p.log_bg).stroke(egui::Stroke::new(1.0, p.line)).corner_radius(6.0).inner_margin(6.0).show(ui, |ui| {
            let row_h = ui.text_style_height(&TextStyle::Monospace);
            egui::ScrollArea::both().id_salt("log").stick_to_bottom(true).auto_shrink([false, false]).show_rows(
                ui,
                row_h,
                self.log_lines.len(),
                |ui, range| {
                    for (tag, line) in &self.log_lines[range] {
                        let color = match tag {
                            Tag::Out => p.log_out,
                            Tag::Cmd => p.log_cmd,
                            Tag::Info => p.log_info,
                            Tag::Err => p.log_err,
                        };
                        ui.add(egui::Label::new(RichText::new(line).monospace().color(color)).extend());
                    }
                },
            );
        });
    }
}

/// The id of the search box (the shortcuts focus it from outside the top bar).
pub fn search_id() -> egui::Id {
    egui::Id::unique("brewcat-search")
}
