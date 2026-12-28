//! The window: the app state, what happens when a worker reports back and the install flows. The drawing is in the
//! modules below (the Skills and MCP tabs are in `tabs.rs`).

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use eframe::egui;

use crate::brewenv;
use crate::brewrunner::{BrewRunner, Tag};
use crate::catalog::Item;
use crate::gui::dialogs::{Answer, Dialog, Then};
use crate::gui::extras::{McpState, SkillPlan, SkillsState};
use crate::gui::msg::{Job, Msg, Notifier};
use crate::gui::state::{
    ALL, CloseAction, InstallOutcome, InstallRequest, Model, Obj, PROFILES, batch_summary, brew_line, claim_welcome, close_action,
    rosetta_flag, rosetta_present, rosetta_wanted, system,
};
use crate::gui::worker;
use crate::{doctor, launcher, logo, sys};

/// Computes the plan text for an install (the real one asks brew; tests swap it).
pub type PlanFn = Arc<dyn Fn(&str, &[Item]) -> String + Send + Sync>;

/// Lines kept in the log. Older ones are dropped, so a long session cannot grow the window's memory without end.
pub const MAX_LOG_LINES: usize = 20_000;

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
        let q = self.model.search.trim().to_string();
        if q.chars().count() < 2 || self.brew.is_none() {
            // what Homebrew found for the old text goes away before the rows are rebuilt, not after
            self.model.extra.clear();
            self.search_deadline = None;
            self.model.refresh();
            return;
        }
        self.model.refresh();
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
            // The plan or the question was answered while another run is going: say so, never drop it silently.
            self.log(Tag::Info, "brew is still running something else. Wait for it to end, then try again.\n");
            self.toast("brew is busy: nothing was started".to_string(), false);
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
                self.notifier().spawn(Job::SkillCopy, move |n| {
                    let (tag, line) = SkillsState::install_job(&job);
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
}

mod draw;
mod help;
mod packages;

pub use draw::search_id;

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
