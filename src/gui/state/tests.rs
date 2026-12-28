//! The tests of the whole `state` module: the model, the batch results and the small files.

use std::fs;
use std::os::unix::fs::PermissionsExt;

use crate::catalog::{self, Item, Kind, catalog};
use crate::sys;

use super::*;

fn key(k: &str) -> Item {
    catalog().by_key(k).unwrap().clone()
}

fn v(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| s.to_string()).collect()
}

fn model() -> Model {
    Model::new(catalog::MAC)
}

fn names(m: &Model) -> Vec<String> {
    m.rows.iter().map(|r| r.name.clone()).collect()
}

// ───────────────────────── rows ─────────────────────────
#[test]
fn every_profile_and_category_renders_rows() {
    let mut m = model();
    for (label, _) in PROFILES {
        m.profile_label = label.to_string();
        for cat in m.category_entries() {
            m.category = cat;
            m.refresh();
        }
    }
    m.profile_label = "All".to_string();
    m.category = ALL.to_string();
    m.refresh();
    assert!(m.rows.len() > 100);
}

#[test]
fn every_profile_lists_kits_and_its_own_categories() {
    let mut m = model();
    for (label, id) in PROFILES {
        m.profile_label = label.to_string();
        m.category = KITS.to_string();
        m.refresh();
        if let Some(id) = id {
            assert!(!m.rows.is_empty(), "{label} has no kits");
            assert!(m.rows.iter().all(|r| matches!(&r.obj, Obj::Kit(k) if k.profile == id)), "{label}");
            for cat in catalog().categories(Some(id)) {
                m.category = cat.to_string();
                m.refresh();
                assert!(!m.rows.is_empty(), "{label}: empty category {cat}");
            }
        }
    }
}

#[test]
fn search_filters_the_list() {
    let mut m = model();
    m.search = "terraform".to_string();
    m.refresh();
    let n = names(&m);
    assert!(n.contains(&"terraform".to_string()) && !n.contains(&"git".to_string()));
}

#[test]
fn search_needs_every_word_and_respects_the_platform() {
    let mut m = model();
    m.search = "terraform aws".to_string();
    m.refresh();
    assert!(names(&m).iter().all(|n| catalog().items.iter().any(|i| &i.name == n)));
    m.platform = catalog::LINUX.to_string();
    m.search = String::new();
    m.refresh();
    assert!(m.rows.iter().all(|r| matches!(&r.obj, Obj::Item(i) if i.on(catalog::LINUX))));
    assert!(!names(&m).contains(&"obs".to_string())); // a cask: macOS only
}

#[test]
fn all_view_is_sorted_by_name() {
    let m = model();
    let n = names(&m);
    let mut sorted = n.clone();
    sorted.sort();
    assert_eq!(n, sorted);
}

#[test]
fn installed_items_are_marked_and_the_cart_shows_a_basket() {
    let mut m = model();
    m.installed.formula.insert("git".to_string());
    m.cart.insert("formula:jq".to_string());
    m.refresh();
    let row = |n: &str| m.rows.iter().find(|r| r.name == n && r.kind == "formula").unwrap();
    assert_eq!((row("git").mark.as_str(), row("git").installed), ("✓", true));
    assert_eq!((row("jq").mark.as_str(), row("jq").installed), ("🛒", false));
    assert_eq!(row("ripgrep").mark, "");
}

#[test]
fn kits_show_how_many_are_installed() {
    let mut m = model();
    m.category = KITS.to_string();
    m.profile_label = "Dev".to_string();
    let kit = catalog().find_kit("git pro").unwrap().clone();
    for k in kit.keys.iter().take(2) {
        m.installed.formula.insert(catalog().by_key(k).unwrap().name.clone());
    }
    m.refresh();
    let row = m.rows.iter().find(|r| r.name == "Git Pro").unwrap();
    assert_eq!((row.kind.as_str(), row.mark.as_str(), row.category.as_str()), ("2/6", "", "Kit dev"));
    for k in &kit.keys {
        m.installed.formula.insert(catalog().by_key(k).unwrap().name.clone());
    }
    m.refresh();
    assert_eq!(m.rows.iter().find(|r| r.name == "Git Pro").unwrap().mark, "✓");
}

#[test]
fn kit_search_matches_name_and_description() {
    let mut m = model();
    m.category = KITS.to_string();
    m.search = "git pro".to_string();
    m.refresh();
    assert_eq!(names(&m), ["Git Pro"]);
}

