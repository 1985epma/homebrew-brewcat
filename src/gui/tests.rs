//! Flows of the window without a window: workers are real (a fake `brew` script on disk), dialogs are answered
//! through the same queue the buttons use, and drawing runs headless through `Context::run_ui`.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui;

use crate::brewrunner::Tag;
use crate::catalog::{self, Kind, catalog};
use crate::extras_core::Scope;
use crate::gui::app::{BrewcatApp, Options, Tab};
use crate::gui::dialogs::{Answer, Dialog, Then};
use crate::gui::extras::McpForm;
use crate::gui::msg::{FoundSkill, Job, Msg, ScanOk};
use crate::gui::state::{CART, KITS, Obj, PROFILES, welcome_flag};

fn app_in(dir: &Path, brew: Option<String>) -> BrewcatApp {
    BrewcatApp::new(
        egui::Context::default(),
        Options {
            brew,
            home: dir.join("home"),
            cfg_dir: dir.join("cfg"),
            no_welcome: true,
            startup_delay: None,
            refresh_on_start: false,
            ensure_bundle: false,
        },
    )
}

/// A `brew` shell script; every call is appended to calls.log. `body` is the case arms for $1.
fn fake_brew(dir: &Path, body: &str) -> String {
    let script = dir.join("brew");
    std::fs::write(&script, format!("#!/bin/sh\necho \"$@\" >> \"{}/calls.log\"\ncase \"$1\" in\n{body}\nesac\nexit 0\n", dir.display()))
        .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script.to_string_lossy().into_owned()
}

fn calls(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("calls.log")).map(|t| t.lines().map(String::from).collect()).unwrap_or_default()
}

/// Let the window handle what workers send until `cond` holds.
fn pump(app: &mut BrewcatApp, cond: impl Fn(&BrewcatApp) -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !cond(app) && Instant::now() < end {
        app.drain();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(cond(app), "timed out waiting for the window");
}

fn v(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| s.to_string()).collect()
}

fn real_installs(dir: &Path) -> Vec<String> {
    calls(dir).into_iter().filter(|c| c.starts_with("install") && !c.contains("--dry-run")).collect()
}

fn front_text(app: &BrewcatApp) -> String {
    match app.dialogs.front() {
        Some(Dialog::Plan { text, .. } | Dialog::Confirm { text, .. } | Dialog::Info { text, .. } | Dialog::Error { text, .. }) => {
            text.clone()
        }
        other => panic!("expected a text dialog, got {other:?}"),
    }
}

fn no_panic_plan() -> crate::gui::app::PlanFn {
    Arc::new(|_, _| panic!("brew exploded"))
}

// ───────────────────────── first-run welcome ─────────────────────────
#[test]
fn welcome_appears_once_writes_the_flag_and_never_installs() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), Some("/fake/brew".into()));
    app.no_welcome = false;
    assert!(!welcome_flag(&app.cfg_dir).exists());
    assert!(app.maybe_welcome());
    assert!(welcome_flag(&app.cfg_dir).exists() && app.dialogs.len() == 1);
    assert!(matches!(app.dialogs.front(), Some(Dialog::Welcome { .. })));
    app.answer_front(Answer::Start(None)); // Skip
    assert!(!app.busy && !app.planning && app.dialogs.is_empty());
    assert!(!app.maybe_welcome() && app.dialogs.is_empty()); // second launch: nothing
}

#[test]
fn the_welcome_flag_is_written_even_when_it_is_closed_with_the_window_button() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    app.no_welcome = false;
    app.maybe_welcome();
    let dismissed = app.dialogs.front().unwrap().dismissed();
    app.answer_front(dismissed);
    assert!(welcome_flag(&app.cfg_dir).exists());
}

#[test]
fn the_no_welcome_variable_suppresses_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    app.no_welcome = true;
    assert!(!app.maybe_welcome());
    assert!(app.dialogs.is_empty() && !welcome_flag(&app.cfg_dir).exists());
}

#[test]
fn a_starter_kit_switches_to_kits_and_selects_the_first_of_the_profile() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), Some("/fake/brew".into()));
    app.tab = Tab::Mcp;
    app.dialogs.push_back(Dialog::Welcome { selected: 4 });
    app.answer_front(Answer::Start(Some("QA".to_string())));
    assert_eq!((app.model.profile_label.as_str(), app.model.category.as_str(), app.tab), ("QA", KITS, Tab::Packages));
    match app.model.selected_obj() {
        Some(Obj::Kit(k)) => assert_eq!(k.profile, catalog::QA),
        other => panic!("expected a kit, got {other:?}"),
    }
    assert!(!app.busy && app.dialogs.is_empty()); // choosing a starter kit installs nothing
    assert!(app.model.category_entries().contains(&app.model.category));
}

// ───────────────────────── confirmation with the plan ─────────────────────────
#[test]
fn install_confirmation_shows_the_plan_and_runs_on_accept() {
    let dir = tempfile::tempdir().unwrap();
    let brew = fake_brew(
        dir.path(),
        "install) case \"$*\" in *--dry-run*) printf '==> Would install 1 formula:\\nx 1\\n==> Would install 1 dependency for x:\\nlibfoo 2\\n' ;; esac ;;",
    );
    let mut app = app_in(dir.path(), Some(brew));
    app.show_starter_kits("Dev");
    let Some(Obj::Kit(kit)) = app.model.selected_obj().cloned() else { panic!("a kit is selected") };
    app.install_selected();
    assert!(app.planning);
    assert_eq!(app.status, "Checking what will change…");
    pump(&mut app, |a| !a.planning && !a.dialogs.is_empty());
    assert_eq!(app.status, "");
    let Some(Dialog::Plan { title, text, cmds }) = app.dialogs.front().cloned() else { panic!("expected the plan dialog") };
    assert_eq!(title, "Confirm installation");
    assert!(text.starts_with("Summary: ") && text.contains("libfoo") && text.contains("\n\nWill run:\nbrew install"), "{text}");
    assert_eq!(cmds[0][0], "install");
    assert!(real_installs(dir.path()).is_empty(), "nothing runs before the answer");
    app.answer_front(Answer::Yes);
    assert!(app.busy);
    pump(&mut app, |a| !a.busy);
    assert_eq!(real_installs(dir.path()).len(), 1);
    let n = app.model.kit_items(&kit).len();
    assert_eq!(app.status, format!("✓ {n} packages installed successfully."));
    assert!(app.log_text().contains("$ brew install") && app.log_text().contains("→ exit code 0"));
}

#[test]
fn cancel_in_the_plan_dialog_installs_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let brew = fake_brew(dir.path(), "install) exit 0 ;;");
    let mut app = app_in(dir.path(), Some(brew));
    app.model.cart.insert("formula:git".to_string());
    app.install_cart();
    pump(&mut app, |a| !a.planning && !a.dialogs.is_empty());
    assert!(matches!(app.dialogs.front(), Some(Dialog::Plan { .. })));
    app.answer_front(Answer::No);
    std::thread::sleep(Duration::from_millis(100));
    app.drain();
    assert!(!app.busy && real_installs(dir.path()).is_empty());
}

#[test]
fn the_confirmation_falls_back_to_the_plain_question_when_the_plan_fails() {
    let dir = tempfile::tempdir().unwrap();
    let brew = fake_brew(dir.path(), "install) exit 0 ;;");
    let mut app = app_in(dir.path(), Some(brew));
    app.plan_fn = no_panic_plan();
    app.model.cart.insert("formula:git".to_string());
    app.install_cart();
    pump(&mut app, |a| !a.planning && !a.dialogs.is_empty());
    let Some(Dialog::Confirm { text, then: Then::RunBrew(cmds), .. }) = app.dialogs.front().cloned() else {
        panic!("expected the plain question")
    };
    assert!(text.starts_with("Install 1 packages?") && text.contains("git"));
    assert_eq!(cmds, [v(&["install", "git"])]);
    app.answer_front(Answer::Yes);
    pump(&mut app, |a| !a.busy);
    assert_eq!(real_installs(dir.path()), ["install -- git"]);
}

#[test]
fn saying_no_to_the_plain_question_still_installs_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let brew = fake_brew(dir.path(), "install) exit 0 ;;");
    let mut app = app_in(dir.path(), Some(brew));
    app.plan_fn = no_panic_plan();
    app.model.cart.insert("formula:git".to_string());
    app.install_cart();
    pump(&mut app, |a| !a.dialogs.is_empty());
    app.answer_front(Answer::No);
    assert!(!app.busy && real_installs(dir.path()).is_empty());
}

