//! How a batch of brew commands went, how the window words it, and what closing the window does meanwhile.

use crate::brewenv;

use super::rows::brew_line;

/// What happened in one batch of brew commands. Fed with the arguments and exit code of every brew call,
/// including the package-by-package retries `install_with_retry` makes after a failed batch.
#[derive(Debug, Clone, Default)]
pub struct BatchResult {
    pub calls: Vec<(Vec<String>, i32)>,
}

impl BatchResult {
    pub fn record(&mut self, args: &[String], code: i32) {
        self.calls.push((args.to_vec(), code));
    }

    fn is_install(args: &[String]) -> bool {
        args.first().is_some_and(|a| a == "install")
    }

    /// Packages installed by a call that exited 0.
    pub fn succeeded(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for (args, code) in &self.calls {
            if *code == 0 && Self::is_install(args) {
                for n in brewenv::package_names(args) {
                    if !out.iter().any(|o| o == n) {
                        out.push(n.to_string());
                    }
                }
            }
        }
        out
    }

    /// A package failed when a single-package install exited non-zero (a failed batch of several is retried package
    /// by package, so the culprits show up as single-package calls).
    fn failed_with_flags(&self) -> Vec<(String, Vec<String>)> {
        let done = self.succeeded();
        let mut out: Vec<(String, Vec<String>)> = Vec::new();
        for (args, code) in &self.calls {
            let names = brewenv::package_names(args);
            if *code != 0
                && Self::is_install(args)
                && names.len() == 1
                && !done.iter().any(|d| d == names[0])
                && !out.iter().any(|(n, _)| n == names[0])
            {
                out.push((names[0].to_string(), brewenv::flags(args).into_iter().map(String::from).collect()));
            }
        }
        out
    }

    pub fn failed_installs(&self) -> Vec<String> {
        self.failed_with_flags().into_iter().map(|(n, _)| n).collect()
    }

    /// Failed commands that are not package installs (e.g. `brew update`); they are reported, not retried.
    pub fn failed_other(&self) -> Vec<String> {
        self.calls
            .iter()
            .filter(|(args, code)| *code != 0 && !args.is_empty() && !Self::is_install(args))
            .map(|(args, _)| brew_line(args))
            .collect()
    }

    /// Install commands for ONLY the failed packages, grouped by flags (so casks stay casks).
    pub fn retry_commands(&self) -> Vec<Vec<String>> {
        let mut groups: Vec<(Vec<String>, Vec<String>)> = Vec::new();
        for (name, flags) in self.failed_with_flags() {
            match groups.iter_mut().find(|(f, _)| *f == flags) {
                Some((_, names)) => names.push(name),
                None => groups.push((flags, vec![name])),
            }
        }
        groups.into_iter().map(|(flags, names)| ["install".to_string()].into_iter().chain(flags).chain(names).collect()).collect()
    }
}

/// How the window words the end of a batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    /// Shown in the status line (and, with a blank line before it, in the log).
    pub line: String,
    /// Written to the log.
    pub log: String,
    /// What the Retry failed button runs (nothing for a stopped batch: that is not a failure).
    pub failed_cmds: Vec<Vec<String>>,
}

fn plural(n: usize, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

/// Say how the batch went and what failed so it can be retried (stopped runs are not failures).
pub fn batch_summary(result: &BatchResult, cancelled: bool) -> Summary {
    if cancelled {
        return Summary { line: "Stopped.".to_string(), log: "\nStopped before finishing.\n".to_string(), failed_cmds: Vec::new() };
    }
    let (failed, other, ok) = (result.failed_installs(), result.failed_other(), result.succeeded());
    let mut failed_cmds = Vec::new();
    let line = if !failed.is_empty() || !other.is_empty() {
        failed_cmds = result.retry_commands();
        let mut bits = Vec::new();
        if !failed.is_empty() {
            bits.push(format!("{} failed: {}", plural(failed.len(), "package"), failed.join(", ")));
        }
        if !other.is_empty() {
            bits.push(format!("{} failed: {}", plural(other.len(), "command"), other.join(", ")));
        }
        if !ok.is_empty() {
            bits.push(format!("{} installed", ok.len()));
        }
        let mut line = format!("✗ {}", bits.join("; "));
        line.push_str(if failed.is_empty() {
            ". Use Copy log to report it."
        } else {
            ". Use Retry failed to try those again, or Copy log to report it."
        });
        line
    } else if !ok.is_empty() {
        format!("✓ {} installed successfully.", plural(ok.len(), "package"))
    } else {
        "✓ Done.".to_string()
    };
    Summary { log: format!("\n{line}\n"), line, failed_cmds }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseAction {
    Quit,
    /// An installation is running: ask first.
    Ask,
}

/// Closing the window must not leave a brew child running unnoticed in the background.
pub fn close_action(busy: bool) -> CloseAction {
    if busy { CloseAction::Ask } else { CloseAction::Quit }
}
