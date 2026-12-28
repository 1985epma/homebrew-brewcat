//! The Packages tab as data: the filters, the sort, what is listed and selected, and the list of things to install.

use std::collections::{BTreeSet, HashMap, HashSet};

use crate::brewenv::{self, Installed};
use crate::catalog::{self, Item, Kind, Kit, catalog};

use super::rows::{
    ALL, CART, EXTRA_CAT, InstallOutcome, InstallRequest, KITS, Obj, PROFILES, Row, SEARCH, SUGGEST, brew_line, extras_from_search, system,
};

/// The "All / Installed / Not installed" chips above the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatusFilter {
    #[default]
    All,
    Installed,
    NotInstalled,
}

impl StatusFilter {
    pub const CHIPS: [StatusFilter; 3] = [StatusFilter::All, StatusFilter::Installed, StatusFilter::NotInstalled];

    pub fn label(self) -> &'static str {
        match self {
            StatusFilter::All => "All",
            StatusFilter::Installed => "Installed",
            StatusFilter::NotInstalled => "Not installed",
        }
    }

    fn keeps(self, installed: bool) -> bool {
        match self {
            StatusFilter::All => true,
            StatusFilter::Installed => installed,
            StatusFilter::NotInstalled => !installed,
        }
    }
}

/// Why the table has nothing to show (the empty state words it and offers the way out).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Empty {
    /// My list has nothing in it yet.
    MyList,
    /// Homebrew search without anything typed.
    HomebrewSearch,
    /// The search matches nothing.
    NoMatch,
    /// The status chip hides everything.
    Filtered,
    /// Nothing in this category (for this profile and platform).
    Category,
}

/// The column the table is sorted by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    /// Installed first.
    Status,
    Name,
    Type,
    Category,
}

/// Everything the Packages tab shows and lets you pick.
#[derive(Debug)]
pub struct Model {
    pub installed: Installed,
    /// Keys (`kind:name`) of the packages in My list.
    pub cart: BTreeSet<String>,
    pub profile_label: String,
    pub platform: String,
    pub search: String,
    pub category: String,
    /// Results of `brew search` outside the curated catalog.
    pub extra: Vec<Item>,
    pub extra_desc: HashMap<String, String>,
    known_extra: HashMap<String, Item>,
    pub rows: Vec<Row>,
    /// `Obj::id` of the selected row.
    pub selected: Option<String>,
    pub filter: StatusFilter,
    /// The sorted column and whether it goes up. None: the natural order of the list.
    pub sort: Option<(SortKey, bool)>,
    /// How many entries each category of the list has for the current profile, platform, search and filter.
    counts: HashMap<String, usize>,
}

impl Default for Model {
    fn default() -> Self {
        Model::new(system())
    }
}

impl Model {
    pub fn new(platform: &str) -> Model {
        let mut m = Model {
            installed: Installed::default(),
            cart: BTreeSet::new(),
            profile_label: "All".to_string(),
            platform: platform.to_string(),
            search: String::new(),
            category: ALL.to_string(),
            extra: Vec::new(),
            extra_desc: HashMap::new(),
            known_extra: HashMap::new(),
            rows: Vec::new(),
            selected: None,
            filter: StatusFilter::All,
            sort: None,
            counts: HashMap::new(),
        };
        m.refresh();
        m
    }