#[test]
fn without_brew_the_plain_confirmation_is_immediate() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    app.model.cart.insert("formula:git".to_string());
    app.install_cart();
    assert!(!app.planning);
    assert!(matches!(app.dialogs.front(), Some(Dialog::Confirm { .. })));
    app.answer_front(Answer::Yes); // there is no brew to run: it is said, not crashed
    assert!(matches!(app.dialogs.front(), Some(Dialog::Error { title, .. }) if title == "Homebrew"));
    assert!(front_text(&app).contains("brew not found"));
}

#[test]
fn an_empty_list_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    app.install_cart();
    assert_eq!(front_text(&app), "Nothing to install in the list.");
}

#[test]
fn a_kit_that_is_installed_already_only_writes_to_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    app.show_starter_kits("Dev");
    let Some(Obj::Kit(kit)) = app.model.selected_obj().cloned() else { panic!() };
    for item in app.model.kit_items(&kit) {
        app.model.installed.formula.insert(item.name.clone());
        app.model.installed.cask.insert(item.name);
    }
    app.install_selected();
    assert!(app.dialogs.is_empty() && app.log_text().contains("already installed"));
}

#[test]
fn uninstall_asks_first_and_names_the_cask_flag() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), Some("/fake/brew".into()));
    app.model.platform = "mac".to_string(); // casks only exist on macOS; the default platform is the machine's
    app.model.installed.cask.insert("obs".to_string());
    app.model.search = "obs".to_string();
    app.model.refresh();
    app.model.selected = Some("cask:obs".to_string());
    app.uninstall_selected();
    let Some(Dialog::Confirm { title, text, then: Then::RunBrew(cmds) }) = app.dialogs.front().cloned() else { panic!() };
    assert_eq!((title.as_str(), text.as_str()), ("Uninstall", "Uninstall obs?"));
    assert_eq!(cmds, [v(&["uninstall", "--cask", "obs"])]);
}

// ───────────────────────── failure tracking ─────────────────────────
#[test]
fn a_failed_batch_enables_retry_and_retry_reruns_only_the_failed() {
    let dir = tempfile::tempdir().unwrap();
    let brew = fake_brew(dir.path(), "install) for a in \"$@\"; do [ \"$a\" = bad ] && exit 1; done ;;");
    let mut app = app_in(dir.path(), Some(brew));
    app.run_brew(vec![v(&["install", "good", "bad"])]);
    pump(&mut app, |a| !a.busy);
    assert_eq!(app.failed_cmds, [v(&["install", "bad"])]);
    assert!(app.status.contains("1 package failed") && app.status.contains("bad"), "{}", app.status);
    assert!(app.log_text().contains("Retry failed"));

    // Retry goes through the same confirmation (the plan is unavailable here) and runs only "bad".
    app.plan_fn = no_panic_plan();
    let before = real_installs(dir.path()).len();
    app.retry_failed();
    pump(&mut app, |a| !a.dialogs.is_empty());
    let text = front_text(&app);
    assert!(text.contains("bad") && !text.contains("good"), "{text}");
    app.answer_front(Answer::Yes);
    pump(&mut app, |a| !a.busy);
    let new: Vec<String> = real_installs(dir.path()).split_off(before);
    assert_eq!(new, ["install -- bad"]);
    assert_eq!(app.failed_cmds, [v(&["install", "bad"])]); // still failing, still retryable
}

#[test]
fn retry_asks_for_confirmation_and_cancel_runs_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let brew = fake_brew(dir.path(), "install) exit 1 ;;");
    let mut app = app_in(dir.path(), Some(brew));
    app.run_brew(vec![v(&["install", "bad"])]);
    pump(&mut app, |a| !a.busy);
    let before = real_installs(dir.path()).len();
    app.retry_failed();
    pump(&mut app, |a| !a.dialogs.is_empty());
    app.answer_front(Answer::No);
    assert!(!app.busy && real_installs(dir.path()).len() == before);
}

#[test]
fn retry_does_nothing_while_busy_or_when_nothing_failed() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    app.retry_failed();
    assert!(app.dialogs.is_empty());
    app.failed_cmds = vec![v(&["install", "x"])];
    app.busy = true;
    app.retry_failed();
    assert!(app.dialogs.is_empty());
}

#[test]
fn success_shows_a_one_line_summary_with_the_count() {
    let dir = tempfile::tempdir().unwrap();
    let brew = fake_brew(dir.path(), "install) exit 0 ;;");
    let mut app = app_in(dir.path(), Some(brew));
    app.run_brew(vec![v(&["install", "a", "b"]), v(&["install", "--cask", "c"])]);
    pump(&mut app, |a| !a.busy);
    assert!(app.failed_cmds.is_empty());
    assert_eq!(app.status, "✓ 3 packages installed successfully.");
}

#[test]
fn a_stopped_run_is_not_a_failure_to_retry() {
    let dir = tempfile::tempdir().unwrap();
    let brew = fake_brew(dir.path(), "install) echo started; sleep 30 ;;");
    let mut app = app_in(dir.path(), Some(brew));
    app.run_brew(vec![v(&["install", "x"])]);
    pump(&mut app, |a| a.log_text().contains("started"));
    assert!(app.busy && app.runner.running());
    app.runner.terminate();
    pump(&mut app, |a| !a.busy);
    assert_eq!(app.status, "Stopped.");
    assert!(app.failed_cmds.is_empty());
    assert!(app.log_text().contains("Stopped before finishing"));
}

#[test]
fn only_one_batch_runs_at_a_time() {
    let dir = tempfile::tempdir().unwrap();
    let brew = fake_brew(dir.path(), "install) sleep 1 ;;");
    let mut app = app_in(dir.path(), Some(brew));
    app.run_brew(vec![v(&["install", "x"])]);
    app.run_brew(vec![v(&["install", "y"])]); // ignored: busy
    pump(&mut app, |a| !a.busy);
    assert_eq!(real_installs(dir.path()), ["install -- x"]);
}

#[test]
fn finishing_a_batch_reads_the_installed_list_again() {
    let dir = tempfile::tempdir().unwrap();
    let brew = fake_brew(dir.path(), "list) printf 'git\\n' ;;");
    let mut app = app_in(dir.path(), Some(brew));
    app.run_brew(vec![v(&["update"])]);
    pump(&mut app, |a| !a.busy && a.model.installed.formula.contains("git"));
    assert!(app.status.contains("✗") || app.status.contains("Done") || app.status.contains("✓"));
}

// ───────────────────────── closing ─────────────────────────
#[test]
fn closing_an_idle_window_just_quits_and_stopping_the_runner_is_harmless() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    assert!(!app.on_close_requested(true));
    assert!(app.dialogs.is_empty());
    app.shutdown(); // terminate() is a harmless no-op when idle
    assert!(app.runner.cancelled());
    assert!(!app.on_close_requested(false));
}

#[test]
fn closing_during_an_install_asks_and_can_be_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    app.busy = true;
    assert!(app.on_close_requested(true));
    assert_eq!(front_text(&app), "An installation is still running. Quit and stop it?");
    assert!(app.on_close_requested(true) && app.dialogs.len() == 1); // asked once
    app.answer_front(Answer::No);
    assert!(!app.quit_confirmed);
    assert!(app.on_close_requested(true)); // still asks next time
    app.answer_front(Answer::Yes);
    assert!(app.quit_confirmed);
    assert!(!app.on_close_requested(true)); // confirmed: let it close
}

#[test]
fn closing_during_an_install_stops_the_brew_child() {
    let dir = tempfile::tempdir().unwrap();
    let brew = fake_brew(dir.path(), "update) echo started; sleep 60 ;;");
    let mut app = app_in(dir.path(), Some(brew));
    app.run_brew(vec![v(&["update"])]);
    pump(&mut app, |a| a.runner.running() && a.log_text().contains("started"));
    assert!(app.busy);
    app.shutdown();
    assert!(!app.runner.running());
    pump(&mut app, |a| !a.busy);
}