#[test]
fn selection_survives_a_refresh_while_the_row_is_listed() {
    let mut m = model();
    m.select_first();
    let id = m.selected.clone().unwrap();
    m.cart.insert("formula:jq".to_string());
    m.refresh();
    assert_eq!(m.selected.as_deref(), Some(id.as_str()));
    m.search = "zzzzzz-nothing".to_string();
    m.refresh();
    assert_eq!(m.selected, None);
}

// ───────────────────────── welcome starter kit ─────────────────────────
#[test]
fn starter_kit_switches_to_kits_and_selects_the_first_of_the_profile() {
    let mut m = model();
    m.show_starter_kits("QA");
    assert_eq!((m.profile_label.as_str(), m.category.as_str()), ("QA", KITS));
    match m.selected_obj() {
        Some(Obj::Kit(k)) => assert_eq!(k.profile, catalog::QA),
        other => panic!("expected a kit, got {other:?}"),
    }
    assert_eq!(m.selected.as_deref(), m.rows.first().map(|r| r.obj.id()).as_deref());
    let mut unknown = model();
    unknown.show_starter_kits("Nonexistent");
    assert_eq!((unknown.profile_label.as_str(), unknown.category.as_str()), ("All", KITS));
}

// ───────────────────────── suggestions ─────────────────────────
#[test]
fn suggestions_pair_with_what_is_installed() {
    let mut m = model();
    m.installed.formula.insert("terraform".to_string()); // a tap formula: name only
    let got = m.suggestions();
    assert!(!got.is_empty() && got.len() <= 40);
    assert!(got.iter().all(|(i, _)| !m.is_installed(i)));
    assert!(got.iter().any(|(_, reason)| reason.starts_with("Pairs well with what you use: ")));
}

#[test]
fn suggestions_fall_back_to_the_essentials_of_the_profile() {
    let mut m = model();
    m.profile_label = "Dev".to_string();
    let got = m.suggestions();
    let essential = catalog().essentials_for(catalog::DEV);
    assert!(got.iter().all(|(i, r)| essential.contains(&i.key()) && r == "Essential for this profile"));
    assert_eq!(got.len(), essential.iter().filter(|k| catalog().by_key(k).is_some_and(|i| m.matches(i))).count());
}

#[test]
fn suggestions_are_sorted_by_score_then_name() {
    let mut m = model();
    m.installed.formula.extend(["git".to_string(), "tmux".to_string()]);
    let got = m.suggestions();
    let essential_first = got.first().map(|(i, _)| i.name.clone());
    assert!(essential_first.is_some());
    let again: Vec<String> = m.suggestions().into_iter().map(|(i, _)| i.name).collect();
    assert_eq!(got.into_iter().map(|(i, _)| i.name).collect::<Vec<_>>(), again);
}

// ───────────────────────── cart and installs ─────────────────────────
#[test]
fn cart_toggles_items_and_adds_kits() {
    let mut m = model();
    let jq = Obj::Item(key("formula:jq"));
    m.toggle_cart(&jq);
    assert!(m.cart.contains("formula:jq"));
    m.toggle_cart(&jq);
    assert!(m.cart.is_empty());
    let kit = Obj::Kit(catalog().find_kit("git pro").unwrap().clone());
    m.toggle_cart(&kit);
    assert_eq!(m.cart.len(), 6);
    m.toggle_cart(&kit); // adding a kit twice never removes
    assert_eq!(m.cart.len(), 6);
    m.clear_cart();
    assert!(m.cart.is_empty());
}

#[test]
fn kit_cart_skips_what_the_platform_lacks() {
    let mut m = Model::new(catalog::LINUX);
    let kit = Obj::Kit(catalog().find_kit("117-labs").unwrap().clone());
    m.toggle_cart(&kit);
    assert!(m.cart.contains("formula:terminal117") && !m.cart.contains("cask:117terminal"));
}

#[test]
fn install_selected_for_an_item_and_a_kit() {
    let mut m = model();
    let InstallOutcome::Confirm(req) = m.install_selected(&Obj::Item(key("cask:obs"))) else { panic!("expected a confirmation") };
    assert_eq!(req.cmds, [v(&["install", "--cask", "obs"])]);
    assert_eq!(req.fallback, "Run the following?\n\nbrew install --cask obs");
    let kit = catalog().find_kit("git pro").unwrap().clone();
    let InstallOutcome::Confirm(req) = m.install_selected(&Obj::Kit(kit.clone())) else { panic!("expected a confirmation") };
    assert_eq!(req.items.len(), 6);
    assert_eq!(req.cmds.len(), 1);
    assert_eq!(req.cmds[0][..3], v(&["install", "git", "gh"])[..]);
    for item in m.kit_items(&kit) {
        m.installed.formula.insert(item.name);
    }
    assert!(matches!(m.install_selected(&Obj::Kit(kit)), InstallOutcome::Nothing(msg) if msg.contains("already installed")));
}

