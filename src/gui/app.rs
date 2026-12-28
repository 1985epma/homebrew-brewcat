//! The window: the app state, what happens when a worker reports back, the install flows and the drawing of
//! everything but the Skills and MCP tabs (those are in `tabs.rs`).

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Color32, Layout, RichText, Sense, TextStyle};
use egui_extras::{Column, TableBuilder};

use crate::brewenv;
use crate::brewrunner::{BrewRunner, Tag};
use crate::catalog::Item;
use crate::gui::dialogs::{self, Answer, Dialog, Then};
use crate::gui::extras::{McpState, SkillPlan, SkillsState};
use crate::gui::msg::{Job, Msg, Notifier};
use crate::gui::state::{
    ALL, CloseAction, Empty, InstallOutcome, InstallRequest, KITS, Model, Obj, PROFILES, PackagesLayout, Row, SEARCH, SortKey,
    StatusFilter, batch_summary, brew_line, claim_welcome, close_action, page_url, rosetta_flag, rosetta_present, rosetta_wanted, system,
};
use crate::gui::theme;
use crate::gui::worker;
use crate::guide;
use crate::help_text::VERSION;
use crate::{catalog, doctor, launcher, logo, sys};

/// Computes the plan text for an install (the real one asks brew; tests swap it).
pub type PlanFn = Arc<dyn Fn(&str, &[Item]) -> String + Send + Sync>;

/// Lines kept in the log. Older ones are dropped, so a long session cannot grow the window's memory without end.
pub const MAX_LOG_LINES: usize = 20_000;

/// What the right end of the top bar takes (status text, Help, ⋯), in points: the search box leaves this much free.
const TOP_BAR_RIGHT: f32 = 290.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Packages,
    Skills,
    Mcp,
}

/// How the app starts: everything that touches the machine is a parameter, so tests stay in a temporary folder.
pub struct Options {
    pub brew: Option<String>,
    pub home: PathBuf,
    pub cfg_dir: PathBuf,
    /// `BREWCAT_NO_WELCOME`.
    pub no_welcome: bool,
    /// Wait this long, then show the welcome and the Rosetta question. None: never (tests drive it by hand).
    pub startup_delay: Option<Duration>,
    /// Read `brew list` right away.
    pub refresh_on_start: bool,
    /// Make sure the app shows up in Launchpad (macOS, Homebrew installs only).
    pub ensure_bundle: bool,
}

impl Options {
    pub fn from_env() -> Options {
        Options {
            brew: brewenv::find_brew(),
            home: sys::home_dir(),
            cfg_dir: sys::config_dir(),
            no_welcome: std::env::var_os("BREWCAT_NO_WELCOME").is_some_and(|v| !v.is_empty()),
            startup_delay: Some(Duration::from_millis(1500)),
            refresh_on_start: true,
            ensure_bundle: true,
        }
    }
}

fn default_plan_fn() -> PlanFn {
    Arc::new(|brew, items| {
        let refs: Vec<&Item> = items.iter().collect();
        crate::plan::format_plan(&crate::plan::build_plan(brew, &refs, Duration::from_secs(60)))
    })
}

/// A short message that fades after a few seconds (the end of a batch).
#[derive(Debug, Clone)]
pub struct Toast {
    pub text: String,
    pub ok: bool,
    pub until: Instant,
}

/// What the "⋯" menu of a table row can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowAction {
    Install,
    Uninstall,
    ToggleList,
    CopyCommand,
    OpenPage,
}