// ───────────────────────── clipboard, diagnostics, links ─────────────────────────
#[test]
fn copy_log_puts_the_log_on_the_clipboard() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    app.log(Tag::Info, "hello log\n");
    app.copy_log();
    assert!(app.last_copied.as_deref().unwrap().contains("hello log"));
    assert_eq!(app.status, "Log copied to clipboard.");
}

#[test]
fn the_log_keeps_tags_and_lines() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    app.log(Tag::Cmd, "\n$ brew update\n");
    app.log(Tag::Out, "a\nb\n");
    let lines: Vec<(Tag, &str)> = app.log_lines.iter().map(|(t, l)| (*t, l.as_str())).collect();
    assert_eq!(lines, [(Tag::Cmd, ""), (Tag::Cmd, "$ brew update"), (Tag::Out, "a"), (Tag::Out, "b")]);
    assert_eq!(app.log_text(), "\n$ brew update\na\nb\n");
}

#[test]
fn diagnostics_are_copied_and_the_user_is_told() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    app.handle(Msg::Diagnostics("REPORT BODY".to_string()));
    assert_eq!(app.last_copied.as_deref(), Some("REPORT BODY"));
    assert_eq!(front_text(&app), "Copied. Paste it in your issue.");
}

#[test]
fn pages_open_in_the_browser() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), Some("/fake/brew".into()));
    app.open_url("https://formulae.brew.sh/formula/jq".to_string());
    assert_eq!(app.opened_urls, ["https://formulae.brew.sh/formula/jq"]);
}

#[test]
fn a_brewfile_is_written_for_the_list() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    app.model.platform = "mac".to_string(); // casks only exist on macOS; the default platform is the machine's
    app.model.cart.extend(["formula:jq".to_string(), "cask:obs".to_string()]);
    let items = app.model.export_items();
    let path = dir.path().join("Brewfile");
    app.write_brewfile(&path, &items);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "cask \"obs\"\nbrew \"jq\"\n");
    assert!(app.log_text().contains("Brewfile saved to") && app.log_text().contains("brew bundle --file="));
    app.write_brewfile(&dir.path().join("no/such/dir/Brewfile"), &items);
    assert!(matches!(app.dialogs.front(), Some(Dialog::Error { .. })));
}

#[test]
fn exporting_nothing_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    app.export_brewfile(); // nothing in the list and nothing selected: no file dialog opens
    assert_eq!(front_text(&app), "Add items to the list (double-click) or select a kit.");
}

// ───────────────────────── Rosetta ─────────────────────────
#[test]
fn rosetta_is_asked_once_and_declining_is_remembered() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    app.check_rosetta(false, false); // not Apple Silicon
    app.check_rosetta(true, true); // already there
    assert!(app.dialogs.is_empty());
    app.check_rosetta(true, false);
    assert!(matches!(app.dialogs.front(), Some(Dialog::Confirm { then: Then::InstallRosetta, .. })));
    assert!(front_text(&app).contains("Rosetta 2 is not installed"));
    app.answer_front(Answer::No);
    assert!(app.log_text().contains("softwareupdate --install-rosetta --agree-to-license"));
    app.check_rosetta(true, false);
    assert!(app.dialogs.is_empty(), "declined once: never asked again");
}

#[test]
fn the_welcome_comes_before_the_rosetta_question() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    app.no_welcome = false;
    app.maybe_welcome();
    app.check_rosetta(true, false);
    assert!(matches!(app.dialogs[0], Dialog::Welcome { .. }) && matches!(app.dialogs[1], Dialog::Confirm { .. }));
}

#[test]
fn the_startup_timer_shows_the_dialogs_after_the_delay() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    app.no_welcome = false;
    app.startup_at = Some(Instant::now() + Duration::from_secs(3600));
    app.tick(&egui::Context::default());
    assert!(app.dialogs.is_empty() && app.startup_at.is_some());
    app.startup_at = Some(Instant::now());
    app.tick(&egui::Context::default());
    assert!(app.startup_at.is_none());
    assert!(matches!(app.dialogs.front(), Some(Dialog::Welcome { .. })));
}

// ───────────────────────── search and descriptions ─────────────────────────
#[test]
fn typing_searches_all_of_homebrew_after_a_pause() {
    let dir = tempfile::tempdir().unwrap();
    let brew = fake_brew(
        dir.path(),
        "search) case \"$2\" in --formulae) printf 'foozz-tool\\n' ;; esac ;;\ndesc) printf 'foozz-tool: A fine tool\\n' ;;",
    );
    let mut app = app_in(dir.path(), Some(brew));
    app.model.search = "f".to_string();
    app.on_search_changed();
    assert!(app.search_deadline.is_none()); // one letter: no brew search
    app.model.search = "foozz".to_string();
    app.on_search_changed();
    assert!(app.search_deadline.is_some());
    app.search_deadline = Some(Instant::now()); // the pause is over
    app.tick(&egui::Context::default());
    pump(&mut app, |a| !a.model.extra.is_empty());
    assert_eq!(app.model.extra[0].name, "foozz-tool");
    // the result shows at the end of ★ All and in its own view, with its description fetched once
    app.on_category(crate::gui::state::SEARCH.to_string());
    assert_eq!(app.model.rows.len(), 1);
    app.model.select_first();
    app.ensure_desc();
    app.ensure_desc();
    pump(&mut app, |a| a.model.extra_desc.values().any(|d| d == "A fine tool"));
    assert_eq!(calls(dir.path()).iter().filter(|c| c.starts_with("desc")).count(), 1);
}

#[test]
fn a_search_result_for_an_older_query_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    app.model.search = "newer".to_string();
    app.handle(Msg::Search { query: "older".to_string(), found: vec![(Kind::Formula, "older-tool".to_string())] });
    assert!(app.model.extra.is_empty());
}

#[test]
fn changing_the_profile_keeps_the_category_when_it_still_exists() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    app.model.category = "Cloud CLIs".to_string();
    app.model.profile_label = "SRE / Cloud".to_string();
    app.on_profile();
    assert_eq!(app.model.category, "Cloud CLIs");
    app.model.profile_label = "Gamer".to_string(); // no such category there
    app.on_profile();
    assert_eq!(app.model.category, "★ All");
}

// ───────────────────────── Skills and MCP ─────────────────────────
fn skill(dir: &Path, name: &str) -> std::path::PathBuf {
    let f = dir.join("src").join(name);
    std::fs::create_dir_all(&f).unwrap();
    std::fs::write(f.join("SKILL.md"), format!("---\nname: {name}\n---\n")).unwrap();
    f
}

#[test]
fn installing_skills_asks_then_asks_again_before_replacing() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    let (a, b) = (skill(dir.path(), "alpha"), skill(dir.path(), "beta"));
    let found =
        |f: &Path| FoundSkill { folder: f.to_path_buf(), name: f.file_name().unwrap().to_string_lossy().into_owned(), desc: String::new() };
    app.handle(Msg::Scan(Ok(ScanOk {
        spec: "anthropics/skills".into(),
        tmp: None,
        commit: "abcdef0123456".into(),
        remote: true,
        skills: vec![found(&a), found(&b)],
    })));
    assert!(app.log_text().contains("Found 2 skill(s)."));
    app.install_skills(); // nothing ticked
    assert_eq!(front_text(&app), "Select one or more skills first (scan a source).");
    app.answer_front(Answer::Yes);
    app.skills.select_all(true);
    app.skills.bar.on = [true, false, false];
    std::fs::create_dir_all(app.home.join(".claude/skills/alpha")).unwrap(); // alpha exists already
    app.install_skills();
    let text = front_text(&app);
    assert!(text.starts_with("Install skill(s): alpha, beta\nSource: anthropics/skills @ abcdef0123\n"), "{text}");
    assert!(!text.contains("trusted list"));
    app.answer_front(Answer::Yes);
    // the skills are vetted on a worker; alpha exists, so the replacement is asked about and beta waits behind it
    pump(&mut app, |a| !a.dialogs.is_empty());
    let Some(Dialog::Confirm { title, then: Then::Replace(dest), .. }) = app.dialogs.front().cloned() else {
        panic!("expected the overwrite question")
    };
    assert_eq!(title, "Overwrite");
    assert_eq!(dest, app.home.join(".claude/skills/alpha"));
    assert!(!app.home.join(".claude/skills/beta").exists());
    app.answer_front(Answer::No); // keep alpha as it is
    assert!(app.dialogs.is_empty());
    pump(&mut app, |a| !a.skills.busy); // beta is copied on a worker
    assert!(app.home.join(".claude/skills/beta/SKILL.md").exists());
    assert!(!app.home.join(".claude/skills/alpha/SKILL.md").exists());
    assert!(app.log_text().contains("✓ beta → "));
    assert_eq!(app.skills.rows[1].marks, "C · ·"); // the marks follow
}

