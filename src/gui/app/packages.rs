//! Drawing the Packages tab: the filters, the category list, the table, the details panel and the cart.

use std::time::Duration;

use eframe::egui::{self, Align, Color32, Layout, RichText, Sense, TextStyle};
use egui_extras::{Column, TableBuilder};

use crate::brewrunner::Tag;
use crate::catalog::{self, Item};
use crate::gui::state::{ALL, Empty, KITS, Obj, PROFILES, PackagesLayout, Row, SEARCH, SortKey, StatusFilter, page_url};
use crate::gui::theme;

use super::{BrewcatApp, RowAction, search_id};

impl BrewcatApp {
    pub(super) fn packages_tab(&mut self, ui: &mut egui::Ui) {
        let layout = PackagesLayout::for_width(ui.available_width());
        let mut profile_changed = false;
        let mut new_filter: Option<StatusFilter> = None;
        let mut picked_category: Option<String> = None;
        let p = theme::palette(ui);
        let profile_width = if layout.side_categories { 230.0 } else { 150.0 };
        let mut filters = |ui: &mut egui::Ui| {
            ui.label("Profile:");
            egui::ComboBox::from_id_salt("profile").width(profile_width).selected_text(self.model.profile_label.clone()).show_ui(
                ui,
                |ui| {
                    for (label, _) in PROFILES {
                        profile_changed |= ui.selectable_value(&mut self.model.profile_label, label.to_string(), label).changed();
                    }
                },
            );
            ui.label("  Platform:");
            egui::ComboBox::from_id_salt("platform").width(70.0).selected_text(self.model.platform.clone()).show_ui(ui, |ui| {
                for p in [catalog::MAC, catalog::LINUX] {
                    profile_changed |= ui.selectable_value(&mut self.model.platform, p.to_string(), p).changed();
                }
            });
            if !layout.side_categories {
                // No room for the list on the side: it becomes a drop-down.
                ui.label("  Category:");
                let shown = match self.model.count(&self.model.category) {
                    Some(n) => format!("{}  ({n})", self.model.category),
                    None => self.model.category.clone(),
                };
                egui::ComboBox::from_id_salt("category").width(190.0).selected_text(shown).show_ui(ui, |ui| {
                    for c in self.model.category_entries() {
                        let label = match self.model.count(&c) {
                            Some(n) => format!("{c}  ({n})"),
                            None => c.clone(),
                        };
                        if ui.selectable_label(self.model.category == c, label).clicked() {
                            picked_category = Some(c);
                        }
                    }
                });
            }
            ui.add_space(14.0);
            for chip in StatusFilter::CHIPS {
                if ui.selectable_label(self.model.filter == chip, chip.label()).clicked() {
                    new_filter = Some(chip);
                }
            }
            if layout.side_categories {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let n = self.model.rows.len();
                    ui.label(RichText::new(format!("{n} {}", if n == 1 { "result" } else { "results" })).weak());
                });
            }
        };
        if layout.side_categories {
            ui.horizontal(&mut filters);
        } else {
            ui.horizontal_wrapped(&mut filters);
        }
        ui.add_space(4.0);
        if profile_changed {
            self.on_profile();
        }
        if let Some(f) = new_filter {
            self.model.set_filter(f);
        }
        self.installed_banner(ui, p);

        if layout.side_categories {
            egui::Panel::left("categories").resizable(true).default_size(190.0).min_size(120.0).show(ui, |ui| {
                egui::ScrollArea::vertical().id_salt("categories").auto_shrink([false, false]).show(ui, |ui| {
                    for c in self.model.category_entries() {
                        if category_row(ui, &c, self.model.count(&c), self.model.category == c, p).clicked() {
                            picked_category = Some(c);
                        }
                    }
                });
            });
        }
        if let Some(c) = picked_category {
            self.on_category(c);
        }
        if layout.details {
            egui::Panel::right("details").resizable(true).default_size(300.0).min_size(240.0).show(ui, |ui| {
                egui::ScrollArea::vertical().id_salt("details").auto_shrink([false, false]).show(ui, |ui| self.details(ui));
            });
        }
        if self.model.rows.is_empty() {
            self.empty_state(ui, p);
        } else {
            self.table(ui);
        }
        self.ensure_desc();
    }

    /// What the table says when it has nothing to list: one friendly line and the button that gets you out.
    fn empty_state(&mut self, ui: &mut egui::Ui, p: theme::Palette) {
        #[derive(Clone, Copy)]
        enum Way {
            ClearSearch,
            ShowAll,
            BrowseAll,
            FocusSearch,
            SearchHomebrew,
        }
        let q = self.model.search.trim().to_string();
        let (icon, title, hint, ways): (&str, String, &str, Vec<(&str, Way)>) = match self.model.empty_reason() {
            Empty::MyList => (
                "🛒",
                "Your list is empty".into(),
                "Add packages with the ⋯ menu of a row (or double-click it), then install them all at once or export a Brewfile.",
                vec![("Browse all packages", Way::BrowseAll)],
            ),
            Empty::HomebrewSearch => (
                "🔎",
                "Search all of Homebrew".into(),
                "Type in the search box: anything `brew search` finds shows up here, not only the curated catalog.",
                vec![("Go to the search box", Way::FocusSearch)],
            ),
            Empty::NoMatch => {
                let mut ways = vec![("Clear search", Way::ClearSearch)];
                if self.brew.is_some() && self.model.category != SEARCH {
                    ways.push(("Look in all of Homebrew", Way::SearchHomebrew));
                }
                if self.model.filter != StatusFilter::All {
                    ways.push(("Show all statuses", Way::ShowAll));
                }
                ("🔍", format!("No packages match “{q}”"), "Try fewer or different words, or look beyond the curated catalog.", ways)
            }
            Empty::Filtered => (
                "✓",
                format!("Nothing is “{}” here", self.model.filter.label().to_lowercase()),
                "The status filter hides everything in this view.",
                vec![("Show all statuses", Way::ShowAll)],
            ),
            Empty::Category => (
                "📦",
                "Nothing in this category".into(),
                "There are no packages for this profile and platform.",
                vec![("Show all packages", Way::BrowseAll)],
            ),
        };
        let mut chosen = None;
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.22).clamp(20.0, 120.0));
            ui.label(RichText::new(icon).size(34.0).color(p.weak));
            ui.add_space(6.0);
            ui.label(RichText::new(title).size(18.0).strong());
            ui.add(egui::Label::new(RichText::new(hint).color(p.weak)).wrap());
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                // centre the buttons: the row is as wide as its content
                let width: f32 = ways.iter().map(|(l, _)| l.chars().count() as f32 * 7.5 + 24.0).sum();
                ui.add_space(((ui.available_width() - width) / 2.0).max(0.0));
                for (i, (label, way)) in ways.iter().enumerate() {
                    let button = if i == 0 { theme::primary_button(ui, label, 0.0) } else { egui::Button::new(*label) };
                    if ui.add(button).clicked() {
                        chosen = Some(*way);
                    }
                }
            });
        });
        match chosen {
            Some(Way::ClearSearch) => {
                self.model.search.clear();
                self.on_search_changed();
            }
            Some(Way::ShowAll) => self.model.set_filter(StatusFilter::All),
            Some(Way::BrowseAll) => self.on_category(ALL.to_string()),
            Some(Way::FocusSearch) => ui.ctx().memory_mut(|m| m.request_focus(search_id())),
            Some(Way::SearchHomebrew) => self.on_category(SEARCH.to_string()),
            None => {}
        }
    }

    /// A red strip above the table when what is installed could not be read, with a way to try again.
    fn installed_banner(&mut self, ui: &mut egui::Ui, p: theme::Palette) {
        let Some(why) = self.installed_error.clone() else { return };
        let (mut retry, mut dismiss) = (false, false);
        egui::Frame::new().fill(p.danger_soft).stroke(egui::Stroke::new(1.0, p.danger)).corner_radius(6.0).inner_margin(8.0).show(
            ui,
            |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("⚠").color(p.danger));
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("Could not read what is installed ({why}). The marks below may be out of date."))
                                .color(p.text),
                        )
                        .truncate(),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        dismiss = ui.button("Dismiss").clicked();
                        retry = ui.button("Retry").clicked();
                    });
                });
            },
        );
        ui.add_space(4.0);
        if retry {
            self.refresh_installed();
        }
        if dismiss {
            self.installed_error = None;
        }
    }

    fn table(&mut self, ui: &mut egui::Ui) {
        let selected = self.model.selected.clone();
        let kind_header = if self.model.category == KITS { "Items" } else { "Type" };
        let p = theme::palette(ui);
        let (mut clicked, mut double): (Option<String>, bool) = (None, false);
        let mut sort_click: Option<SortKey> = None;
        let mut row_action: Option<(String, RowAction)> = None;
        let sort = self.model.sort;
        let can = self.brew.is_some() && !self.busy && !self.planning;
        let skeleton = self.loading_installed && !self.installed_known;
        if skeleton {
            ui.ctx().request_repaint_after(Duration::from_millis(60));
        }
        let cart = &self.model.cart;
        let rows: &[Row] = &self.model.rows;
        let ctx = ui.ctx().clone();
        ui.scope(|ui| {
            // The whole row is the click target: selectable text would take the click (and start a text selection on
            // drag) whenever the pointer is over a name or a description.
            ui.style_mut().interaction.selectable_labels = false;
            TableBuilder::new(ui)
                .id_salt("packages")
                .striped(true)
                .resizable(true)
                .sense(Sense::click())
                .column(Column::exact(34.0))
                .column(Column::initial(160.0).at_least(80.0).clip(true))
                .column(Column::initial(72.0).at_least(56.0).clip(true))
                .column(Column::initial(140.0).at_least(60.0).clip(true))
                .column(Column::remainder().at_least(120.0).clip(true))
                .column(Column::exact(30.0))
                .header(24.0, |mut header| {
                    for (title, key) in [
                        ("●", Some(SortKey::Status)),
                        ("Package", Some(SortKey::Name)),
                        (kind_header, Some(SortKey::Type)),
                        ("Category", Some(SortKey::Category)),
                        ("Description", None),
                        ("", None),
                    ] {
                        header.col(|ui| {
                            let Some(key) = key else {
                                ui.strong(title);
                                return;
                            };
                            let arrow = match sort {
                                Some((k, true)) if k == key => " ▲",
                                Some((k, false)) if k == key => " ▼",
                                _ => "",
                            };
                            let label = if key == SortKey::Status {
                                RichText::new(format!("●{arrow}")).size(9.0).color(p.weak)
                            } else {
                                RichText::new(format!("{title}{arrow}")).strong()
                            };
                            let head = ui.add(egui::Label::new(label).sense(Sense::click()));
                            if head.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Click to sort").clicked() {
                                sort_click = Some(key);
                            }
                        });
                    }
                })
                .body(|body| {
                    body.rows(24.0, rows.len(), |mut row| {
                        let r = &rows[row.index()];
                        row.set_selected(selected.as_deref() == Some(r.obj.id().as_str()));
                        let text = |s: &str| RichText::new(s);
                        row.col(|ui| status_dot(ui, r, p, skeleton));
                        row.col(|ui| {
                            ui.add(egui::Label::new(text(&r.name)).truncate());
                        });
                        row.col(|ui| kind_cell(ui, r, p));
                        row.col(|ui| {
                            ui.add(egui::Label::new(text(&r.category)).truncate());
                        });
                        row.col(|ui| {
                            ui.add(egui::Label::new(text(&r.desc)).truncate());
                        });
                        row.col(|ui| {
                            if let Some(action) = row_menu(ui, r, can, cart, p) {
                                row_action = Some((r.obj.id(), action));
                            }
                        });
                        let response = row.response();
                        if response.hovered() {
                            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if response.clicked() {
                            clicked = Some(r.obj.id());
                        }
                        if response.double_clicked() {
                            double = true;
                        }
                    });
                });
        });
        if let Some(key) = sort_click {
            self.model.toggle_sort(key);
        }
        if let Some(id) = clicked {
            self.model.selected = Some(id);
        }
        if let Some((id, action)) = row_action {
            self.model.selected = Some(id);
            self.run_row_action(action);
        }
        if double && let Some(obj) = self.model.selected_obj().cloned() {
            self.model.toggle_cart(&obj);
        }
    }

    fn details(&mut self, ui: &mut egui::Ui) {
        let row = self.model.selected_row().cloned();
        let Some(row) = row else {
            ui.label(RichText::new("No package selected").size(18.0).strong());
            ui.add(
                egui::Label::new(
                    RichText::new("Pick a package to see its details and the command, and to install it. Press F1 for the guide.").weak(),
                )
                .wrap(),
            );
            self.cart_box(ui);
            return;
        };
        let can = self.brew.is_some() && !self.busy && !self.planning;
        let width = ui.available_width();
        let full = |label: &str| egui::Button::new(label.to_string()).min_size(egui::vec2(width, 0.0));
        ui.add(egui::Label::new(RichText::new(&row.name).size(18.0).strong()).wrap());
        match &row.obj {
            Obj::Kit(kit) => {
                let items: Vec<Item> = kit.keys.iter().filter_map(|k| self.model.lookup(k)).collect();
                ui.label(RichText::new(format!("Kit • {} • {} packages", kit.profile, items.len())).weak());
                ui.add_space(6.0);
                let mut text = format!("{}\n", kit.desc);
                for i in &items {
                    text.push_str(&format!("\n{} {} ({})", if self.model.is_installed(i) { "✓" } else { "•" }, i.name, i.kind.as_str()));
                }
                ui.add(egui::Label::new(text).wrap());
            }
            Obj::Item(item) => {
                let installed = if self.model.is_installed(item) { " • installed" } else { "" };
                ui.label(
                    RichText::new(format!("{} • {} • {}{installed}", item.kind.as_str(), item.category, item.platforms.join("/"))).weak(),
                );
                ui.add_space(6.0);
                ui.add(egui::Label::new(self.model.description(item)).wrap());
                ui.add_space(6.0);
                let url = page_url(item);
                ui.add(egui::Hyperlink::from_label_and_url(format!("🔗 {url}"), url));
            }
        }
        if !row.reason.is_empty() {
            ui.add_space(6.0);
            ui.add(egui::Label::new(RichText::new(&row.reason).color(theme::palette(ui).accent)).wrap());
        }
        ui.add_space(6.0);
        let mut command = self.model.command_text(&row.obj);
        let mut command_view: &str = &command;
        ui.add(egui::TextEdit::multiline(&mut command_view).desired_rows(3).desired_width(f32::INFINITY).font(TextStyle::Monospace));
        command.clear();
        ui.add_space(6.0);
        let is_kit = matches!(row.obj, Obj::Kit(_));
        if ui.add_enabled(can, theme::primary_button(ui, if is_kit { "Install kit" } else { "Install" }, width)).clicked() {
            self.install_selected();
        }
        let installed_item = matches!(&row.obj, Obj::Item(i) if self.model.is_installed(i));
        if ui.add_enabled(can && installed_item, theme::danger_button(ui, "Uninstall", width)).clicked() {
            self.uninstall_selected();
        }
        let cart_label = match &row.obj {
            Obj::Kit(_) => "Add kit to list",
            Obj::Item(i) if self.model.cart.contains(&i.key()) => "Remove from list",
            Obj::Item(_) => "Add to list",
        };
        if ui.add(full(cart_label)).clicked() {
            self.run_row_action(RowAction::ToggleList);
        }
        if ui.add(full("Copy command")).clicked() {
            self.run_row_action(RowAction::CopyCommand);
        }
        if ui.add_enabled(can && !is_kit, full("Open page")).clicked() {
            self.run_row_action(RowAction::OpenPage);
        }
        self.cart_box(ui);
    }

    /// Do something to the selected row: the buttons of the details panel and the "⋯" menu of a row share this.
    pub fn run_row_action(&mut self, action: RowAction) {
        let Some(obj) = self.model.selected_obj().cloned() else { return };
        match action {
            RowAction::Install => self.install_selected(),
            RowAction::Uninstall => self.uninstall_selected(),
            RowAction::ToggleList => self.model.toggle_cart(&obj),
            RowAction::CopyCommand => {
                let text = self.model.command_text(&obj);
                self.copy(text);
                self.log(Tag::Info, "Command copied to clipboard.\n");
            }
            RowAction::OpenPage => {
                if let Obj::Item(item) = &obj {
                    self.open_url(page_url(item));
                }
            }
        }
    }

    fn cart_box(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        ui.separator();
        ui.label(format!("List: {} items", self.model.cart.len()));
        let width = ui.available_width();
        let full = |label: &str| egui::Button::new(label.to_string()).min_size(egui::vec2(width, 0.0));
        if ui.add(full("Install list")).clicked() {
            self.install_cart();
        }
        if ui.add(full("Export Brewfile…")).clicked() {
            self.export_brewfile();
        }
        if ui.add(full("Clear list")).clicked() {
            self.model.clear_cart();
        }
    }

    /// Write a Brewfile for My list, or else the selected package or kit.
    pub fn export_brewfile(&mut self) {
        let items = self.model.export_items();
        if items.is_empty() {
            self.info("Brewfile", "Add items to the list (double-click) or select a kit.");
            return;
        }
        let Some(path) = rfd::FileDialog::new().set_title("Save Brewfile").set_file_name("Brewfile").save_file() else { return };
        self.write_brewfile(&path, &items);
    }

    pub fn write_brewfile(&mut self, path: &std::path::Path, items: &[Item]) {
        let mut text = catalog::brewfile_lines(items.iter()).join("\n");
        text.push('\n');
        match std::fs::write(path, text) {
            Ok(()) => self.log(Tag::Info, &format!("Brewfile saved to {}  (use: brew bundle --file={})\n", path.display(), path.display())),
            Err(e) => self.error("Brewfile", &format!("Could not write {}: {e}", path.display())),
        }
    }
}