pub struct BrewcatApp {
    pub ctx: egui::Context,
    pub tx: mpsc::Sender<Msg>,
    pub rx: Receiver<Msg>,
    pub home: PathBuf,
    pub cfg_dir: PathBuf,
    pub brew: Option<String>,
    pub model: Model,
    pub busy: bool,
    /// True while the install plan is being computed.
    pub planning: bool,
    pub runner: Arc<BrewRunner>,
    /// The install commands for the packages that failed in the last batch (what Retry failed runs).
    pub failed_cmds: Vec<Vec<String>>,
    pub status: String,
    pub log_lines: Vec<(Tag, String)>,
    pub dialogs: VecDeque<Dialog>,
    pub tab: Tab,
    pub show_help: bool,
    /// The section of the guide shown in the Help window.
    pub help_section: usize,
    pub show_about: bool,
    /// The log panel is open. It starts closed and opens by itself when brew runs.
    pub log_open: bool,
    /// Why the installed list could not be read (shown as a banner until it can).
    pub installed_error: Option<String>,
    /// `brew list` is being read.
    pub loading_installed: bool,
    /// `brew list` was read at least once (before that the status column shows placeholders).
    pub installed_known: bool,
    pub toast: Option<Toast>,
    pub about_os: String,
    pub about_brew: String,
    pub skills: SkillsState,
    pub mcp: McpState,
    pub search_deadline: Option<Instant>,
    pub startup_at: Option<Instant>,
    pub plan_fn: PlanFn,
    pub no_welcome: bool,
    pub quit_confirmed: bool,
    /// The last text put on the clipboard (so tests can see it).
    pub last_copied: Option<String>,
    pub logo_tex: Option<egui::TextureHandle>,
    pub opened_urls: Vec<String>,
}

impl BrewcatApp {
    pub fn new(ctx: egui::Context, opts: Options) -> BrewcatApp {
        let (tx, rx) = mpsc::channel();
        if opts.ensure_bundle {
            launcher::ensure_app_bundle();
        }
        let size = 72;
        let image = egui::ColorImage::from_rgba_unmultiplied([size, size], &logo::rasterize(size, 3));
        let logo_tex = Some(ctx.load_texture("brewcat-logo", image, egui::TextureOptions::LINEAR));
        let mut app = BrewcatApp {
            ctx,
            tx,
            rx,
            home: opts.home,
            cfg_dir: opts.cfg_dir,
            brew: opts.brew,
            model: Model::new(system()),
            busy: false,
            planning: false,
            runner: Arc::new(BrewRunner::default()),
            failed_cmds: Vec::new(),
            status: String::new(),
            log_lines: Vec::new(),
            dialogs: VecDeque::new(),
            tab: Tab::Packages,
            show_help: false,
            help_section: 0,
            show_about: false,
            log_open: false,
            installed_error: None,
            loading_installed: false,
            installed_known: false,
            toast: None,
            about_os: "checking…".to_string(),
            about_brew: "checking…".to_string(),
            skills: SkillsState::new(),
            mcp: McpState::new(),
            search_deadline: None,
            startup_at: opts.startup_delay.map(|d| Instant::now() + d),
            plan_fn: default_plan_fn(),
            no_welcome: opts.no_welcome,
            quit_confirmed: false,
            last_copied: None,
            logo_tex,
            opened_urls: Vec::new(),
        };
        app.mcp.refresh_marks(&app.home.clone());
        if opts.refresh_on_start {
            app.refresh_installed();
        }
        app
    }

    pub fn notifier(&self) -> Notifier {
        Notifier::new(self.tx.clone(), self.ctx.clone())
    }

    // ───────────────────────── log, status, clipboard ─────────────────────────
    pub fn log(&mut self, tag: Tag, text: &str) {
        for line in text.split_inclusive('\n') {
            self.log_lines.push((tag, line.trim_end_matches('\n').to_string()));
        }
        // a long session (or a huge brew output) must not grow the window's memory without end: keep the newest lines
        if self.log_lines.len() > MAX_LOG_LINES {
            self.log_lines.drain(..self.log_lines.len() - MAX_LOG_LINES);
        }
    }

    /// The log as plain text, one line per entry (what "Copy log" puts on the clipboard).
    pub fn log_text(&self) -> String {
        self.log_lines.iter().fold(String::new(), |mut text, (_, line)| {
            text.push_str(line);
            text.push('\n');
            text
        })
    }

    pub fn set_status(&mut self, text: impl Into<String>) {
        self.status = text.into();
    }

    /// Show a message in the corner for a few seconds (longer for a failure, which needs reading).
    pub fn toast(&mut self, text: String, ok: bool) {
        let secs = if ok { 4 } else { 10 };
        self.toast = Some(Toast { text, ok, until: Instant::now() + Duration::from_secs(secs) });
    }