#[test]
fn skills_replace_an_existing_folder_when_agreed() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    let a = skill(dir.path(), "alpha");
    app.skills.apply_scan(
        ScanOk {
            spec: "x/y".into(),
            tmp: None,
            commit: String::new(),
            remote: false,
            skills: vec![FoundSkill { folder: a, name: "alpha".into(), desc: String::new() }],
        },
        &app.home.clone(),
    );
    app.skills.select_all(true);
    std::fs::create_dir_all(app.home.join(".claude/skills/alpha")).unwrap();
    app.install_skills();
    assert!(front_text(&app).contains("not in brewcat's trusted list"));
    app.answer_front(Answer::Yes);
    pump(&mut app, |a| !a.dialogs.is_empty()); // the overwrite question comes back from the worker
    app.answer_front(Answer::Yes); // replace
    pump(&mut app, |a| !a.skills.busy);
    assert!(app.home.join(".claude/skills/alpha/SKILL.md").exists());
    assert!(app.dialogs.is_empty());
}

#[test]
fn copying_skills_happens_on_a_worker_and_nothing_else_can_start_meanwhile() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    let a = skill(dir.path(), "alpha");
    app.skills.apply_scan(
        ScanOk {
            spec: "x/y".into(),
            tmp: None,
            commit: String::new(),
            remote: false,
            skills: vec![FoundSkill { folder: a, name: "alpha".into(), desc: String::new() }],
        },
        &app.home.clone(),
    );
    app.skills.select_all(true);
    app.install_skills();
    app.answer_front(Answer::Yes); // confirm
    // the window is marked busy at once: the vetting and the copy run on a worker, not in this frame
    assert!(app.skills.busy);
    // while it works, a second install and a scan (which would delete the clone being copied) do nothing
    app.install_skills();
    assert!(app.dialogs.is_empty());
    app.skills.source = "x/y".to_string();
    app.scan_skills();
    assert!(!app.skills.scanning);
    pump(&mut app, |a| !a.skills.busy);
    assert!(app.home.join(".claude/skills/alpha/SKILL.md").exists());
    assert!(app.log_text().contains("✓ alpha → "));
    assert!(app.skills.jobs.is_empty() && app.status.is_empty());
    app.install_skills(); // idle again: the confirmation opens
    assert!(!app.dialogs.is_empty());
}

#[test]
fn a_skill_that_fails_to_copy_is_reported_and_frees_the_window() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    let a = skill(dir.path(), "alpha");
    app.skills.apply_scan(
        ScanOk {
            spec: "x/y".into(),
            tmp: None,
            commit: String::new(),
            remote: false,
            skills: vec![FoundSkill { folder: a.clone(), name: "alpha".into(), desc: String::new() }],
        },
        &app.home.clone(),
    );
    app.skills.select_all(true);
    app.install_skills();
    std::fs::remove_dir_all(&a).unwrap(); // the clone vanishes before the copy
    app.answer_front(Answer::Yes);
    pump(&mut app, |a| !a.skills.busy);
    assert!(app.log_text().contains("✗ alpha → "), "{}", app.log_text());
    assert!(app.skills.jobs.is_empty());
}

#[test]
fn the_log_keeps_only_the_newest_lines() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    let extra = 500;
    for i in 0..crate::gui::app::MAX_LOG_LINES + extra {
        app.log(Tag::Out, &format!("line {i}\n"));
    }
    assert_eq!(app.log_lines.len(), crate::gui::app::MAX_LOG_LINES);
    assert_eq!(app.log_lines[0].1, format!("line {extra}"));
    assert_eq!(app.log_lines.last().unwrap().1, format!("line {}", crate::gui::app::MAX_LOG_LINES + extra - 1));
    assert!(app.log_text().starts_with(&format!("line {extra}\nline {}\n", extra + 1)));
}

#[test]
fn the_log_text_has_one_line_per_entry_and_a_chunk_with_several_lines_is_split() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    app.log(Tag::Info, "a\nb\n");
    app.log(Tag::Err, "no newline at the end");
    assert_eq!(app.log_text(), "a\nb\nno newline at the end\n");
}

#[test]
fn a_failed_scan_is_reported_in_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    app.skills.scanning = true;
    app.handle(Msg::Scan(Err("git clone failed".to_string())));
    assert!(!app.skills.scanning && app.log_text().contains("Scan failed: git clone failed"));
}

#[test]
fn skills_need_a_target() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    let a = skill(dir.path(), "alpha");
    app.skills.apply_scan(
        ScanOk {
            spec: "x/y".into(),
            tmp: None,
            commit: String::new(),
            remote: false,
            skills: vec![FoundSkill { folder: a, name: "alpha".into(), desc: String::new() }],
        },
        &app.home.clone(),
    );
    app.skills.select_all(true);
    app.skills.bar.on = [false; 3];
    app.install_skills();
    assert_eq!(front_text(&app), "Select at least one target (Claude, Kiro or VS Code).");
}

#[test]
fn an_mcp_server_is_confirmed_then_written() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    app.install_mcp();
    assert_eq!(front_text(&app), "Pick a server or fill in name and command.");
    app.answer_front(Answer::Yes);
    app.mcp.pick_preset(1);
    app.install_mcp();
    let text = front_text(&app);
    assert!(text.starts_with("Add MCP server 'memory'") && !text.contains("Custom command"), "{text}");
    assert!(text.contains(&app.home.join(".claude.json").to_string_lossy().into_owned()));
    app.answer_front(Answer::No);
    assert!(!app.home.join(".claude.json").exists());
    app.install_mcp();
    app.answer_front(Answer::Yes);
    let config: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(app.home.join(".claude.json")).unwrap()).unwrap();
    assert_eq!(config["mcpServers"]["memory"]["command"], "npx");
    assert!(app.log_text().contains("✓ memory → "));
    assert_eq!(app.mcp.marks[1], "C · ·");
}

#[test]
fn a_custom_mcp_command_is_flagged_and_bad_arguments_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    app.mcp.form = McpForm { name: "mine".into(), command: "node".into(), args: "server.js".into(), env: "A=1".into() };
    app.install_mcp();
    assert!(front_text(&app).contains("⚠ Custom command"));
    app.answer_front(Answer::No);
    app.mcp.form.args = "\"broken".to_string();
    app.install_mcp();
    assert!(matches!(app.dialogs.front(), Some(Dialog::Error { title, .. }) if title == "MCP"));
    assert!(front_text(&app).starts_with("Invalid arguments"));
    assert_eq!(app.mcp.bar.scope, Scope::User);
}

// ───────────────────────── headless rendering ─────────────────────────
fn frame(ctx: &egui::Context, app: &mut BrewcatApp) {
    let raw =
        egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1180.0, 720.0))), ..Default::default() };
    ctx.run_ui(raw, |ui| app.draw(ui)).drop_without_applying_deltas();
}

#[test]
fn every_profile_and_category_renders_without_panicking() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), Some("/fake/brew".into()));
    let ctx = app.ctx.clone();
    frame(&ctx, &mut app);
    for (label, _) in PROFILES {
        app.model.profile_label = label.to_string();
        app.on_profile();
        for cat in app.model.category_entries() {
            app.on_category(cat);
            app.model.select_first();
            frame(&ctx, &mut app);
        }
    }
    app.model.profile_label = "All".to_string();
    app.on_category("★ All".to_string());
    assert!(!app.model.rows.is_empty());
    frame(&ctx, &mut app);
}

