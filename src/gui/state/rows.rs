//! What a row of the table is made of: the fixed categories and profiles, the objects a row stands for, and what an
//! install request and its outcome look like.

use std::sync::OnceLock;

use regex::Regex;

use crate::catalog::{self, Item, Kind, Kit};
use crate::sys;

pub const ALL: &str = "★ All";
pub const SUGGEST: &str = "✨ Suggestions";
pub const KITS: &str = "📦 Kits";
pub const CART: &str = "🛒 My list";
pub const SEARCH: &str = "🔎 Homebrew search";
/// Category of the items found with `brew search` that are not in the curated catalog.
pub const EXTRA_CAT: &str = "Homebrew search";

/// (label shown, profile id). `None` means "all profiles".
pub const PROFILES: [(&str, Option<&str>); 14] = [
    ("All", None),
    ("117-labs (by 1985epma)", Some(catalog::LABS)),
    ("Dev", Some(catalog::DEV)),
    ("SRE / Cloud", Some(catalog::SRE)),
    ("QA", Some(catalog::QA)),
    ("Data Scientist", Some(catalog::DS)),
    ("Data Engineer", Some(catalog::DE)),
    ("Support & Network", Some(catalog::NET)),
    ("Security", Some(catalog::SEC)),
    ("Design (web, video, graphics)", Some(catalog::DESIGN)),
    ("DJ / Music", Some(catalog::DJ)),
    ("Office", Some(catalog::OFFICE)),
    ("Vendors (Microsoft, Google, Amazon, Anthropic, Oracle, Apple, IBM, Red Hat…)", Some(catalog::VENDOR)),
    ("Gamer", Some(catalog::GAMER)),
];

/// The platform of this machine, as the catalog names it.
pub fn system() -> &'static str {
    if sys::is_mac() { catalog::MAC } else { catalog::LINUX }
}

/// A row of the table: a package or a kit.
#[derive(Debug, Clone, PartialEq)]
pub enum Obj {
    Item(Item),
    Kit(Kit),
}

impl Obj {
    /// Identity of the row, stable across refreshes.
    pub fn id(&self) -> String {
        match self {
            Obj::Item(i) => i.key(),
            Obj::Kit(k) => format!("kit:{}", k.name),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Row {
    pub obj: Obj,
    /// "✓" (installed), "🛒" (in My list) or empty.
    pub mark: String,
    pub name: String,
    pub kind: String,
    pub category: String,
    pub desc: String,
    /// Why a suggestion is shown.
    pub reason: String,
    pub installed: bool,
}

/// What to confirm before running brew.
#[derive(Debug, Clone)]
pub struct InstallRequest {
    pub title: String,
    pub items: Vec<Item>,
    pub cmds: Vec<Vec<String>>,
    /// The plain question shown when the plan cannot be computed.
    pub fallback: String,
}

/// What a click on an install button leads to.
#[derive(Debug, Clone)]
pub enum InstallOutcome {
    Confirm(InstallRequest),
    /// Nothing to do; say so in the log.
    Nothing(&'static str),
}

pub fn brew_line(cmd: &[String]) -> String {
    format!("brew {}", cmd.join(" "))
}

fn name_ok(name: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[\w][\w.+@/-]*$").expect("valid regex")).is_match(name)
}

/// Items for the names `brew search` found: sorted, at most 60, nothing that is not a plausible package name.
pub fn extras_from_search(found: &[(Kind, String)]) -> Vec<Item> {
    let mut found: Vec<&(Kind, String)> = found.iter().collect();
    found.sort_by(|a, b| (a.1.as_str(), a.0.as_str()).cmp(&(b.1.as_str(), b.0.as_str())));
    let mut items = Vec::new();
    for (kind, full) in found.into_iter().take(60) {
        if !name_ok(full) {
            continue; // ignore anything that is not a plausible package name
        }
        let (tap, name) = match full.rsplit_once('/') {
            Some((tap, name)) => (tap, name), // tap-qualified result: user/repo/name
            None => ("", full.as_str()),
        };
        items.push(Item::external(name, *kind, EXTRA_CAT, "Not in the curated catalog", tap));
    }
    items
}

/// The page where a package can be researched before installing it.
pub fn page_url(item: &Item) -> String {
    if !item.homepage.is_empty() {
        return item.homepage.clone();
    }
    if let Some((user, repo)) = item.tap.split_once('/') {
        return format!("https://github.com/{user}/homebrew-{repo}");
    }
    format!("https://formulae.brew.sh/{}/{}", item.kind.as_str(), item.name)
}