    pub fn copy(&mut self, text: String) {
        self.ctx.copy_text(text.clone());
        self.last_copied = Some(text);
    }

    pub fn copy_log(&mut self) {
        let text = self.log_text();
        self.copy(text);
        self.set_status("Log copied to clipboard.");
    }

    pub fn open_url(&mut self, url: String) {
        self.ctx.open_url(egui::OpenUrl::new_tab(url.clone()));
        self.opened_urls.push(url);
    }

    pub fn push_dialog(&mut self, dialog: Dialog) {
        self.dialogs.push_back(dialog);
        self.ctx.request_repaint();
    }

    pub fn info(&mut self, title: &str, text: &str) {
        self.push_dialog(Dialog::Info { title: title.to_string(), text: text.to_string() });
    }

    pub fn error(&mut self, title: &str, text: &str) {
        self.push_dialog(Dialog::Error { title: title.to_string(), text: text.to_string() });
    }

    // ───────────────────────── messages from workers ─────────────────────────
    /// Handle every message the workers have sent so far. Returns how many there were.
    pub fn drain(&mut self) -> usize {
        let mut n = 0;
        while let Ok(msg) = self.rx.try_recv() {
            n += 1;
            self.handle(msg);
        }
        n
    }

    pub fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Log(tag, text) => self.log(tag, &text),
            Msg::Installed(installed) => {
                self.installed_error = None;
                self.loading_installed = false;
                self.installed_known = true;
                self.model.set_installed(installed);
            }
            Msg::InstalledFailed(why) => {
                self.installed_error = Some(why.clone());
                self.loading_installed = false;
                // keep the list already shown: an unreadable list must not turn every package into "not installed"
                self.log(Tag::Err, &format!("Warning: {why}. Installed marks may be out of date.\n"));
                self.set_status(format!("⚠ {why}"));
            }
            Msg::PlanReady { title, text, cmds, fallback } => {
                self.planning = false;
                self.set_status("");
                self.ask_and_run(&title, text, cmds, &fallback);
            }
            Msg::Search { query, found } => {
                self.model.set_extra(&query, &found);
            }
            Msg::Desc { key, text } => {
                self.model.extra_desc.insert(key, text);
            }
            Msg::AboutInfo { os, brew } => {
                self.about_os = os;
                self.about_brew = brew;
            }
            Msg::Diagnostics(report) => {
                self.copy(report);
                self.info("Diagnostics", "Copied. Paste it in your issue.");
            }
            Msg::BatchDone { result, cancelled } => {
                let summary = batch_summary(&result, cancelled);
                self.failed_cmds = summary.failed_cmds;
                self.log(Tag::Info, &summary.log);
                let ok = !summary.line.starts_with('✗');
                self.toast(summary.line.clone(), ok);
                self.set_status(summary.line);
                self.finish();
            }
            Msg::Scan(result) => {
                self.skills.scanning = false;
                match result {
                    Ok(ok) => {
                        let n = self.skills.apply_scan(ok, &self.home.clone());
                        self.log(Tag::Info, &format!("Found {n} skill(s).\n"));
                    }
                    Err(e) => self.log(Tag::Err, &format!("Scan failed: {e}\n")),
                }
            }
            Msg::SkillJobs { jobs, log } => {
                self.skills.busy = false;
                for (tag, line) in log {
                    self.log(tag, &line);
                }
                self.skills.jobs = jobs.into();
                self.pump_skill_jobs();
            }
            Msg::SkillInstalled(tag, line) => {
                self.skills.busy = false;
                self.log(tag, &line);
                self.pump_skill_jobs();
            }
            Msg::RosettaDone => self.finish(),
            Msg::WorkerFailed { job, why } => self.worker_failed(job, &why),
        }
    }

    /// A worker thread panicked. Say so, and clear what it had marked as "in progress": its normal reply, the one
    /// that clears those flags, will never come.
    fn worker_failed(&mut self, job: Job, why: &str) {
        let what = job.what();
        self.log(Tag::Err, &format!("✗ Internal error while {what}: {why}\n"));
        self.toast(format!("Internal error while {what}"), false);
        match job {
            Job::ReadInstalled => self.handle(Msg::InstalledFailed(format!("internal error while {what}"))),
            Job::Plan => {
                self.planning = false;
                self.set_status("");
            }
            Job::Batch | Job::Rosetta => self.finish(),
            Job::Scan => self.skills.scanning = false,
            Job::SkillCheck | Job::SkillCopy => {
                self.skills.busy = false;
                self.skills.jobs.clear(); // the rest of the queue is not trusted after a failure
                self.set_status("");
                self.skills.refresh_marks(&self.home.clone());
            }
            Job::About => {
                self.about_os = "unknown".to_string();
                self.about_brew = "unknown".to_string();
            }
            Job::Search | Job::Describe | Job::Diagnostics => {}
        }
    }

    /// A batch (or Rosetta install) ended: the window is free again and the installed list is read again.
    fn finish(&mut self) {
        self.busy = false;
        self.refresh_installed();
    }

    // ───────────────────────── what is installed, search, descriptions ─────────────────────────
    pub fn refresh_installed(&mut self) {
        let Some(brew) = self.brew.clone() else {
            self.model.refresh();
            return;
        };
        self.loading_installed = true;
        self.notifier().spawn(Job::ReadInstalled, move |n| {
            n.send(match brewenv::read_installed(&brew) {
                Ok(installed) => Msg::Installed(installed),
                Err(why) => Msg::InstalledFailed(why.to_string()),
            })
        });
    }

    /// The profile or platform changed: refill the category list (keeping the category when it still exists).
    pub fn on_profile(&mut self) {
        if !self.model.category_entries().contains(&self.model.category) {
            self.model.category = ALL.to_string();
        }
        self.model.refresh();
    }

    pub fn on_category(&mut self, category: String) {
        self.model.category = category;
        self.model.refresh();
    }

    /// The search box changed: filter now, and ask all of Homebrew a moment later.
    pub fn on_search_changed(&mut self) {
        self.model.refresh();
        let q = self.model.search.trim().to_string();
        if q.chars().count() < 2 || self.brew.is_none() {
            self.model.extra.clear();
            self.search_deadline = None;
            return;
        }
        self.search_deadline = Some(Instant::now() + Duration::from_millis(400));
        self.ctx.request_repaint_after(Duration::from_millis(420));
    }

    fn start_remote_search(&mut self) {
        let (Some(brew), q) = (self.brew.clone(), self.model.search.trim().to_string()) else { return };
        self.notifier().spawn(Job::Search, move |n| {
            let found = worker::remote_search(&brew, &q);
            n.send(Msg::Search { query: q, found });
        });
    }

    /// Fetch the description of the selected package when it comes from `brew search` and is not known yet.
    pub fn ensure_desc(&mut self) {
        let Some(Obj::Item(item)) = self.model.selected_obj().cloned() else { return };
        if !self.model.needs_desc(&item) {
            return;
        }
        self.model.extra_desc.insert(item.key(), String::new()); // asked once
        let Some(brew) = self.brew.clone() else { return };
        self.notifier().spawn(Job::Describe, move |n| n.send(Msg::Desc { key: item.key(), text: worker::fetch_desc(&brew, &item) }));
    }

    // ───────────────────────── installing ─────────────────────────
    pub fn install_selected(&mut self) {
        let Some(obj) = self.model.selected_obj().cloned() else { return };
        match self.model.install_selected(&obj) {
            InstallOutcome::Confirm(req) => self.confirm_install(req),
            InstallOutcome::Nothing(msg) => self.log(Tag::Info, msg),
        }
    }

    pub fn install_cart(&mut self) {
        match self.model.install_cart() {
            Some(req) => self.confirm_install(req),
            None => self.info("My list", "Nothing to install in the list."),
        }
    }

    /// Run again only the packages that failed, through the usual confirmation.
    pub fn retry_failed(&mut self) {
        if self.busy || self.planning || self.failed_cmds.is_empty() {
            return;
        }
        let cmds = self.failed_cmds.clone();
        let lines: Vec<String> = cmds.iter().map(|c| brew_line(c)).collect();
        let req = InstallRequest {
            title: "Retry failed installs".to_string(),
            items: self.model.items_for(&cmds),
            cmds,
            fallback: format!("Run the following?\n\n{}", lines.join("\n")),
        };
        self.confirm_install(req);
    }

    pub fn uninstall_selected(&mut self) {
        if let Some(Obj::Item(item)) = self.model.selected_obj().cloned() {
            let mut cmd = vec!["uninstall".to_string()];
            if item.kind == crate::catalog::Kind::Cask {
                cmd.push("--cask".to_string());
            }
            cmd.push(item.name.clone());
            self.push_dialog(Dialog::Confirm {
                title: "Uninstall".to_string(),
                text: format!("Uninstall {}?", item.name),
                then: Then::RunBrew(vec![cmd]),
            });
        }
    }

    /// Always ask before installing. The plan (what will change) is computed off the window's thread so it stays
    /// responsive; if it cannot be computed the plain question is used instead, so a plan problem never blocks an
    /// install.
    pub fn confirm_install(&mut self, req: InstallRequest) {
        if self.planning {
            return;
        }
        let InstallRequest { title, items, cmds, fallback } = req;
        let Some(brew) = self.brew.clone().filter(|_| !items.is_empty()) else {
            self.ask_and_run(&title, None, cmds, &fallback);
            return;
        };
        self.planning = true;
        self.set_status("Checking what will change…");
        let plan_fn = self.plan_fn.clone();
        self.notifier().spawn(Job::Plan, move |n| {
            // a plan that panics only loses its preview: the plain question is asked instead
            let text = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| plan_fn(&brew, &items))).ok();
            n.send(Msg::PlanReady { title, text, cmds, fallback });
        });
    }

    fn ask_and_run(&mut self, title: &str, plan_text: Option<String>, cmds: Vec<Vec<String>>, fallback: &str) {
        match plan_text {
            Some(text) => {
                let lines: Vec<String> = cmds.iter().map(|c| brew_line(c)).collect();
                self.push_dialog(Dialog::Plan {
                    title: title.to_string(),
                    text: format!("{text}\n\nWill run:\n{}", lines.join("\n")),
                    cmds,
                });
            }
            None => self.push_dialog(Dialog::Confirm { title: title.to_string(), text: fallback.to_string(), then: Then::RunBrew(cmds) }),
        }
    }

    /// Run brew commands one after the other in a worker thread. Package failures are retried one by one.
    pub fn run_brew(&mut self, cmds: Vec<Vec<String>>) {
        let Some(brew) = self.brew.clone() else {
            self.error("Homebrew", "brew not found. Install it from https://brew.sh");
            return;
        };
        if self.busy {
            return;
        }
        self.busy = true;
        self.log_open = true;
        self.failed_cmds.clear();
        self.set_status("Running brew…");
        self.runner.reset();
        let (runner, cfg) = (self.runner.clone(), self.cfg_dir.clone());
        self.notifier().spawn(Job::Batch, move |n| {
            let (result, cancelled) = worker::run_batch(&runner, &brew, &cfg, &cmds, n);
            n.send(Msg::BatchDone { result, cancelled });
        });
    }

    // ───────────────────────── dialogs ─────────────────────────
    /// Answer the dialog at the front of the queue.
    pub fn answer_front(&mut self, answer: Answer) {
        let Some(dialog) = self.dialogs.pop_front() else { return };
        self.answered(dialog, answer);
    }

    pub fn answered(&mut self, dialog: Dialog, answer: Answer) {
        let yes = answer == Answer::Yes;
        match dialog {
            Dialog::Welcome { .. } => {
                if let Answer::Start(Some(label)) = answer {
                    self.show_starter_kits(&label);
                }
            }
            Dialog::Plan { cmds, .. } => {
                if yes {
                    self.run_brew(cmds);
                }
            }
            Dialog::Confirm { then, .. } => self.confirmed(then, yes),
            Dialog::Info { .. } | Dialog::Error { .. } => {}
        }
    }

    fn confirmed(&mut self, then: Then, yes: bool) {
        match then {
            Then::RunBrew(cmds) if yes => self.run_brew(cmds),
            Then::Quit if yes => {
                self.quit_confirmed = true;
                self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Then::InstallRosetta => {
                if yes {
                    self.install_rosetta();
                } else {
                    let _ =
                        std::fs::create_dir_all(&self.cfg_dir).and_then(|()| std::fs::File::create(rosetta_flag(&self.cfg_dir)).map(drop));
                    self.log(Tag::Info, "Rosetta 2 skipped. Install later with: softwareupdate --install-rosetta --agree-to-license\n");
                }
            }
            Then::Skills(plan) if yes => self.start_skill_install(&plan),
            Then::Replace(_) => {
                if yes {
                    if let Some(job) = self.skills.jobs.front_mut() {
                        job.replace_ok = true;
                    }
                } else {
                    self.skills.jobs.pop_front();
                }
                self.pump_skill_jobs();
            }
            Then::Mcp(plan) if yes => {
                for (tag, line) in plan.execute(&self.home) {
                    self.log(tag, &line);
                }
                self.mcp.refresh_marks(&self.home.clone());
            }
            _ => {}
        }
    }

    /// Vet the chosen skills (a walk over every folder) on a worker, then queue the copies.
    fn start_skill_install(&mut self, plan: &SkillPlan) {
        if self.skills.busy {
            return;
        }
        self.skills.busy = true;
        self.set_status("Checking skills…");
        let (plan, home) = (plan.clone(), self.home.clone());
        self.notifier().spawn(Job::SkillCheck, move |n| {
            let (jobs, log) = SkillsState::build_jobs(&plan, &home);
            n.send(Msg::SkillJobs { jobs, log });
        });
    }

    /// Install skills until one needs an answer (its folder exists), then wait for it. Each copy runs on a worker
    /// and calls this again when it is done, so a big skill never freezes the window.
    pub fn pump_skill_jobs(&mut self) {
        use crate::gui::extras::JobStep;
        if self.skills.busy {
            return; // a worker will call this again
        }
        match self.skills.next_step() {
            JobStep::Done => self.set_status(""),
            JobStep::AskReplace(dest) => {
                let text = format!("{}\nalready exists. Replace it?", dest.display());
                self.push_dialog(Dialog::Confirm { title: "Overwrite".to_string(), text, then: Then::Replace(dest) });
            }
            JobStep::Install(job) => {
                self.skills.jobs.pop_front();
                self.skills.busy = true;
                self.set_status("Installing skills…");
                let (source, commit) = (self.skills.scanned_spec.clone(), self.skills.scanned_commit.clone());
                self.notifier().spawn(Job::SkillCopy, move |n| {
                    let (tag, line) = SkillsState::install_job(&job, &source, &commit);
                    n.send(Msg::SkillInstalled(tag, line));
                });
                return; // the marks are refreshed when it reports back
            }
        }
        self.skills.refresh_marks(&self.home.clone());
    }

    // ───────────────────────── first run ─────────────────────────
    /// One dialog at a time: the welcome (first launch only), then the Rosetta question.
    pub fn startup_dialogs(&mut self) {
        self.maybe_welcome();
        self.check_rosetta(brewenv::apple_silicon(), rosetta_present());
    }

    /// Show the welcome on the very first launch only. It never installs anything. Returns true if shown.
    pub fn maybe_welcome(&mut self) -> bool {
        let show = claim_welcome(&self.cfg_dir, self.no_welcome);
        if show {
            self.push_dialog(Dialog::Welcome { selected: PROFILES.iter().position(|(l, _)| *l == "Dev").unwrap_or(0) });
        }
        show
    }

    /// Set the profile, switch to the Kits view and select the first kit. Does not install anything.
    pub fn show_starter_kits(&mut self, profile_label: &str) {
        self.model.show_starter_kits(profile_label);
        self.tab = Tab::Packages;
    }

    /// Many casks are Intel-only; without Rosetta 2 macOS shows an install prompt/error.
    pub fn check_rosetta(&mut self, silicon: bool, present: bool) {
        if rosetta_wanted(&self.cfg_dir, silicon, present) {
            self.push_dialog(Dialog::Confirm {
                title: "Install Rosetta 2?".to_string(),
                text: "Rosetta 2 is not installed on this Apple Silicon Mac.\n\nMany apps (especially casks) are Intel-only and need it, otherwise macOS shows an error asking to install it.\n\nInstall Rosetta 2 now? macOS will ask for your administrator password.".to_string(),
                then: Then::InstallRosetta,
            });
        }
    }

    pub fn install_rosetta(&mut self) {
        self.log(Tag::Cmd, "\n$ softwareupdate --install-rosetta --agree-to-license  (administrator)\n");
        self.busy = true;
        self.log_open = true;
        self.notifier().spawn(Job::Rosetta, worker::install_rosetta);
    }

    // ───────────────────────── help, about, diagnostics ─────────────────────────
    pub fn open_about(&mut self) {
        self.show_about = true;
        self.about_os = "checking…".to_string();
        self.about_brew = "checking…".to_string();
        let brew = self.brew.clone();
        self.notifier()
            .spawn(Job::About, move |n| n.send(Msg::AboutInfo { os: sys::os_description(), brew: worker::brew_version(brew.as_deref()) }));
    }

    pub fn copy_diagnostics(&mut self) {
        self.notifier().spawn(Job::Diagnostics, move |n| n.send(Msg::Diagnostics(doctor::diagnostic_report())));
    }

    // ───────────────────────── frame ─────────────────────────
    /// Called before each frame: handle what workers sent, the timers and a request to close the window.
    pub fn tick(&mut self, ctx: &egui::Context) {
        self.drain();
        let now = Instant::now();
        if let Some(at) = self.startup_at {
            if now >= at {
                self.startup_at = None;
                self.startup_dialogs();
            } else {
                ctx.request_repaint_after(at - now);
            }
        }
        if let Some(at) = self.search_deadline {
            if now >= at {
                self.search_deadline = None;
                self.start_remote_search();
            } else {
                ctx.request_repaint_after(at - now);
            }
        }
        if self.on_close_requested(ctx.input(|i| i.viewport().close_requested())) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
    }

    /// The user asked to close the window. Returns true when the close must be cancelled because an installation is
    /// still running: the question "Quit and stop it?" is asked instead.
    pub fn on_close_requested(&mut self, requested: bool) -> bool {
        if !requested || self.quit_confirmed || close_action(self.busy) != CloseAction::Ask {
            return false;
        }
        let asked = self.dialogs.iter().any(|d| matches!(d, Dialog::Confirm { then: Then::Quit, .. }));
        if !asked {
            self.push_dialog(Dialog::Confirm {
                title: "Quit brewcat".to_string(),
                text: "An installation is still running. Quit and stop it?".to_string(),
                then: Then::Quit,
            });
        }
        true
    }

    /// The window is closing: stop the brew child and delete the temporary skill clone.
    pub fn shutdown(&mut self) {
        self.runner.terminate();
        self.skills.cleanup_tmp();
    }

    // ───────────────────────── drawing ─────────────────────────
    pub fn draw(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.key_pressed(egui::Key::F1)) {
            self.show_help = true;
        }
        self.search_shortcuts(&ctx);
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
        if refresh {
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

    // ───────────────────────── Packages tab ─────────────────────────
    fn packages_tab(&mut self, ui: &mut egui::Ui) {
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

    // ───────────────────────── Help and About windows ─────────────────────────
    fn windows(&mut self, ctx: &egui::Context) {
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

/// The id of the search box (the shortcuts focus it from outside the top bar).
pub fn search_id() -> egui::Id {
    egui::Id::unique("brewcat-search")
}

/// A category of the list: its name and, to the right, how many entries it has.
fn category_row(ui: &mut egui::Ui, name: &str, count: Option<usize>, selected: bool, p: theme::Palette) -> egui::Response {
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

impl eframe::App for BrewcatApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.tick(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }

    fn on_exit(&mut self) {
        self.shutdown();
    }
}