    pub fn visible_profile(&self) -> Option<&'static str> {
        PROFILES.iter().find(|(label, _)| *label == self.profile_label).and_then(|(_, id)| *id)
    }

    /// The entries of the category list: the special views, then the topics of the profile.
    pub fn category_entries(&self) -> Vec<String> {
        let cats = catalog().categories(self.visible_profile());
        [ALL, SUGGEST, KITS, CART, SEARCH].into_iter().chain(cats).map(String::from).collect()
    }

    pub fn is_installed(&self, item: &Item) -> bool {
        self.installed.has(item.kind, &item.name)
    }

    /// An item of the catalog, or one found with `brew search` earlier.
    pub fn lookup(&self, key: &str) -> Option<Item> {
        catalog().by_key(key).cloned().or_else(|| self.known_extra.get(key).cloned())
    }

    pub fn matches(&self, item: &Item) -> bool {
        if let Some(p) = self.visible_profile()
            && !item.in_profile(p)
        {
            return false;
        }
        if !item.on(&self.platform) {
            return false;
        }
        let q = self.search.trim().to_lowercase();
        if q.is_empty() {
            return true;
        }
        let hay = item.haystack();
        q.split_whitespace().all(|w| hay.contains(w))
    }

    /// Uninstalled items that pair with what is installed (by shared tags) or are essential for the profile,
    /// best first, with the reason.
    pub fn suggestions(&self) -> Vec<(Item, String)> {
        let cat = catalog();
        let have: Vec<&Item> = cat.items.iter().filter(|i| self.is_installed(i)).collect();
        let mut weights: HashMap<&str, i32> = HashMap::new();
        for i in &have {
            for t in &i.tags {
                *weights.entry(t.as_str()).or_insert(0) += 1;
            }
        }
        let prof = self.visible_profile();
        let essentials: HashSet<&str> = match prof {
            Some(p) => cat.essentials_for(p).iter().map(String::as_str).collect(),
            None => cat.essentials.values().flatten().map(String::as_str).collect(),
        };
        let mut out: Vec<(i32, &Item, String)> = Vec::new();
        for item in &cat.items {
            if self.is_installed(item) || !self.matches(item) {
                continue;
            }
            let shared: Vec<&str> = item.tags.iter().map(String::as_str).filter(|t| weights.contains_key(t)).collect();
            let mut score: i32 = shared.iter().map(|t| weights[t]).sum();
            let mut reason = String::new();
            if !shared.is_empty() {
                let srcs: Vec<&str> =
                    have.iter().filter(|h| h.tags.iter().any(|t| shared.contains(&t.as_str()))).map(|h| h.name.as_str()).take(3).collect();
                reason = format!("Pairs well with what you use: {}", srcs.join(", "));
            }
            if essentials.contains(item.key().as_str()) {
                score += 3;
                if reason.is_empty() {
                    reason = "Essential for this profile".to_string();
                }
            }
            if score > 0 {
                out.push((score, item, reason));
            }
        }
        out.sort_by(|a, b| (-a.0, a.1.name.as_str()).cmp(&(-b.0, b.1.name.as_str())));
        out.into_iter().take(40).map(|(_, i, r)| (i.clone(), r)).collect()
    }

    fn item_row(&self, item: &Item, reason: &str) -> Row {
        let installed = self.is_installed(item);
        let mark = if installed {
            "✓"
        } else if self.cart.contains(&item.key()) {
            "🛒"
        } else {
            ""
        };
        Row {
            obj: Obj::Item(item.clone()),
            mark: mark.to_string(),
            name: item.name.clone(),
            kind: item.kind.as_str().to_string(),
            category: item.category.clone(),
            desc: item.desc.clone(),
            reason: reason.to_string(),
            installed,
        }
    }

    fn kit_row(&self, kit: &Kit) -> Row {
        let items = self.kit_items(kit);
        let done = items.iter().filter(|i| self.is_installed(i)).count();
        Row {
            obj: Obj::Kit(kit.clone()),
            mark: if done == items.len() { "✓" } else { "" }.to_string(),
            name: kit.name.clone(),
            kind: format!("{done}/{}", items.len()),
            category: format!("Kit {}", kit.profile),
            desc: kit.desc.clone(),
            reason: String::new(),
            installed: false,
        }
    }

    /// Rebuild the rows for the current profile, platform, search and category. The selection is kept when its
    /// row is still listed.
    pub fn refresh(&mut self) {
        let cat = catalog();
        let q = self.search.trim().to_lowercase();
        let mut rows = Vec::new();
        if self.category == KITS {
            let prof = self.visible_profile();
            for kit in &cat.kits {
                if prof.is_some_and(|p| kit.profile != p) || !self.kit_listed(kit) {
                    continue;
                }
                if !q.is_empty() && !format!("{}{}", kit.name, kit.desc).to_lowercase().contains(&q) {
                    continue;
                }
                rows.push(self.kit_row(kit));
            }
        } else {
            let on_platform = |i: &Item| i.on(&self.platform);
            let pairs: Vec<(Item, String)> = if self.category == SUGGEST {
                self.suggestions()
            } else if self.category == CART {
                self.cart.iter().filter_map(|k| self.lookup(k)).filter(|i| self.matches(i)).map(|i| (i, String::new())).collect()
            } else if self.category == SEARCH {
                self.extra.iter().filter(|i| on_platform(i)).map(|i| (i.clone(), String::new())).collect()
            } else {
                let mut items: Vec<&Item> = cat.items.iter().collect();
                items.sort_by(|a, b| a.name.cmp(&b.name));
                let mut pairs: Vec<(Item, String)> = items
                    .into_iter()
                    .filter(|i| (self.category == ALL || i.in_category(&self.category)) && self.matches(i))
                    .map(|i| (i.clone(), String::new()))
                    .collect();
                if self.category == ALL {
                    pairs.extend(self.extra.iter().filter(|i| on_platform(i)).map(|i| (i.clone(), String::new())));
                }
                pairs
            };
            rows.extend(pairs.iter().map(|(i, r)| self.item_row(i, r)));
            rows.retain(|r| self.filter.keeps(r.installed));
        }
        self.sort_rows(&mut rows);
        self.rows = rows;
        self.recount();
        if self.selected.as_ref().is_some_and(|id| !self.rows.iter().any(|r| &r.obj.id() == id)) {
            self.selected = None;
        }
    }

    fn sort_rows(&self, rows: &mut [Row]) {
        let Some((key, up)) = self.sort else { return };
        rows.sort_by(|a, b| {
            let order = match key {
                SortKey::Status => b.installed.cmp(&a.installed).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
                SortKey::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                SortKey::Type => a.kind.cmp(&b.kind).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
                SortKey::Category => a.category.cmp(&b.category).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
            };
            if up { order } else { order.reverse() }
        });
    }

    /// A click on a column header: ascending, then descending, then back to the natural order.
    pub fn toggle_sort(&mut self, key: SortKey) {
        self.sort = match self.sort {
            Some((k, true)) if k == key => Some((key, false)),
            Some((k, false)) if k == key => None,
            _ => Some((key, true)),
        };
        self.refresh();
    }

    /// What to tell the user when `rows` is empty.
    pub fn empty_reason(&self) -> Empty {
        if self.category == CART && self.cart.is_empty() {
            Empty::MyList
        } else if self.category == SEARCH && self.search.trim().is_empty() {
            Empty::HomebrewSearch
        } else if !self.search.trim().is_empty() {
            Empty::NoMatch
        } else if self.filter != StatusFilter::All {
            Empty::Filtered
        } else {
            Empty::Category
        }
    }

    pub fn set_filter(&mut self, filter: StatusFilter) {
        self.filter = filter;
        self.refresh();
    }

    /// The number shown next to a category in the list. None for the ones that cannot be counted cheaply
    /// (Suggestions).
    pub fn count(&self, category: &str) -> Option<usize> {
        self.counts.get(category).copied()
    }

    fn recount(&mut self) {
        let cat = catalog();
        let q = self.search.trim().to_lowercase();
        let on_platform = |i: &&Item| i.on(&self.platform);
        let base: Vec<&Item> = cat.items.iter().filter(|i| self.matches(i) && self.filter.keeps(self.is_installed(i))).collect();
        let extra = self.extra.iter().filter(on_platform).filter(|i| self.filter.keeps(self.is_installed(i))).count();
        let prof = self.visible_profile();
        let kits = cat
            .kits
            .iter()
            .filter(|k| prof.is_none_or(|p| k.profile == p) && self.kit_listed(k))
            .filter(|k| q.is_empty() || format!("{}{}", k.name, k.desc).to_lowercase().contains(&q))
            .count();
        let in_list =
            self.cart.iter().filter_map(|k| self.lookup(k)).filter(|i| self.matches(i) && self.filter.keeps(self.is_installed(i))).count();
        let mut counts = HashMap::new();
        counts.insert(ALL.to_string(), base.len() + extra);
        counts.insert(KITS.to_string(), kits);
        counts.insert(CART.to_string(), in_list);
        counts.insert(SEARCH.to_string(), extra);
        for c in cat.categories(prof) {
            counts.insert(c.to_string(), base.iter().filter(|i| i.in_category(c)).count());
        }
        self.counts = counts;
    }

    pub fn selected_row(&self) -> Option<&Row> {
        let id = self.selected.as_ref()?;
        self.rows.iter().find(|r| &r.obj.id() == id)
    }

    pub fn selected_obj(&self) -> Option<&Obj> {
        self.selected_row().map(|r| &r.obj)
    }

    pub fn select_first(&mut self) {
        self.selected = self.rows.first().map(|r| r.obj.id());
    }

    /// Show the kits of `profile_label` and select the first one. Installs nothing.
    pub fn show_starter_kits(&mut self, profile_label: &str) {
        if PROFILES.iter().any(|(label, _)| *label == profile_label) {
            self.profile_label = profile_label.to_string();
        }
        self.category = KITS.to_string();
        self.refresh();
        self.select_first();
    }

    pub fn set_installed(&mut self, installed: Installed) {
        self.installed = installed;
        self.refresh();
    }

    /// Take the results of `brew search` for `q`; a result for an older query is dropped (returns false).
    pub fn set_extra(&mut self, q: &str, found: &[(Kind, String)]) -> bool {
        if q != self.search.trim() {
            return false;
        }
        self.extra = extras_from_search(found);
        for item in &self.extra {
            self.known_extra.insert(item.key(), item.clone());
        }
        self.refresh();
        true
    }

    /// A kit is listed only when something in it exists on the chosen platform: a kit of Mac apps has nothing to
    /// show or to install on Linux.
    fn kit_listed(&self, kit: &Kit) -> bool {
        !self.kit_items(kit).is_empty()
    }

    /// The items of a kit that exist on the chosen platform.
    pub fn kit_items(&self, kit: &Kit) -> Vec<Item> {
        kit.keys.iter().filter_map(|k| self.lookup(k)).filter(|i| i.on(&self.platform)).collect()
    }

    /// The brew lines that would install what a kit still lacks.
    pub fn kit_commands_text(&self, kit: &Kit) -> String {
        let lines: Vec<String> =
            self.kit_items(kit).iter().filter(|i| !self.is_installed(i)).map(|i| brew_line(&i.install_cmd())).collect();
        lines.join("\n")
    }

    /// The text of the command box for the selected row.
    pub fn command_text(&self, obj: &Obj) -> String {
        match obj {
            Obj::Kit(k) => self.kit_commands_text(k),
            Obj::Item(i) => brew_line(&i.install_cmd()),
        }
    }

    /// The description shown for a row: for packages found with `brew search` it is the text brew gave us.
    pub fn description(&self, item: &Item) -> String {
        if item.category == EXTRA_CAT {
            return match self.extra_desc.get(&item.key()) {
                Some(d) if !d.is_empty() => d.clone(),
                _ => "Not in the curated catalog. Loading description…".to_string(),
            };
        }
        item.desc.clone()
    }

    /// True when the description of this package from `brew search` still has to be fetched.
    pub fn needs_desc(&self, item: &Item) -> bool {
        item.category == EXTRA_CAT && !self.extra_desc.contains_key(&item.key())
    }

    pub fn toggle_cart(&mut self, obj: &Obj) {
        match obj {
            Obj::Kit(kit) => {
                let keys: Vec<String> = self.kit_items(kit).iter().map(Item::key).collect();
                self.cart.extend(keys);
            }
            Obj::Item(item) => {
                let key = item.key();
                if !self.cart.remove(&key) {
                    self.cart.insert(key);
                }
            }
        }
        self.refresh();
    }

    pub fn clear_cart(&mut self) {
        self.cart.clear();
        self.refresh();
    }

    /// Install button for the selected row.
    pub fn install_selected(&self, obj: &Obj) -> InstallOutcome {
        let (items, cmds) = match obj {
            Obj::Kit(kit) => {
                let items: Vec<Item> = self.kit_items(kit).into_iter().filter(|i| !self.is_installed(i)).collect();
                let cmds = catalog::install_commands(&items);
                (items, cmds)
            }
            Obj::Item(item) => (vec![item.clone()], vec![item.install_cmd()]),
        };
        if cmds.is_empty() {
            return InstallOutcome::Nothing("Everything in this kit is already installed.\n");
        }
        let lines: Vec<String> = cmds.iter().map(|c| brew_line(c)).collect();
        InstallOutcome::Confirm(InstallRequest {
            title: "Confirm installation".to_string(),
            items,
            cmds,
            fallback: format!("Run the following?\n\n{}", lines.join("\n")),
        })
    }

    /// "Install list": every package in My list that is not installed and exists on this platform. None when
    /// there is nothing to install.
    pub fn install_cart(&self) -> Option<InstallRequest> {
        let items: Vec<Item> =
            self.cart.iter().filter_map(|k| self.lookup(k)).filter(|i| !self.is_installed(i) && i.on(&self.platform)).collect();
        if items.is_empty() {
            return None;
        }
        let names: Vec<&str> = items.iter().map(|i| i.name.as_str()).collect();
        Some(InstallRequest {
            title: "Install list".to_string(),
            cmds: items.iter().map(Item::install_cmd).collect(),
            fallback: format!("Install {} packages?\n\n{}", items.len(), names.join(", ")),
            items: items.clone(),
        })
    }

    /// The items to put in a Brewfile: My list, or else the selected package or kit.
    pub fn export_items(&self) -> Vec<Item> {
        let mut keys: BTreeSet<String> = self.cart.clone();
        if keys.is_empty() {
            match self.selected_obj() {
                Some(Obj::Kit(kit)) => keys.extend(kit.keys.iter().cloned()),
                Some(Obj::Item(item)) => {
                    keys.insert(item.key());
                }
                None => {}
            }
        }
        keys.iter().filter_map(|k| self.lookup(k)).filter(|i| i.on(&self.platform)).collect()
    }

    /// The catalog items behind `brew install` commands (used to plan a retry).
    pub fn items_for(&self, cmds: &[Vec<String>]) -> Vec<Item> {
        let mut items: Vec<Item> = Vec::new();
        for cmd in cmds {
            let kind = if cmd.iter().any(|a| a == "--cask") { Kind::Cask } else { Kind::Formula };
            for name in brewenv::package_names(cmd) {
                let found = catalog().items.iter().chain(self.known_extra.values()).find(|i| i.kind == kind && i.full_name() == name);
                if let Some(found) = found
                    && !items.contains(found)
                {
                    items.push(found.clone());
                }
            }
        }
        items
    }
}