#[test]
fn every_tab_window_and_dialog_renders() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    let ctx = app.ctx.clone();
    frame(&ctx, &mut app);
    for tab in [Tab::Skills, Tab::Mcp, Tab::Packages] {
        app.tab = tab;
        frame(&ctx, &mut app);
    }
    app.tab = Tab::Skills;
    let a = skill(dir.path(), "alpha");
    app.skills.apply_scan(
        ScanOk {
            spec: "x".into(),
            tmp: None,
            commit: String::new(),
            remote: false,
            skills: vec![FoundSkill { folder: a, name: "alpha".into(), desc: "d".into() }],
        },
        &app.home.clone(),
    );
    frame(&ctx, &mut app);
    app.tab = Tab::Mcp;
    app.mcp.pick_preset(0);
    frame(&ctx, &mut app);
    app.tab = Tab::Packages;
    app.show_help = true;
    app.show_about = true;
    app.busy = true;
    app.log(Tag::Err, "boom\n");
    app.log(Tag::Out, "out\n");
    frame(&ctx, &mut app);
    frame(&ctx, &mut app);
    assert!(app.show_help && app.show_about);
    for dialog in [
        Dialog::Welcome { selected: 2 },
        Dialog::Plan { title: "t".into(), text: "Summary: 1 to install.".into(), cmds: vec![] },
        Dialog::Confirm { title: "t".into(), text: "yes?".into(), then: Then::Quit },
        Dialog::Info { title: "t".into(), text: "i".into() },
        Dialog::Error { title: "t".into(), text: "e".into() },
    ] {
        app.dialogs.push_back(dialog);
        frame(&ctx, &mut app);
        frame(&ctx, &mut app);
        app.dialogs.pop_front();
    }
}

#[test]
fn a_selected_package_and_a_selected_kit_render_their_details() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), Some("/fake/brew".into()));
    let ctx = app.ctx.clone();
    app.model.installed.formula.insert("git".to_string());
    app.model.cart.insert("formula:jq".to_string());
    app.model.search = "git".to_string();
    app.model.refresh();
    app.model.select_first();
    frame(&ctx, &mut app);
    app.show_starter_kits("Dev");
    frame(&ctx, &mut app);
    app.model.search = String::new();
    app.on_category(CART.to_string());
    app.model.select_first();
    frame(&ctx, &mut app);
    assert!(app.model.selected.is_some());
}

#[test]
fn the_logo_is_a_texture_and_the_window_title_is_brewcat() {
    let dir = tempfile::tempdir().unwrap();
    let app = app_in(dir.path(), None);
    assert!(app.logo_tex.is_some());
    assert_eq!(catalog().by_key("formula:jq").map(|i| i.name.as_str()), Some("jq"));
}

#[test]
fn the_profile_list_has_the_expected_labels() {
    assert_eq!(PROFILES[0].0, "All");
    assert_eq!(PROFILES[1].0, "117-labs (by 1985epma)");
    assert_eq!(PROFILES.len(), 14);
}

// ───────────────────────── clicking ─────────────────────────
// Real pointer events through the headless egui context: move, press, release, one frame each, like a user's click.
struct Pointer {
    time: f64,
}

impl Pointer {
    fn new() -> Pointer {
        Pointer { time: 0.0 }
    }

    /// One frame with `events`. Returns the repaint delay egui reports for it.
    fn frame(&mut self, app: &mut BrewcatApp, events: Vec<egui::Event>) -> std::time::Duration {
        self.time += 0.05;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1180.0, 720.0))),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let ctx = app.ctx.clone();
        let out = ctx.run_ui(raw, |ui| app.draw(ui));
        let delay = out.viewport_output.get(&egui::ViewportId::ROOT).map(|v| v.repaint_delay).unwrap_or(std::time::Duration::MAX);
        out.drop_without_applying_deltas();
        delay
    }

    /// Press and release the primary button at `(x, y)`. Returns the repaint delay after the release.
    fn click(&mut self, app: &mut BrewcatApp, x: f32, y: f32) -> std::time::Duration {
        let pos = egui::pos2(x, y);
        let button =
            |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        self.frame(app, vec![egui::Event::PointerMoved(pos)]);
        self.frame(app, vec![button(true)]);
        self.frame(app, vec![button(false)])
    }
}

fn settled_app(dir: &std::path::Path) -> (BrewcatApp, Pointer) {
    let mut app = app_in(dir, Some("/fake/brew".into()));
    let mut pointer = Pointer::new();
    for _ in 0..4 {
        pointer.frame(&mut app, vec![]); // panels and the table need a couple of frames to find their size
    }
    (app, pointer)
}

#[test]
fn clicking_anywhere_on_a_row_selects_it_also_on_the_text() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, mut pointer) = settled_app(dir.path());
    let (mut hits, mut total) = (0, 0);
    let mut missed: Vec<(f32, f32)> = Vec::new();
    for y in (165..545).step_by(7) {
        for x in (231..800).step_by(23) {
            app.model.selected = None;
            pointer.click(&mut app, x as f32, y as f32);
            total += 1;
            if app.model.selected.is_some() {
                hits += 1;
            } else {
                missed.push((x as f32, y as f32));
            }
        }
    }
    // a few clicks land on a column's resize handle; anything beyond that is text swallowing the click
    assert!(
        hits * 100 >= total * 95,
        "only {hits} of {total} clicks on rows selected one; missed e.g. {:?}",
        &missed[..missed.len().min(8)]
    );
}

#[test]
fn the_screen_is_repainted_after_a_click_so_the_new_selection_shows_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, mut pointer) = settled_app(dir.path());
    // the row is drawn after the details panel: without another frame the panel would show the old selection
    // until the mouse moves
    let delay = pointer.click(&mut app, 300.0, 200.0);
    assert!(app.model.selected.is_some(), "the click missed the table");
    assert_eq!(delay, std::time::Duration::ZERO, "no repaint was requested after the click");
}

#[test]
fn a_double_click_on_a_row_adds_it_to_my_list() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, mut pointer) = settled_app(dir.path());
    pointer.click(&mut app, 300.0, 200.0);
    let first = app.model.selected.clone().expect("the first click selects the row");
    pointer.click(&mut app, 300.0, 200.0);
    assert_eq!(app.model.cart.len(), 1, "the double click did not add the row");
    assert!(
        app.model.cart.iter().any(|k| first.ends_with(k.as_str()) || k.ends_with(first.trim_start_matches("item:"))),
        "{first} / {:?}",
        app.model.cart
    );
}

#[test]
fn an_unreadable_installed_list_keeps_the_marks_and_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let ok = fake_brew(dir.path(), "list) case \"$2\" in --formula) printf 'git\\n' ;; *) ;; esac ;;");
    let mut app = app_in(dir.path(), Some(ok));
    app.refresh_installed();
    pump(&mut app, |a| a.model.installed.has(Kind::Formula, "git"));

    // brew now fails: git must stay marked as installed, with a warning instead of a silent blank list
    let failing = tempfile::tempdir().unwrap();
    app.brew = Some(fake_brew(failing.path(), "list) exit 1 ;;"));
    app.refresh_installed();
    pump(&mut app, |a| a.log_text().contains("could not read the installed"));
    assert!(app.model.installed.has(Kind::Formula, "git"));
    assert!(app.status.starts_with("⚠ could not read the installed"));
}

// ───────────────────────── phase 1 of the redesign: log, search, theme ─────────────────────────
fn key_frame(ctx: &egui::Context, app: &mut BrewcatApp, key: egui::Key, modifiers: egui::Modifiers, text: Option<&str>) {
    let mut events = vec![egui::Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers }];
    if let Some(t) = text {
        events.push(egui::Event::Text(t.to_string()));
    }
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1180.0, 720.0))),
        events,
        ..Default::default()
    };
    ctx.run_ui(raw, |ui| app.draw(ui)).drop_without_applying_deltas();
}

#[test]
fn the_log_starts_closed_and_opens_when_brew_runs() {
    let dir = tempfile::tempdir().unwrap();
    let brew = fake_brew(dir.path(), "*) echo ok ;;");
    let mut app = app_in(dir.path(), Some(brew));
    let ctx = app.ctx.clone();
    assert!(!app.log_open);
    frame(&ctx, &mut app);
    app.run_brew(vec![v(&["update"])]);
    assert!(app.log_open);
    pump(&mut app, |a| !a.busy);
    frame(&ctx, &mut app);
    // The user can close it again and it stays closed until the next batch.
    app.log_open = false;
    frame(&ctx, &mut app);
    assert!(!app.log_open);
}

