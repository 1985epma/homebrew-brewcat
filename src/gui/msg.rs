//! The messages workers send to the window, the [`Notifier`] they send them with, and the plain data that travels
//! in them. This module depends on neither `worker` nor `extras`: both of them depend on it, so nothing here can
//! form a cycle with them.

use std::any::Any;
use std::panic::{self, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::mpsc::Sender;

use eframe::egui;

use crate::brewenv::Installed;
use crate::brewrunner::Tag;
use crate::catalog::Kind;
use crate::gui::state::BatchResult;

/// What a worker tells the window.
#[derive(Debug)]
pub enum Msg {
    Log(Tag, String),
    Installed(Installed),
    /// The installed list could not be read: the window keeps what it showed and says why.
    InstalledFailed(String),
    /// The install plan is ready (`text` is None when it could not be computed: ask the plain question).
    PlanReady {
        title: String,
        text: Option<String>,
        cmds: Vec<Vec<String>>,
        fallback: String,
    },
    Search {
        query: String,
        found: Vec<(Kind, String)>,
    },
    Desc {
        key: String,
        text: String,
    },
    AboutInfo {
        os: String,
        brew: String,
    },
    Diagnostics(String),
    BatchDone {
        result: BatchResult,
        cancelled: bool,
    },
    Scan(Result<ScanOk, String>),
    /// The skills to copy are vetted (symlinks leaving a folder are already left out and reported in `log`).
    SkillJobs {
        jobs: Vec<SkillJob>,
        log: Vec<(Tag, String)>,
    },
    /// One skill was copied (or failed): how it went.
    SkillInstalled(Tag, String),
    RosettaDone,
    /// A worker thread panicked: its "working…" flags would never be cleared, so the window does it.
    WorkerFailed {
        job: Job,
        why: String,
    },
}

/// What a worker thread was doing. When one panics, this tells the window which "working…" state to clear.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Job {
    ReadInstalled,
    Search,
    Describe,
    Plan,
    Batch,
    SkillCheck,
    SkillCopy,
    Scan,
    Rosetta,
    About,
    Diagnostics,
}

impl Job {
    /// For the log: "internal error while <this>".
    pub fn what(self) -> &'static str {
        match self {
            Job::ReadInstalled => "reading the installed list",
            Job::Search => "searching Homebrew",
            Job::Describe => "reading a description",
            Job::Plan => "planning the install",
            Job::Batch => "running brew",
            Job::SkillCheck => "checking skills",
            Job::SkillCopy => "copying a skill",
            Job::Scan => "scanning for skills",
            Job::Rosetta => "installing Rosetta 2",
            Job::About => "reading the system information",
            Job::Diagnostics => "building the diagnostics",
        }
    }
}

/// Sends messages to the window and wakes it up.
#[derive(Clone)]
pub struct Notifier {
    tx: Sender<Msg>,
    ctx: egui::Context,
}

impl Notifier {
    pub fn new(tx: Sender<Msg>, ctx: egui::Context) -> Notifier {
        Notifier { tx, ctx }
    }

    pub fn send(&self, msg: Msg) {
        let _ = self.tx.send(msg); // the window is gone: nobody to tell
        self.ctx.request_repaint();
    }

    pub fn log(&self, tag: Tag, text: impl Into<String>) {
        self.send(Msg::Log(tag, text.into()));
    }

    /// Run `work` on its own thread. If it panics the window is told with [`Msg::WorkerFailed`], so a flag it set
    /// ("scanning", "busy"…) is cleared instead of leaving a button disabled for the rest of the session.
    pub fn spawn(&self, job: Job, work: impl FnOnce(&Notifier) + Send + 'static) {
        let n = self.clone();
        std::thread::spawn(move || {
            if let Err(payload) = panic::catch_unwind(AssertUnwindSafe(|| work(&n))) {
                n.send(Msg::WorkerFailed { job, why: panic_text(payload.as_ref()) });
            }
        });
    }
}

fn panic_text(payload: &(dyn Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown error".to_string())
}

/// One skill found by a scan.
#[derive(Debug, Clone)]
pub struct FoundSkill {
    pub folder: PathBuf,
    pub name: String,
    pub desc: String,
}

/// The result of scanning a source for skills.
#[derive(Debug)]
pub struct ScanOk {
    pub spec: String,
    /// The temporary clone the skills live in (to delete when it is not needed any more).
    pub tmp: Option<PathBuf>,
    pub commit: String,
    /// True when the source was resolved as a GitHub (git) clone. A local folder that merely looks like `owner/repo`
    /// is not remote, so it is never treated as a trusted source.
    pub remote: bool,
    pub skills: Vec<FoundSkill>,
}

/// One copy of a skill into one tool's folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillJob {
    pub folder: PathBuf,
    pub dest: PathBuf,
    /// The user agreed to replace what is at `dest`.
    pub replace_ok: bool,
    /// Where the skill came from and at which commit, as the confirmation said (written to `.brewcat-source.json`).
    pub source: String,
    pub commit: String,
}