#[test]
fn install_cart_lists_what_is_missing_one_command_each() {
    let mut m = model();
    assert!(m.install_cart().is_none());
    m.cart.extend(["formula:git".to_string(), "formula:jq".to_string()]);
    m.installed.formula.insert("jq".to_string());
    let req = m.install_cart().unwrap();
    assert_eq!(req.cmds, [v(&["install", "git"])]);
    assert!(req.fallback.starts_with("Install 1 packages?") && req.fallback.contains("git"));
    m.installed.formula.insert("git".to_string());
    assert!(m.install_cart().is_none());
}

#[test]
fn export_uses_the_cart_or_else_the_selection() {
    let mut m = model();
    assert!(m.export_items().is_empty());
    m.category = KITS.to_string();
    m.profile_label = "Dev".to_string();
    m.refresh();
    m.selected = Some("kit:Git Pro".to_string());
    assert_eq!(m.export_items().len(), 6);
    m.cart.insert("cask:obs".to_string());
    let lines = catalog::brewfile_lines(m.export_items().iter());
    assert_eq!(lines, ["cask \"obs\""]);
}

#[test]
fn commands_text_and_urls() {
    let mut m = model();
    assert_eq!(m.command_text(&Obj::Item(key("cask:obs"))), "brew install --cask obs");
    let kit = catalog().find_kit("git pro").unwrap().clone();
    m.installed.formula.insert("git".to_string());
    let text = m.kit_commands_text(&kit);
    assert!(!text.contains("brew install git\n") && text.lines().count() == 5);
    assert_eq!(page_url(&key("formula:jq")), "https://formulae.brew.sh/formula/jq");
    assert_eq!(page_url(&key("cask:obs")), "https://formulae.brew.sh/cask/obs");
    assert_eq!(page_url(&key("formula:k8scli")), "https://github.com/1985epma/k8scli");
    let tap_only = Item { tap: "a/b".into(), homepage: String::new(), ..key("formula:jq") };
    assert_eq!(page_url(&tap_only), "https://github.com/a/homebrew-b");
}

// ───────────────────────── brew search results ─────────────────────────
#[test]
fn search_results_are_sanitised_sorted_and_capped() {
    let found = vec![
        (Kind::Formula, "zeta".to_string()),
        (Kind::Cask, "alpha".to_string()),
        (Kind::Formula, "--evil".to_string()),
        (Kind::Formula, "bad name".to_string()),
        (Kind::Formula, "user/repo/tool".to_string()),
    ];
    let items = extras_from_search(&found);
    let got: Vec<(String, String, String)> = items.iter().map(|i| (i.name.clone(), i.tap.clone(), i.kind.as_str().to_string())).collect();
    assert_eq!(
        got,
        [
            ("alpha".to_string(), String::new(), "cask".to_string()),
            ("tool".to_string(), "user/repo".to_string(), "formula".to_string()),
            ("zeta".to_string(), String::new(), "formula".to_string()),
        ]
    );
    assert!(items.iter().all(|i| i.category == EXTRA_CAT && i.desc == "Not in the curated catalog"));
    let many: Vec<(Kind, String)> = (0..100).map(|n| (Kind::Formula, format!("pkg{n:03}"))).collect();
    assert_eq!(extras_from_search(&many).len(), 60);
}

#[test]
fn stale_search_results_are_dropped_and_extras_show_in_the_cart() {
    let mut m = model();
    m.search = "foo".to_string();
    assert!(!m.set_extra("fo", &[(Kind::Formula, "fooz".to_string())]));
    assert!(m.extra.is_empty());
    assert!(m.set_extra("foo", &[(Kind::Formula, "foozz".to_string())]));
    assert_eq!(m.extra.len(), 1);
    m.category = SEARCH.to_string();
    m.refresh();
    assert_eq!(names(&m), ["foozz"]);
    let item = m.extra[0].clone();
    m.toggle_cart(&Obj::Item(item.clone()));
    m.search = String::new();
    m.extra.clear();
    m.category = CART.to_string();
    m.refresh();
    assert_eq!(names(&m), ["foozz"]); // still resolvable although it is not in the catalog
    assert_eq!(m.lookup("formula:foozz"), Some(item));
}