#[test]
fn both_themes_draw_the_window_with_the_log_open() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), Some("/fake/brew".into()));
    app.log(Tag::Out, "out\n");
    app.log(Tag::Err, "err\n");
    app.log_open = true;
    app.model.select_first();
    for dark in [true, false] {
        let ctx = egui::Context::default();
        crate::gui::theme::apply(&ctx);
        ctx.set_theme(if dark { egui::Theme::Dark } else { egui::Theme::Light });
        frame(&ctx, &mut app);
        frame(&ctx, &mut app);
    }
}

#[test]
fn command_k_and_slash_focus_the_search_box() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), Some("/fake/brew".into()));
    let ctx = app.ctx.clone();
    let id = crate::gui::app::search_id();
    frame(&ctx, &mut app);
    assert_ne!(ctx.memory(|m| m.focused()), Some(id));

    key_frame(&ctx, &mut app, egui::Key::K, egui::Modifiers::COMMAND, None);
    frame(&ctx, &mut app);
    assert_eq!(ctx.memory(|m| m.focused()), Some(id), "⌘K focuses the search");

    // `/` from another tab goes back to Packages... only when nothing is being typed into.
    ctx.memory_mut(|m| m.surrender_focus(id));
    app.tab = Tab::Packages;
    frame(&ctx, &mut app);
    key_frame(&ctx, &mut app, egui::Key::Slash, egui::Modifiers::NONE, Some("/"));
    frame(&ctx, &mut app);
    assert_eq!(ctx.memory(|m| m.focused()), Some(id), "/ focuses the search");
    assert!(app.model.search.is_empty(), "the / itself is not typed into the box");
}

#[test]
fn escape_clears_the_search() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), Some("/fake/brew".into()));
    let ctx = app.ctx.clone();
    let id = crate::gui::app::search_id();
    frame(&ctx, &mut app);
    ctx.memory_mut(|m| m.request_focus(id));
    app.model.search = "git".to_string();
    app.model.refresh();
    frame(&ctx, &mut app);
    assert_eq!(ctx.memory(|m| m.focused()), Some(id));
    key_frame(&ctx, &mut app, egui::Key::Escape, egui::Modifiers::NONE, None);
    frame(&ctx, &mut app);
    assert!(app.model.search.is_empty(), "Esc empties the search");
}

// ───────────────────────── phase 2 of the redesign: filter, sort, counts, row menu, banner, toast ─────────────────────────
use crate::brewenv::Installed;
use crate::gui::app::RowAction;
use crate::gui::state::{ALL, SortKey, StatusFilter};

/// An app that has two known packages installed (a formula and a cask of the catalog). Casks exist only on macOS,
/// so the platform is fixed to mac whatever the machine running the tests is.
fn app_with_installed(dir: &Path) -> (BrewcatApp, String, String) {
    let mut app = app_in(dir, Some("/fake/brew".into()));
    app.model.platform = catalog::MAC.to_string();
    app.model.refresh();
    let f = catalog().items.iter().find(|i| i.kind == Kind::Formula && i.on(&app.model.platform)).unwrap().name.clone();
    let c = catalog().items.iter().find(|i| i.kind == Kind::Cask && i.on(&app.model.platform)).unwrap().name.clone();
    app.model.set_installed(Installed { formula: [f.clone()].into(), cask: [c.clone()].into() });
    (app, f, c)
}

#[test]
fn the_status_chips_filter_the_rows_and_the_counts() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, f, c) = app_with_installed(dir.path());
    let all = app.model.rows.len();
    assert_eq!(app.model.count(ALL), Some(all));

    app.model.set_filter(StatusFilter::Installed);
    let names: Vec<&str> = app.model.rows.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(app.model.rows.len(), 2, "{names:?}");
    assert!(names.contains(&f.as_str()) && names.contains(&c.as_str()));
    assert!(app.model.rows.iter().all(|r| r.installed));
    assert_eq!(app.model.count(ALL), Some(2));

    app.model.set_filter(StatusFilter::NotInstalled);
    assert_eq!(app.model.rows.len(), all - 2);
    assert!(app.model.rows.iter().all(|r| !r.installed));

    app.model.set_filter(StatusFilter::All);
    assert_eq!(app.model.rows.len(), all);
}

#[test]
fn category_counts_match_what_the_category_lists() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    for cat in app.model.category_entries() {
        let Some(n) = app.model.count(&cat) else { continue };
        app.on_category(cat.clone());
        assert_eq!(app.model.rows.len(), n, "category {cat}");
    }
    // The search narrows the counts too.
    app.on_category(ALL.to_string());
    let before = app.model.count(ALL).unwrap();
    app.model.search = "terraform".to_string();
    app.model.refresh();
    assert!(app.model.count(ALL).unwrap() < before);
    assert_eq!(app.model.count(ALL), Some(app.model.rows.len()));
}

#[test]
fn a_header_click_sorts_up_then_down_then_back_to_the_natural_order() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, f, _) = app_with_installed(dir.path());
    let natural: Vec<String> = app.model.rows.iter().map(|r| r.name.clone()).collect();

    app.model.toggle_sort(SortKey::Name);
    assert_eq!(app.model.sort, Some((SortKey::Name, true)));
    let up: Vec<String> = app.model.rows.iter().map(|r| r.name.to_lowercase()).collect();
    assert!(up.windows(2).all(|w| w[0] <= w[1]));

    app.model.toggle_sort(SortKey::Name);
    assert_eq!(app.model.sort, Some((SortKey::Name, false)));
    let down: Vec<String> = app.model.rows.iter().map(|r| r.name.to_lowercase()).collect();
    assert!(down.windows(2).all(|w| w[0] >= w[1]));

    app.model.toggle_sort(SortKey::Name);
    assert_eq!(app.model.sort, None);
    assert_eq!(app.model.rows.iter().map(|r| r.name.clone()).collect::<Vec<_>>(), natural);

    // The status column puts what is installed first; another column starts over at ascending.
    app.model.toggle_sort(SortKey::Status);
    assert!(app.model.rows[0].installed && app.model.rows[1].installed && !app.model.rows[2].installed);
    assert!(app.model.rows.iter().any(|r| r.name == f));
    app.model.toggle_sort(SortKey::Category);
    assert_eq!(app.model.sort, Some((SortKey::Category, true)));
}

#[test]
fn the_row_menu_acts_on_the_row_it_was_opened_on() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), Some("/fake/brew".into()));
    let second = app.model.rows[1].clone();
    app.model.selected = Some(second.obj.id());
    app.run_row_action(RowAction::ToggleList);
    assert!(app.model.cart.contains(&match &second.obj {
        Obj::Item(i) => i.key(),
        Obj::Kit(_) => unreachable!(),
    }));
    app.run_row_action(RowAction::ToggleList);
    assert!(app.model.cart.is_empty());
    app.run_row_action(RowAction::CopyCommand);
    assert!(app.last_copied.as_deref().is_some_and(|t| t.contains("brew install")));
    // Nothing selected: nothing happens.
    app.model.selected = None;
    app.run_row_action(RowAction::CopyCommand);
}

#[test]
fn an_unreadable_installed_list_shows_a_banner_until_it_can_be_read() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), Some("/fake/brew".into()));
    let ctx = app.ctx.clone();
    app.handle(Msg::InstalledFailed("brew list exited 1".into()));
    assert_eq!(app.installed_error.as_deref(), Some("brew list exited 1"));
    frame(&ctx, &mut app);
    app.handle(Msg::Installed(Installed::default()));
    assert!(app.installed_error.is_none());
    frame(&ctx, &mut app);
}

#[test]
fn the_end_of_a_batch_raises_a_toast_that_expires() {
    let dir = tempfile::tempdir().unwrap();
    let brew = fake_brew(dir.path(), "*) echo ok ;;");
    let mut app = app_in(dir.path(), Some(brew));
    let ctx = app.ctx.clone();
    app.run_brew(vec![v(&["update"])]);
    pump(&mut app, |a| a.toast.is_some());
    let toast = app.toast.clone().unwrap();
    assert!(toast.ok && toast.text.starts_with('✓'));
    frame(&ctx, &mut app);
    assert!(app.toast.is_some());
    app.toast.as_mut().unwrap().until = Instant::now() - Duration::from_secs(1);
    frame(&ctx, &mut app);
    assert!(app.toast.is_none(), "an old toast is dropped");

    app.toast("✗ 1 package failed: x".to_string(), false);
    assert!(app.toast.as_ref().unwrap().until > Instant::now() + Duration::from_secs(5), "a failure stays longer");
}