/// A category of the list: its name and, to the right, how many entries it has.
pub(super) fn category_row(ui: &mut egui::Ui, name: &str, count: Option<usize>, selected: bool, p: theme::Palette) -> egui::Response {
    let height = ui.spacing().interact_size.y;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), Sense::click());
    let painter = ui.painter().with_clip_rect(rect);
    if selected {
        painter.rect_filled(rect, 5.0, p.accent_soft);
    } else if response.hovered() {
        painter.rect_filled(rect, 5.0, p.hover);
    }
    let font = TextStyle::Body.resolve(ui.style());
    // The count first, so that the name can leave it room: a long name ends in "…" instead of running into the number.
    let count_galley = count.map(|n| painter.layout_no_wrap(n.to_string(), egui::FontId::proportional(font.size - 2.0), p.weak));
    let reserved = count_galley.as_ref().map_or(0.0, |g| g.size().x + 8.0);
    let mut name_job = egui::text::LayoutJob::simple_singleline(name.to_owned(), font, p.text);
    name_job.wrap = egui::text::TextWrapping {
        max_width: (rect.width() - 16.0 - reserved).max(20.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let name_galley = painter.layout_job(name_job);
    painter.galley(rect.left_center() + egui::vec2(8.0, -name_galley.size().y / 2.0), name_galley, p.text);
    if let Some(galley) = count_galley {
        let at = rect.right_center() - egui::vec2(8.0 + galley.size().x, galley.size().y / 2.0);
        painter.galley(at, galley, p.weak);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The Type cell: a small coloured pill for a cask or a formula, plain text for anything else (a kit's "2/5").
fn kind_cell(ui: &mut egui::Ui, r: &Row, p: theme::Palette) {
    let (fg, bg) = match (&r.obj, r.kind.as_str()) {
        (Obj::Item(_), "cask") => (p.cask, p.cask_bg),
        (Obj::Item(_), "formula") => (p.formula, p.formula_bg),
        _ => {
            ui.add(egui::Label::new(&r.kind).truncate());
            return;
        }
    };
    egui::Frame::new().fill(bg).corner_radius(9.0).inner_margin(egui::Margin::symmetric(7, 1)).show(ui, |ui| {
        ui.add(egui::Label::new(RichText::new(&r.kind).size(11.0).color(fg)).truncate());
    });
}

/// The "⋯" at the end of a row. Returns what was picked.
fn row_menu(ui: &mut egui::Ui, r: &Row, can: bool, cart: &std::collections::BTreeSet<String>, p: theme::Palette) -> Option<RowAction> {
    let mut picked = None;
    let visuals = &mut ui.style_mut().visuals.widgets;
    for w in [&mut visuals.inactive, &mut visuals.noninteractive] {
        w.weak_bg_fill = Color32::TRANSPARENT;
        w.bg_stroke = egui::Stroke::NONE;
    }
    ui.menu_button(RichText::new("⋯").color(p.weak), |ui| {
        let (is_kit, in_list) = match &r.obj {
            Obj::Kit(_) => (true, false),
            Obj::Item(i) => (false, cart.contains(&i.key())),
        };
        let mut item = |ui: &mut egui::Ui, enabled: bool, label: &str, action: RowAction| {
            if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
                picked = Some(action);
                ui.close();
            }
        };
        item(ui, can, if is_kit { "Install kit" } else { "Install" }, RowAction::Install);
        item(ui, can && !is_kit && r.installed, "Uninstall", RowAction::Uninstall);
        let list = if is_kit {
            "Add kit to list"
        } else if in_list {
            "Remove from list"
        } else {
            "Add to list"
        };
        item(ui, true, list, RowAction::ToggleList);
        ui.separator();
        item(ui, true, "Copy command", RowAction::CopyCommand);
        item(ui, !is_kit, "Open page", RowAction::OpenPage);
    });
    picked
}

/// The first cell of a row: a green dot when installed, a ring when not, a cart when it is in the list.
fn status_dot(ui: &mut egui::Ui, r: &Row, p: theme::Palette, loading: bool) {
    let size = egui::vec2(ui.available_width(), ui.available_height().max(14.0));
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let center = rect.center();
    if loading {
        // a pulsing grey pill until the first `brew list` has been read: the column keeps its place meanwhile
        let t = ui.input(|i| i.time) as f32;
        let alpha = 0.35 + 0.35 * (t * 3.0).sin().abs();
        let color = p.weak.gamma_multiply(alpha);
        ui.painter().rect_filled(egui::Rect::from_center_size(center, egui::vec2(12.0, 7.0)), 3.5, color);
    } else if r.installed {
        ui.painter().circle_filled(center, 4.0, p.ok);
        response.on_hover_text("Installed");
    } else if r.mark == "🛒" {
        ui.painter().text(center, egui::Align2::CENTER_CENTER, "🛒", egui::FontId::proportional(12.0), p.weak);
        response.on_hover_text("In your list");
    } else {
        ui.painter().circle_stroke(center, 3.5, egui::Stroke::new(1.0, p.weak));
    }
}