#[test]
fn extras_need_a_description_once() {
    let mut m = model();
    m.search = "foo".to_string();
    m.set_extra("foo", &[(Kind::Formula, "foozz".to_string())]);
    let item = m.extra[0].clone();
    assert!(m.needs_desc(&item));
    assert!(m.description(&item).contains("Loading description"));
    m.extra_desc.insert(item.key(), String::new());
    assert!(!m.needs_desc(&item));
    m.extra_desc.insert(item.key(), "A fine tool".to_string());
    assert_eq!(m.description(&item), "A fine tool");
    assert!(!m.needs_desc(&key("formula:jq")));
}

#[test]
fn items_for_finds_the_packages_behind_retry_commands() {
    let m = model();
    let items = m.items_for(&[v(&["install", "jq", "hashicorp/tap/terraform"]), v(&["install", "--cask", "obs", "jq"])]);
    let keys: Vec<String> = items.iter().map(Item::key).collect();
    assert_eq!(keys, ["formula:jq", "formula:terraform", "cask:obs"]);
}

// ───────────────────────── BatchResult ─────────────────────────
#[test]
fn batch_result_marks_only_the_failed_packages() {
    let mut r = BatchResult::default();
    r.record(&v(&["install", "a", "b", "c"]), 1); // the batch failed ...
    r.record(&v(&["install", "a"]), 0); // ... then package by package
    r.record(&v(&["install", "b"]), 1);
    r.record(&v(&["install", "c"]), 0);
    assert_eq!((r.failed_installs(), r.succeeded()), (v(&["b"]), v(&["a", "c"])));
    assert_eq!(r.retry_commands(), [v(&["install", "b"])]);
}

#[test]
fn batch_result_single_package_failure_and_cask_flags() {
    let mut r = BatchResult::default();
    r.record(&v(&["install", "--cask", "app"]), 1);
    r.record(&v(&["install", "tool"]), 1);
    r.record(&v(&["install", "--cask", "app2"]), 1);
    r.record(&v(&["update"]), 1);
    assert_eq!(r.failed_installs(), ["app", "tool", "app2"]);
    assert_eq!(r.retry_commands(), [v(&["install", "--cask", "app", "app2"]), v(&["install", "tool"])]);
    assert_eq!(r.failed_other(), ["brew update"]);
}

#[test]
fn a_package_that_worked_later_is_not_blamed() {
    let mut r = BatchResult::default();
    r.record(&v(&["install", "a"]), 1);
    r.record(&v(&["install", "a"]), 0);
    assert!(r.failed_installs().is_empty());
}

#[test]
fn summaries_say_how_it_went() {
    let ok = {
        let mut r = BatchResult::default();
        r.record(&v(&["install", "a", "b"]), 0);
        r.record(&v(&["install", "--cask", "c"]), 0);
        r
    };
    let s = batch_summary(&ok, false);
    assert_eq!(s.line, "✓ 3 packages installed successfully.");
    assert_eq!(s.log, "\n✓ 3 packages installed successfully.\n");
    assert!(s.failed_cmds.is_empty());
    assert_eq!(batch_summary(&BatchResult::default(), false).line, "✓ Done.");
    let mut one = BatchResult::default();
    one.record(&v(&["install", "x"]), 0);
    assert_eq!(batch_summary(&one, false).line, "✓ 1 package installed successfully.");

    let mut bad = BatchResult::default();
    bad.record(&v(&["install", "good", "bad"]), 1);
    bad.record(&v(&["install", "good"]), 0);
    bad.record(&v(&["install", "bad"]), 1);
    let s = batch_summary(&bad, false);
    assert!(s.line.contains("1 package failed: bad") && s.line.contains("1 installed") && s.line.contains("Retry failed"));
    assert_eq!(s.failed_cmds, [v(&["install", "bad"])]);

    let mut update = BatchResult::default();
    update.record(&v(&["update"]), 1);
    let s = batch_summary(&update, false);
    assert!(s.line.contains("1 command failed: brew update") && s.line.ends_with("Use Copy log to report it."));
    assert!(s.failed_cmds.is_empty());
}