#[test]
fn the_new_widgets_draw_in_every_view() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _, _) = app_with_installed(dir.path());
    let ctx = app.ctx.clone();
    crate::gui::theme::apply(&ctx);
    app.installed_error = Some("brew list exited 1".into());
    app.toast("✓ Done.".into(), true);
    for filter in StatusFilter::CHIPS {
        app.model.set_filter(filter);
        for key in [SortKey::Status, SortKey::Name, SortKey::Type, SortKey::Category] {
            app.model.toggle_sort(key);
            for cat in [ALL.to_string(), KITS.to_string(), CART.to_string()] {
                app.on_category(cat);
                frame(&ctx, &mut app);
            }
        }
    }
}

// ───────────────────────── phase 3 of the redesign: empty states, skeleton, narrow windows, shortcuts ─────────────────────────
use crate::gui::state::{Empty, PackagesLayout, SEARCH};

fn frame_at(ctx: &egui::Context, app: &mut BrewcatApp, width: f32, height: f32) {
    let raw =
        egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, height))), ..Default::default() };
    ctx.run_ui(raw, |ui| app.draw(ui)).drop_without_applying_deltas();
}

#[test]
fn the_empty_reason_says_why_there_is_nothing_to_list() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _, _) = app_with_installed(dir.path());

    app.on_category(CART.to_string());
    assert!(app.model.rows.is_empty());
    assert_eq!(app.model.empty_reason(), Empty::MyList);

    app.on_category(SEARCH.to_string());
    assert_eq!(app.model.empty_reason(), Empty::HomebrewSearch);

    app.on_category(ALL.to_string());
    app.model.search = "zzzz-no-such-package".to_string();
    app.model.refresh();
    assert!(app.model.rows.is_empty());
    assert_eq!(app.model.empty_reason(), Empty::NoMatch);

    app.model.search.clear();
    app.model.set_filter(StatusFilter::Installed);
    app.model.installed = Installed::default();
    app.model.refresh();
    assert!(app.model.rows.is_empty());
    assert_eq!(app.model.empty_reason(), Empty::Filtered);

    app.model.set_filter(StatusFilter::All);
    assert_eq!(app.model.empty_reason(), Empty::Category);
}

#[test]
fn every_empty_state_and_every_width_draws() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _, _) = app_with_installed(dir.path());
    let ctx = app.ctx.clone();
    crate::gui::theme::apply(&ctx);
    for (width, height) in [(1180.0, 720.0), (900.0, 600.0), (760.0, 560.0), (700.0, 520.0)] {
        app.on_category(CART.to_string());
        frame_at(&ctx, &mut app, width, height);
        app.on_category(SEARCH.to_string());
        frame_at(&ctx, &mut app, width, height);
        app.on_category(ALL.to_string());
        app.model.search = "zzzz-no-such-package".to_string();
        app.model.refresh();
        frame_at(&ctx, &mut app, width, height);
        app.model.search.clear();
        app.model.set_filter(StatusFilter::NotInstalled);
        frame_at(&ctx, &mut app, width, height);
        app.model.set_filter(StatusFilter::All);
        app.model.select_first();
        frame_at(&ctx, &mut app, width, height);
        for tab in [Tab::Skills, Tab::Mcp, Tab::Packages] {
            app.tab = tab;
            frame_at(&ctx, &mut app, width, height);
        }
    }
}

#[test]
fn narrow_windows_drop_the_side_panels_in_order() {
    let wide = PackagesLayout::for_width(1200.0);
    assert!(wide.side_categories && wide.details);
    let medium = PackagesLayout::for_width(1000.0);
    assert!(!medium.side_categories && medium.details, "the category list becomes a drop-down first");
    let narrow = PackagesLayout::for_width(800.0);
    assert!(!narrow.side_categories && !narrow.details, "then the details panel goes");
}

#[test]
fn a_side_panel_is_only_shown_when_the_table_still_fits_next_to_it() {
    use crate::gui::state::room;
    for width in (700..1500).step_by(10).map(|w| w as f32) {
        let layout = PackagesLayout::for_width(width);
        let beside = if layout.details { room::DETAILS } else { 0.0 } + if layout.side_categories { room::CATEGORIES } else { 0.0 };
        assert!(width - beside >= room::TABLE, "{width} px: the table gets {} px, it needs {}", width - beside, room::TABLE);
        assert!(!layout.side_categories || layout.details, "{width} px: the category list never stays without the details panel");
    }
    let default_window = PackagesLayout::for_width(1180.0 - 32.0);
    assert!(default_window.side_categories && default_window.details, "the window opens with everything in it");
}

#[test]
fn the_status_column_shows_placeholders_until_the_first_read() {
    let dir = tempfile::tempdir().unwrap();
    let brew = fake_brew(dir.path(), "list) echo wget ;;\n*) echo ok ;;");
    let mut app = app_in(dir.path(), Some(brew));
    let ctx = app.ctx.clone();
    assert!(!app.loading_installed && !app.installed_known);
    app.refresh_installed();
    assert!(app.loading_installed);
    frame(&ctx, &mut app);
    pump(&mut app, |a| a.installed_known);
    assert!(!app.loading_installed);
    frame(&ctx, &mut app);

    // A read that fails ends the loading too, and the marks stay "unknown" rather than "not installed".
    let dir2 = tempfile::tempdir().unwrap();
    let brew = fake_brew(dir2.path(), "list) echo boom >&2; exit 1 ;;\n*) echo ok ;;");
    let mut failing = app_in(dir2.path(), Some(brew));
    failing.refresh_installed();
    pump(&mut failing, |a| a.installed_error.is_some());
    assert!(!failing.loading_installed && !failing.installed_known);
}

#[test]
fn command_1_2_3_switch_tabs_and_command_r_reads_what_is_installed() {
    let dir = tempfile::tempdir().unwrap();
    let brew = fake_brew(dir.path(), "*) echo ok ;;");
    let mut app = app_in(dir.path(), Some(brew));
    let ctx = app.ctx.clone();
    frame(&ctx, &mut app);
    key_frame(&ctx, &mut app, egui::Key::Num2, egui::Modifiers::COMMAND, None);
    assert_eq!(app.tab, Tab::Skills);
    key_frame(&ctx, &mut app, egui::Key::Num3, egui::Modifiers::COMMAND, None);
    assert_eq!(app.tab, Tab::Mcp);
    key_frame(&ctx, &mut app, egui::Key::Num1, egui::Modifiers::COMMAND, None);
    assert_eq!(app.tab, Tab::Packages);
    assert!(!app.loading_installed);
    key_frame(&ctx, &mut app, egui::Key::R, egui::Modifiers::COMMAND, None);
    assert!(app.loading_installed, "Cmd+R starts reading brew list");
    pump(&mut app, |a| a.installed_known);
}

// ───────────────────────── the usage guide in the Help window ─────────────────────────

#[test]
fn every_section_of_the_guide_draws_in_both_themes_and_at_small_sizes() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    let ctx = app.ctx.clone();
    crate::gui::theme::apply(&ctx);
    app.show_help = true;
    let count = crate::guide::sections().len();
    assert!(count >= 6);
    for theme in [egui::Theme::Dark, egui::Theme::Light] {
        ctx.set_theme(theme);
        for section in 0..count {
            app.help_section = section;
            frame_at(&ctx, &mut app, 1180.0, 720.0);
            frame_at(&ctx, &mut app, 700.0, 520.0);
            assert!(app.show_help && app.help_section == section);
        }
    }
}

#[test]
fn a_section_index_out_of_range_is_clamped_instead_of_panicking() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    let ctx = app.ctx.clone();
    app.show_help = true;
    app.help_section = 999;
    frame(&ctx, &mut app);
    assert_eq!(app.help_section, crate::guide::sections().len() - 1);
}

#[test]
fn f1_opens_the_guide() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    let ctx = app.ctx.clone();
    assert!(!app.show_help);
    key_frame(&ctx, &mut app, egui::Key::F1, egui::Modifiers::NONE, None);
    assert!(app.show_help);
}

// ───────────────────────── a worker that panics ─────────────────────────

#[test]
fn a_worker_that_panics_clears_what_it_had_marked_as_in_progress() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    let fail = |app: &BrewcatApp, job: Job| app.notifier().spawn(job, |_| panic!("boom"));

    app.skills.scanning = true;
    fail(&app, Job::Scan);
    pump(&mut app, |a| !a.skills.scanning);
    assert!(app.log_text().contains("✗ Internal error while scanning for skills: boom"), "{}", app.log_text());

    app.skills.busy = true;
    app.skills.jobs.push_back(crate::gui::msg::SkillJob {
        folder: "a".into(),
        dest: "b".into(),
        replace_ok: false,
        source: String::new(),
        commit: String::new(),
    });
    fail(&app, Job::SkillCopy);
    pump(&mut app, |a| !a.skills.busy);
    assert!(app.skills.jobs.is_empty(), "the rest of the queue is dropped");

    app.skills.busy = true;
    fail(&app, Job::SkillCheck);
    pump(&mut app, |a| !a.skills.busy);

    app.planning = true;
    app.set_status("Checking what will change…");
    fail(&app, Job::Plan);
    pump(&mut app, |a| !a.planning);
    assert!(app.status.is_empty());

    app.busy = true;
    fail(&app, Job::Batch);
    pump(&mut app, |a| !a.busy);

    app.loading_installed = true;
    fail(&app, Job::ReadInstalled);
    pump(&mut app, |a| !a.loading_installed);
    assert!(app.installed_error.as_deref().is_some_and(|e| e.contains("internal error while reading the installed list")));

    fail(&app, Job::About);
    pump(&mut app, |a| a.about_os == "unknown");
    assert!(app.toast.as_ref().is_some_and(|t| !t.ok), "the failure is also shown, not only logged");
}

#[test]
fn a_worker_that_finishes_normally_reports_nothing_extra() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    app.notifier().spawn(Job::Diagnostics, |n| n.log(Tag::Info, "all good\n"));
    pump(&mut app, |a| a.log_text().contains("all good"));
    std::thread::sleep(Duration::from_millis(50));
    app.drain();
    assert!(!app.log_text().contains("Internal error"));
}

// ───────────────────────── the second round of fixes ─────────────────────────
fn scan_of(spec: &str, commit: &str, folder: &Path) -> ScanOk {
    ScanOk {
        spec: spec.into(),
        tmp: None,
        commit: commit.into(),
        remote: false,
        skills: vec![FoundSkill { folder: folder.to_path_buf(), name: "alpha".into(), desc: String::new() }],
    }
}

#[test]
fn skills_cannot_be_installed_while_a_scan_is_running() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    let a = skill(dir.path(), "alpha");
    app.skills.apply_scan(scan_of("x/y", "c1", &a), &app.home.clone());
    app.skills.select_all(true);
    app.skills.bar.on = [true, false, false];
    app.skills.scanning = true; // a second scan is on its way: it will replace the list and the source
    app.install_skills();
    assert!(app.dialogs.is_empty(), "nothing is asked, nothing is installed");
    app.skills.scanning = false;
    app.install_skills();
    assert_eq!(app.dialogs.len(), 1, "once the scan is over the question is asked");
}

#[test]
fn a_skill_is_recorded_with_the_source_that_was_confirmed() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    let a = skill(dir.path(), "alpha");
    app.skills.apply_scan(scan_of("x/y", "c1", &a), &app.home.clone());
    app.skills.select_all(true);
    app.skills.bar.on = [true, false, false];
    app.install_skills();
    assert!(front_text(&app).contains("Source: x/y @ c1"));
    // another scan lands while the question is open: it must not change what was confirmed
    app.skills.apply_scan(scan_of("other/repo", "c2", &a), &app.home.clone());
    app.answer_front(Answer::Yes);
    pump(&mut app, |a| !a.skills.busy && a.skills.jobs.is_empty() && a.home.join(".claude/skills/alpha").exists());
    let note = std::fs::read_to_string(app.home.join(".claude/skills/alpha/.brewcat-source.json")).unwrap();
    assert!(note.contains("\"x/y\"") && note.contains("\"c1\""), "{note}");
    assert!(!note.contains("other/repo") && !note.contains("c2"), "{note}");
}

#[test]
fn clearing_the_search_drops_what_homebrew_found_for_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), Some("/fake/brew".into()));
    app.model.search = "zzdocker".to_string();
    app.on_search_changed();
    app.handle(Msg::Search { query: "zzdocker".to_string(), found: vec![(Kind::Formula, "zzdocker-extra".to_string())] });
    assert!(app.model.rows.iter().any(|r| r.name == "zzdocker-extra"), "the result is listed");
    assert_eq!(app.model.count(crate::gui::state::SEARCH), Some(1));
    app.model.search.clear(); // what Esc does
    app.on_search_changed();
    assert!(app.model.extra.is_empty());
    assert!(!app.model.rows.iter().any(|r| r.name == "zzdocker-extra"), "it is gone from the rows too");
    assert_eq!(app.model.count(crate::gui::state::SEARCH), Some(0), "and from the counts");
    // one letter is not a search either
    app.model.search = "zzdocker".to_string();
    app.on_search_changed();
    app.handle(Msg::Search { query: "zzdocker".to_string(), found: vec![(Kind::Formula, "zzdocker-extra".to_string())] });
    app.model.search = "z".to_string();
    app.on_search_changed();
    assert!(!app.model.rows.iter().any(|r| r.name == "zzdocker-extra"));
}

#[test]
fn shortcuts_wait_while_a_question_is_open() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), None);
    let ctx = app.ctx.clone();
    app.info("Title", "A question");
    key_frame(&ctx, &mut app, egui::Key::Num2, egui::Modifiers::COMMAND, None);
    assert_eq!(app.tab, Tab::Packages, "the tab behind the question does not change");
    key_frame(&ctx, &mut app, egui::Key::F1, egui::Modifiers::NONE, None);
    assert!(!app.show_help, "the guide does not open behind the question");
    app.answer_front(Answer::Yes);
    key_frame(&ctx, &mut app, egui::Key::Num2, egui::Modifiers::COMMAND, None);
    assert_eq!(app.tab, Tab::Skills, "with nothing open the shortcut works again");
    key_frame(&ctx, &mut app, egui::Key::F1, egui::Modifiers::NONE, None);
    assert!(app.show_help);
}

#[test]
fn refresh_by_shortcut_does_not_start_a_second_read() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path(), Some("/fake/brew".into()));
    let ctx = app.ctx.clone();
    app.busy = true; // an install is running
    key_frame(&ctx, &mut app, egui::Key::R, egui::Modifiers::COMMAND, None);
    assert!(!app.loading_installed);
    app.busy = false;
    app.loading_installed = true; // a read is already going
    key_frame(&ctx, &mut app, egui::Key::R, egui::Modifiers::COMMAND, None);
    assert!(app.log_text().is_empty() && app.loading_installed);
    app.loading_installed = false;
    key_frame(&ctx, &mut app, egui::Key::R, egui::Modifiers::COMMAND, None);
    assert!(app.loading_installed, "free: the shortcut reads the list");
}

#[test]
fn an_install_answered_while_brew_is_busy_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let brew = fake_brew(dir.path(), "*) echo ok ;;");
    let mut app = app_in(dir.path(), Some(brew));
    app.busy = true; // another run is going
    app.run_brew(vec![v(&["install", "jq"])]);
    assert!(app.log_text().contains("still running something else"), "{}", app.log_text());
    let toast = app.toast.as_ref().expect("a message in the corner");
    assert!(!toast.ok);
    assert!(calls(dir.path()).is_empty(), "nothing was started");
}

#[test]
fn open_page_does_not_need_brew_nor_a_free_window() {
    // Opening a page is not a brew command: with brew missing, or an install running, the button still works.
    for (brew, busy) in [(None, false), (Some("/fake/brew".to_string()), true)] {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_in(dir.path(), brew);
        app.busy = busy;
        app.model.select_first();
        let mut pointer = Pointer::new();
        for _ in 0..4 {
            pointer.frame(&mut app, vec![]);
        }
        // the buttons of the details panel sit in this band; below it is "Export Brewfile", which opens a file dialog
        'scan: for y in (300..420).step_by(2) {
            for x in [900.0, 1000.0, 1100.0] {
                pointer.click(&mut app, x, y as f32);
                if !app.opened_urls.is_empty() {
                    break 'scan;
                }
            }
        }
        assert!(!app.opened_urls.is_empty(), "brew {:?}, busy {busy}: the button never opened the page", app.brew);
    }
}