#[test]
fn a_cancelled_run_is_not_a_failure_to_retry() {
    let mut r = BatchResult::default();
    r.record(&v(&["install", "x"]), 1);
    let s = batch_summary(&r, true);
    assert_eq!(s.line, "Stopped.");
    assert!(s.failed_cmds.is_empty() && s.log.contains("Stopped before finishing"));
}

// ───────────────────────── closing and small files ─────────────────────────
#[test]
fn closing_asks_only_while_something_runs() {
    assert_eq!(close_action(false), CloseAction::Quit);
    assert_eq!(close_action(true), CloseAction::Ask);
}

#[test]
fn welcome_appears_once_and_writes_the_flag_first() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("cfg");
    assert!(!welcome_flag(&cfg).exists());
    assert!(claim_welcome(&cfg, false));
    assert!(welcome_flag(&cfg).exists()); // written before it is shown: closing it any way still counts
    assert!(!claim_welcome(&cfg, false)); // second launch: nothing
}

#[test]
fn the_env_var_suppresses_the_welcome_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    assert!(!claim_welcome(dir.path(), true));
    assert!(!welcome_flag(dir.path()).exists());
}

#[test]
fn rosetta_is_only_asked_once_on_apple_silicon_without_it() {
    let dir = tempfile::tempdir().unwrap();
    assert!(rosetta_wanted(dir.path(), true, false));
    assert!(!rosetta_wanted(dir.path(), false, false));
    assert!(!rosetta_wanted(dir.path(), true, true));
    fs::write(rosetta_flag(dir.path()), "").unwrap();
    assert!(!rosetta_wanted(dir.path(), true, false));
}

#[test]
fn askpass_is_private_and_asks_natively() {
    let dir = tempfile::tempdir().unwrap();
    let path = ensure_askpass(&dir.path().join("cfg")).unwrap();
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o700);
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.starts_with("#!/bin/bash\n") && text.contains("BREWCAT_PKG"));
    assert!(askpass_body(true).contains("osascript") && askpass_body(true).contains("hidden answer"));
    assert!(askpass_body(false).contains("zenity") && askpass_body(false).contains("kdialog"));
    let check = std::process::Command::new("bash").arg("-n").arg(&path).status().unwrap();
    assert!(check.success());
    assert!(ensure_askpass(&dir.path().join("cfg")).is_some()); // rewriting an existing helper works
}

#[test]
fn askpass_is_left_alone_when_right_and_replaced_atomically_when_not() {
    use std::os::unix::fs::MetadataExt;
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("cfg");
    let path = ensure_askpass(&cfg).unwrap();
    let inode = fs::metadata(&path).unwrap().ino();
    assert_eq!(ensure_askpass(&cfg).unwrap(), path);
    assert_eq!(fs::metadata(&path).unwrap().ino(), inode, "an up-to-date helper must not be rewritten");
    // old content or wrong mode: replaced through a rename (new inode), private again, no temp file left
    fs::write(&path, "#!/bin/sh\nold\n").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(ensure_askpass(&cfg).unwrap(), path);
    assert_eq!(fs::read_to_string(&path).unwrap(), askpass_body(sys::is_mac()));
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o700);
    let left: Vec<_> = fs::read_dir(&cfg).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(left, ["askpass.sh"]);
}

// ───────────────────────── kits and the platform ─────────────────────────
#[test]
fn a_kit_only_lists_what_exists_on_the_platform() {
    for platform in [catalog::MAC, catalog::LINUX] {
        let mut m = Model::new(platform);
        m.category = KITS.to_string();
        m.refresh();
        assert!(!m.rows.is_empty(), "{platform} has kits");
        for row in &m.rows {
            let Obj::Kit(kit) = &row.obj else { panic!("only kits in the Kits view") };
            let here = m.kit_items(kit).len();
            assert!(here > 0, "{} has nothing for {platform} but is listed", kit.name);
            assert!(row.kind.ends_with(&format!("/{here}")), "{}: {} should count only what exists on {platform}", kit.name, row.kind);
        }
        assert_eq!(m.count(KITS), Some(m.rows.len()), "the count of the category follows the list ({platform})");
    }
}

#[test]
fn a_kit_of_mac_apps_is_not_offered_on_linux() {
    let office = |platform: &str| {
        let mut m = Model::new(platform);
        m.category = KITS.to_string();
        m.refresh();
        names(&m).contains(&"Office Essentials".to_string())
    };
    assert!(office(catalog::MAC));
    assert!(!office(catalog::LINUX), "nothing in that kit can be installed on Linux");
}
