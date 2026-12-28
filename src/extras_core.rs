//! The logic behind the Skills and MCP tabs. No GUI types, so it is testable and usable on a box without a display.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink};
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

use regex::Regex;
use serde_json::{Map, Value, json};

use crate::sys;

/// (id, label) of the tools skills and MCP servers can be installed into.
pub const TARGETS: [(&str, &str); 3] = [("claude", "Claude"), ("kiro", "Kiro"), ("vscode", "VS Code")];
pub const SKILL_PRESETS: [&str; 1] = ["anthropics/skills"];
pub const TRUSTED_SOURCES: [&str; 1] = ["anthropics/skills"];
const SCRIPT_EXTS: [&str; 11] = ["sh", "bash", "zsh", "py", "js", "mjs", "ts", "rb", "pl", "ps1", "command"];
const SKIP_DIRS: [&str; 3] = [".git", "node_modules", "__pycache__"];

pub struct McpPreset {
    pub name: &'static str,
    pub command: &'static str,
    pub args: &'static str,
    pub desc: &'static str,
    pub env: &'static str,
}

const fn preset(name: &'static str, command: &'static str, args: &'static str, desc: &'static str) -> McpPreset {
    McpPreset { name, command, args, desc, env: "" }
}

pub const MCP_PRESETS: [McpPreset; 8] = [
    preset(
        "filesystem",
        "npx",
        "-y @modelcontextprotocol/server-filesystem /path/to/allow",
        "Read/write files in the directories you allow",
    ),
    preset("memory", "npx", "-y @modelcontextprotocol/server-memory", "Persistent knowledge-graph memory"),
    preset("sequential-thinking", "npx", "-y @modelcontextprotocol/server-sequential-thinking", "Step-by-step reasoning tool"),
    preset("context7", "npx", "-y @upstash/context7-mcp", "Up-to-date library docs in your prompts"),
    preset("playwright", "npx", "@playwright/mcp@latest", "Browser automation with Playwright"),
    preset("fetch", "uvx", "mcp-server-fetch", "Fetch web pages and convert them to Markdown"),
    preset("git", "uvx", "mcp-server-git", "Read and manipulate git repositories"),
    preset("time", "uvx", "mcp-server-time", "Current time and timezone conversion"),
];

/// A problem to show to the user, already worded as a sentence.
#[derive(Debug)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error(e.to_string())
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

fn err<T>(msg: impl Into<String>) -> Result<T> {
    Err(Error(msg.into()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    User,
    Project,
}

// ───────────────────────── paths ─────────────────────────

fn base_for<'a>(home: &'a Path, scope: Scope, project: Option<&'a Path>) -> Result<&'a Path> {
    match (scope, project) {
        (Scope::User, _) => Ok(home),
        (Scope::Project, Some(p)) => Ok(p),
        (Scope::Project, None) => err("a project folder is required for project scope"),
    }
}

/// Folder that holds the skills of `target` (`home` is the user's home directory).
pub fn skill_root(home: &Path, target: &str, scope: Scope, project: Option<&Path>) -> Result<PathBuf> {
    let base = base_for(home, scope, project)?;
    let sub = match (target, scope) {
        ("claude", _) => ".claude/skills",
        ("kiro", _) => ".kiro/skills",
        ("vscode", Scope::User) => ".copilot/skills",
        ("vscode", Scope::Project) => ".github/skills",
        _ => return err(format!("unknown target '{target}'")),
    };
    Ok(base.join(sub))
}

/// The MCP config file of `target` and the JSON key that holds the servers.
pub fn mcp_file(home: &Path, target: &str, scope: Scope, project: Option<&Path>) -> Result<(PathBuf, &'static str)> {
    let base = base_for(home, scope, project)?;
    let code_user = if sys::is_mac() { home.join("Library/Application Support/Code/User") } else { home.join(".config/Code/User") };
    Ok(match (target, scope) {
        ("claude", Scope::User) => (home.join(".claude.json"), "mcpServers"),
        ("kiro", Scope::User) => (home.join(".kiro/settings/mcp.json"), "mcpServers"),
        ("vscode", Scope::User) => (code_user.join("mcp.json"), "servers"),
        ("claude", Scope::Project) => (base.join(".mcp.json"), "mcpServers"),
        ("kiro", Scope::Project) => (base.join(".kiro/settings/mcp.json"), "mcpServers"),
        ("vscode", Scope::Project) => (base.join(".vscode/mcp.json"), "servers"),
        _ => return err(format!("unknown target '{target}'")),
    })
}

/// The JSON object stored in `path`; an empty or missing file is an empty object. Anything else that is not a
/// JSON object is an error (a config is never silently replaced).
pub fn read_json(path: &Path) -> Result<Map<String, Value>> {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(e) => return Err(e.into()),
    };
    if text.trim().is_empty() {
        return Ok(Map::new());
    }
    match serde_json::from_str::<Value>(&text)? {
        Value::Object(map) => Ok(map),
        _ => err(format!("{} does not hold a JSON object", path.display())),
    }
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(suffix);
    path.with_file_name(name)
}

/// What identifies one version of a file: its modification time and size (`None` when it does not exist).
type Stamp = Option<(SystemTime, u64)>;

fn stamp(path: &Path) -> Stamp {
    let meta = fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// Write `data` as pretty JSON. The first old file is kept as `<name>.bak` (an existing backup is never
/// overwritten, so the original survives repeated edits), the new one replaces it atomically and keeps the old
/// file's permissions: it is created with that mode from the start, so a config with secrets in it is never
/// readable by others, not even for an instant (a new file is created 0600). When `path` is a symlink the file it
/// points to is written and the link stays.
pub fn write_json(path: &Path, data: &Map<String, Value>) -> Result<()> {
    write_json_guarded(path, data, None).map(|_| ())
}

/// [`write_json`] that gives up when the file changed since `guard` was taken: nothing is replaced and the result
/// is `Ok(false)` (somebody else saved it in between, and their changes must not be lost).
fn write_json_guarded(path: &Path, data: &Map<String, Value>, guard: Option<Stamp>) -> Result<bool> {
    let resolved =
        if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) { resolve_lenient(path) } else { path.to_path_buf() };
    let path = resolved.as_path();
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let existing = fs::metadata(path).ok();
    let backup = sibling(path, ".bak");
    if existing.is_some() && fs::symlink_metadata(&backup).is_err() {
        fs::copy(path, &backup)?;
    }
    let mut text = serde_json::to_string_pretty(data)?;
    text.push('\n');
    let mode = existing.as_ref().map_or(0o600, |m| m.permissions().mode() & 0o777);
    let tmp = sibling(path, ".tmp");
    let _ = fs::remove_file(&tmp); // a leftover could have wider permissions; create_new below needs it gone
    let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&tmp)?;
    let written = file.write_all(text.as_bytes()).and_then(|()| file.flush());
    drop(file);
    let finished = written.and_then(|()| fs::set_permissions(&tmp, fs::Permissions::from_mode(mode))); // the umask may have narrowed it
    if let Err(e) = finished {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    if guard.is_some_and(|expected| stamp(path) != expected) {
        let _ = fs::remove_file(&tmp);
        return Ok(false);
    }
    fs::rename(&tmp, path)?;
    Ok(true)
}

// ───────────────────────── skills ─────────────────────────

/// (name, description) from the front matter of `<folder>/SKILL.md`; the name falls back to the folder name.
pub fn parse_skill(folder: &Path) -> Result<(String, String)> {
    let bytes = fs::read(folder.join("SKILL.md"))?;
    let text = String::from_utf8_lossy(&bytes);
    static FRONT: OnceLock<Regex> = OnceLock::new();
    let front = FRONT.get_or_init(|| Regex::new(r"(?s)^---\s*\n(.*?)\n---").expect("valid regex"));
    let mut meta: HashMap<String, String> = HashMap::new();
    if let Some(m) = front.captures(&text) {
        let lines: Vec<&str> = m[1].lines().collect();
        for (i, line) in lines.iter().enumerate() {
            let Some((k, v)) = line.split_once(':').filter(|_| !line.starts_with(' ')) else { continue };
            let mut v = v.trim().trim_matches(|c| c == '"' || c == '\'').to_string();
            if matches!(v.as_str(), ">" | "|" | ">-" | "|-") {
                let block: Vec<&str> = lines[i + 1..].iter().take_while(|l| l.starts_with(' ')).map(|l| l.trim()).collect();
                v = block.join(" ");
            }
            meta.insert(k.trim().to_string(), v);
        }
    }
    let folder_name = folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let name = meta.remove("name").filter(|n| !n.is_empty()).unwrap_or(folder_name);
    Ok((name, meta.remove("description").unwrap_or_default()))
}

/// Folders under `root` (at most `depth` levels down) that hold a `SKILL.md`. Symlinked folders are not followed and
/// unreadable subfolders are skipped (an unreadable `root` is an error).
pub fn scan_skills(root: &Path, depth: usize) -> io::Result<Vec<PathBuf>> {
    fn walk(dir: &Path, level: usize, depth: usize, found: &mut Vec<PathBuf>) -> io::Result<()> {
        if dir.join("SKILL.md").is_file() {
            found.push(dir.to_path_buf());
            return Ok(());
        }
        if level >= depth {
            return Ok(());
        }
        // Only the folder the scan starts in must be readable; an unreadable subfolder is skipped.
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(_) if level > 0 => return Ok(()),
            Err(e) => return Err(e),
        };
        let mut children: Vec<PathBuf> = Vec::new();
        for entry in entries {
            match entry {
                Ok(entry) => children.push(entry.path()),
                Err(e) if level == 0 => return Err(e),
                Err(_) => {}
            }
        }
        children.sort();
        for child in children {
            let skip = child.file_name().is_some_and(|n| SKIP_DIRS.iter().any(|s| n == *s));
            let is_real_dir = fs::symlink_metadata(&child).map(|m| m.is_dir()).unwrap_or(false);
            if is_real_dir && !skip {
                walk(&child, level + 1, depth, found)?;
            }
        }
        Ok(())
    }
    let mut found = Vec::new();
    walk(root, 0, depth, &mut found)?;
    Ok(found)
}

/// `owner/repo`, a GitHub URL or a `/tree/<branch>/<sub>` URL -> (clone url, branch, sub path).
///
/// A branch name with a slash cannot be told apart from `<branch>/<sub path>` in a `/tree/` URL, so the branch is
/// always the first path segment: `.../tree/feature/x` means branch `feature`, sub path `x`.
///
/// Fails for anything that is not a plain GitHub shorthand or an https/ssh git URL, so user-typed text can
/// never be interpreted by git as an option or an exotic transport (`ext::`, `file:`).
pub fn parse_repo(spec: &str) -> Result<(String, Option<String>, String)> {
    const INVALID: &str = "Invalid source: use owner/repo, a GitHub URL or a local folder";
    let spec = spec.trim().trim_end_matches('/');
    if spec.is_empty() || spec.starts_with('-') || spec.contains([' ', '\t', '\r', '\n', '\0']) {
        return err(INVALID);
    }
    static GITHUB: OnceLock<Regex> = OnceLock::new();
    static REMOTE: OnceLock<Regex> = OnceLock::new();
    static SCHEME: OnceLock<Regex> = OnceLock::new();
    let github = GITHUB.get_or_init(|| {
        Regex::new(r"^(?:https?://github\.com/)?([\w.-]+/[\w.-]+?)(?:\.git)?(?:/tree/([^/]+)(?:/(.*))?)?$").expect("valid regex")
    });
    if let Some(m) = github.captures(spec) {
        let branch = m.get(2).map(|b| b.as_str().to_string());
        if branch.as_deref().is_some_and(|b| b.starts_with('-')) {
            return err("Invalid branch name");
        }
        let sub = m.get(3).map_or(String::new(), |s| s.as_str().to_string());
        return Ok((format!("https://github.com/{}.git", &m[1]), branch, sub));
    }
    let remote = REMOTE.get_or_init(|| Regex::new(r"^(https://|ssh://|git@)[\w.@:/~-]+$").expect("valid regex"));
    if remote.is_match(spec) {
        let rest = SCHEME.get_or_init(|| Regex::new(r"^(https://|ssh://|git@)").expect("valid regex")).replace(spec, "");
        let host = rest.rsplit('@').next().unwrap_or("");
        if rest.starts_with('-') || host.starts_with('-') {
            return err("Invalid source host"); // ssh would read it as an option
        }
        return Ok((spec.to_string(), None, String::new()));
    }
    err(INVALID)
}

/// Every file and folder under `dir` (not following symlinks), as paths relative to `dir`, sorted.
fn walk_relative(dir: &Path) -> Vec<PathBuf> {
    fn go(base: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            out.push(path.strip_prefix(base).unwrap_or(&path).to_path_buf());
            if fs::symlink_metadata(&path).map(|m| m.is_dir()).unwrap_or(false) {
                go(base, &path, out);
            }
        }
    }
    let mut out = Vec::new();
    go(dir, dir, &mut out);
    out.sort();
    out
}

/// Executable content shipped with a skill (scripts or files with the exec bit), relative to `folder`.
pub fn skill_scripts(folder: &Path) -> Vec<String> {
    walk_relative(folder)
        .into_iter()
        .filter(|rel| !rel.components().any(|c| c.as_os_str() == ".git"))
        .filter(|rel| {
            let Ok(meta) = fs::symlink_metadata(folder.join(rel)) else { return false };
            if !meta.is_file() {
                return false;
            }
            let ext = rel.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            SCRIPT_EXTS.contains(&ext.as_str()) || meta.permissions().mode() & 0o111 != 0
        })
        .map(|rel| rel.to_string_lossy().into_owned())
        .collect()
}

/// The commit `path` is at, or an empty string when it is not a git checkout.
pub fn git_head(path: &Path) -> String {
    sys::run_capture(&sys::argv(&["git", "-C", &path.to_string_lossy(), "rev-parse", "HEAD"]), &[], Duration::from_secs(15))
        .map(|c| c.stdout.trim().to_string())
        .unwrap_or_default()
}

fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// Where `link` really points, also when the target does not exist.
fn resolve_lenient(link: &Path) -> PathBuf {
    if let Ok(real) = fs::canonicalize(link) {
        return real;
    }
    let target = fs::read_link(link).unwrap_or_default();
    let parent = link.parent().and_then(|p| fs::canonicalize(p).ok()).unwrap_or_default();
    normalize(&parent.join(target))
}

/// Symlinks inside `folder` that point outside of it (they could expose files such as ~/.ssh keys).
pub fn unsafe_links(folder: &Path) -> Vec<PathBuf> {
    let root = fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
    walk_relative(folder)
        .into_iter()
        .map(|rel| folder.join(rel))
        .filter(|p| fs::symlink_metadata(p).map(|m| m.file_type().is_symlink()).unwrap_or(false))
        .filter(|p| !resolve_lenient(p).starts_with(&root))
        .collect()
}

fn copy_tree(src: &Path, dst: &Path) -> io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        if entry.file_name() == ".git" {
            continue;
        }
        let (from, to) = (entry.path(), dst.join(entry.file_name()));
        let meta = fs::symlink_metadata(&from)?;
        if meta.file_type().is_symlink() {
            symlink(fs::read_link(&from)?, &to)?; // copied as a link; unsafe_links() vets where it points
        } else if meta.is_dir() {
            copy_tree(&from, &to)?;
        } else {
            fs::copy(&from, &to)?;
        }
    }
    fs::set_permissions(dst, fs::metadata(src)?.permissions())
}

/// The name a skill folder is installed under: its own folder name, also when it was given as `.`, `./` or `..`
/// (the name of the real folder is used then). None when it has no name at all (the file system root).
pub fn skill_dir_name(folder: &Path) -> Option<String> {
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).filter(|n| !n.is_empty());
    name(folder).or_else(|| fs::canonicalize(folder).ok().and_then(|real| name(&real)))
}

fn staging_name(dest: &Path, tag: &str) -> PathBuf {
    sibling(dest, &format!(".brewcat-{tag}-{}", std::process::id()))
}

/// Pick up after an install of `dest` that died half way (a crash, a power cut, `kill -9`). It leaves
/// `<name>.brewcat-new-<pid>`, a copy that was never finished, and maybe `<name>.brewcat-old-<pid>`, the previous
/// version set aside for the swap. Only the leftovers of a process that no longer runs are touched: another brewcat
/// may be installing right now. When the crash came between the two renames `dest` is missing and the set-aside copy
/// is the only one there is, so it goes back; otherwise it is only in the way. Best effort: a failure here must not
/// stop the install that is about to run.
fn recover_interrupted_install(dest: &Path) {
    let (Some(parent), Some(name)) = (dest.parent(), dest.file_name().map(|n| n.to_string_lossy().into_owned())) else { return };
    let Ok(entries) = fs::read_dir(parent) else { return };
    let prefix = format!("{name}.brewcat-");
    let mut set_aside = Vec::new();
    for entry in entries.flatten() {
        let file = entry.file_name().to_string_lossy().into_owned();
        let Some((kind, pid)) = file.strip_prefix(&prefix).and_then(|rest| rest.split_once('-')) else { continue };
        let Ok(pid) = pid.parse::<u32>() else { continue };
        if pid == std::process::id() || crate::sys::pid_alive(pid) {
            continue; // this process cleans up its own below; a live one is at work
        }
        match kind {
            "new" => {
                let _ = fs::remove_dir_all(entry.path());
            }
            "old" => set_aside.push(entry.path()),
            _ => {}
        }
    }
    for old in set_aside {
        if fs::symlink_metadata(dest).is_err() {
            let _ = fs::rename(&old, dest);
        } else {
            let _ = fs::remove_dir_all(&old);
        }
    }
}

/// Copy the skill in `folder` to `dest` (replacing what is there, leaving out `.git`) and record where it came
/// from in `.brewcat-source.json`.
///
/// The copy is made next to `dest` first and swapped in with `rename`, so a failure half way (full disk, an
/// unreadable file) leaves the skill that was installed before exactly as it was. `dest` must be named after the
/// skill folder: a destination that is the skills root itself is refused.
pub fn install_skill(folder: &Path, dest: &Path, source: &str, commit: &str) -> Result<()> {
    let Some(name) = skill_dir_name(folder) else { return err("this skill folder has no name to install under") };
    if dest.file_name().map(|n| n.to_string_lossy()) != Some(name.as_str().into()) || dest.as_os_str().to_string_lossy().ends_with('/') {
        return err(format!("refusing to install into {}: the destination is not a folder called '{name}'", dest.display()));
    }
    let parent = dest.parent().ok_or_else(|| Error("the destination has no parent folder".into()))?;
    fs::create_dir_all(parent)?;
    recover_interrupted_install(dest);
    let (staging, old) = (staging_name(dest, "new"), staging_name(dest, "old"));
    for leftover in [&staging, &old] {
        if fs::symlink_metadata(leftover).is_ok() {
            fs::remove_dir_all(leftover)?;
        }
    }
    let built = (|| -> Result<()> {
        copy_tree(folder, &staging)?;
        let note = json!({"source": source, "commit": commit, "installed_by": "brewcat"});
        fs::write(staging.join(".brewcat-source.json"), serde_json::to_string_pretty(&note)?)?;
        Ok(())
    })();
    if let Err(e) = built {
        let _ = fs::remove_dir_all(&staging);
        return Err(e);
    }
    let had_old = fs::symlink_metadata(dest).is_ok();
    if had_old && let Err(e) = fs::rename(dest, &old) {
        let _ = fs::remove_dir_all(&staging);
        return Err(e.into());
    }
    if let Err(e) = fs::rename(&staging, dest) {
        if had_old {
            let _ = fs::rename(&old, dest); // put the previous version back
        }
        let _ = fs::remove_dir_all(&staging);
        return Err(e.into());
    }
    if had_old {
        let _ = fs::remove_dir_all(&old);
    }
    Ok(())
}

/// "C K V"-style marks: the first letter of each target where it is installed, a dot where it is not.
pub fn marks(flags: &HashMap<&str, bool>) -> String {
    let parts: Vec<String> = TARGETS
        .iter()
        .map(
            |(k, label)| {
                if flags.get(k).copied().unwrap_or(false) { label.chars().next().unwrap_or('?').to_string() } else { "·".to_string() }
            },
        )
        .collect();
    parts.join(" ")
}

// ───────────────────────── MCP ─────────────────────────

/// True when (name, command, args) is exactly one of brewcat's built-in MCP presets.
pub fn is_preset(name: &str, command: &str, args: &[String]) -> bool {
    MCP_PRESETS.iter().any(|p| p.name == name && p.command == command && shlex::split(p.args).is_some_and(|a| a == args))
}

/// True when `piece` starts a new `KEY=value` entry (a key of letters, digits, `_`, `.` or `-`, then `=`).
fn starts_entry(piece: &str) -> bool {
    piece
        .trim_start()
        .split_once('=')
        .is_some_and(|(k, _)| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c)))
}

/// `A=1, B=2` (or one `KEY=value` per line) -> `{"A": "1", "B": "2"}`. Inside a line, a comma only ends a value
/// when what follows looks like `KEY=`: `URL=http://h/?a=1,2` keeps its comma (so does a stray word after a
/// comma, which becomes part of the previous value). Text before the first `KEY=` is ignored.
pub fn parse_env(text: &str) -> Map<String, Value> {
    let mut entries: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let mut open = false; // the last entry may still continue in this line
        for piece in line.split(',') {
            if starts_entry(piece) {
                let (k, v) = piece.trim_start().split_once('=').unwrap_or_default();
                entries.push((k.to_string(), v.to_string()));
                open = true;
            } else if open
                && !piece.trim().is_empty()
                && let Some((_, v)) = entries.last_mut()
            {
                v.push(',');
                v.push_str(piece);
            }
        }
    }
    let mut env = Map::new();
    for (k, v) in entries {
        env.insert(k, Value::String(v.trim().to_string()));
    }
    env
}

/// The server definition as each tool wants it (Kiro has no `"type"` field).
pub fn mcp_entry(target: &str, command: &str, args: &[String], env: &Map<String, Value>) -> Value {
    let mut entry = Map::new();
    if target != "kiro" {
        entry.insert("type".into(), json!("stdio"));
    }
    entry.insert("command".into(), json!(command));
    entry.insert("args".into(), json!(args));
    if !env.is_empty() {
        entry.insert("env".into(), Value::Object(env.clone()));
    }
    Value::Object(entry)
}

/// Merge one server into the JSON config at `path` under `key` (a `.bak` copy of the first old file is kept). A
/// config that is not valid JSON is never overwritten. When the file changes while it is being edited (an AI tool
/// saving its own settings), it is read and merged again once; if it changes again nothing is written.
pub fn add_mcp_server(path: &Path, key: &str, name: &str, entry: Value) -> Result<()> {
    for _ in 0..2 {
        let before = stamp(path);
        let mut data = read_json(path)?;
        let servers = data.entry(key).or_insert_with(|| Value::Object(Map::new()));
        match servers.as_object_mut() {
            Some(map) => map.insert(name.to_string(), entry.clone()),
            None => return err(format!("\"{key}\" in {} is not a JSON object", path.display())),
        };
        if write_json_guarded(path, &data, Some(before))? {
            return Ok(());
        }
    }
    err(format!("{} kept changing while brewcat edited it; nothing was written. Try again.", path.display()))
}

/// True when `name` is already configured under `key` in the config at `path`.
pub fn has_mcp_server(path: &Path, key: &str, name: &str) -> bool {
    read_json(path).ok().and_then(|d| d.get(key).and_then(|s| s.get(name)).map(|_| true)).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    fn v(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|s| s.to_string()).collect()
    }

    fn json_file(path: &Path) -> Value {
        Value::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn trusted_sources_are_only_the_vetted_one() {
        assert_eq!(TRUSTED_SOURCES, ["anthropics/skills"]);
        assert!(TRUSTED_SOURCES.contains(&SKILL_PRESETS[0]));
    }

    #[test]
    fn skill_root_per_target_and_scope() {
        let (home, p) = (Path::new("/home/u"), Path::new("/proj"));
        assert_eq!(skill_root(home, "claude", Scope::Project, Some(p)).unwrap(), p.join(".claude/skills"));
        assert_eq!(skill_root(home, "kiro", Scope::Project, Some(p)).unwrap(), p.join(".kiro/skills"));
        assert_eq!(skill_root(home, "vscode", Scope::Project, Some(p)).unwrap(), p.join(".github/skills"));
        assert_eq!(skill_root(home, "vscode", Scope::User, None).unwrap(), home.join(".copilot/skills"));
        assert_eq!(skill_root(home, "claude", Scope::User, None).unwrap(), home.join(".claude/skills"));
    }

    #[test]
    fn project_scope_without_a_folder_is_a_clear_error() {
        let home = Path::new("/home/u");
        assert!(skill_root(home, "claude", Scope::Project, None).unwrap_err().0.contains("project folder"));
        assert!(mcp_file(home, "claude", Scope::Project, None).unwrap_err().0.contains("project folder"));
        assert!(skill_root(home, "nope", Scope::User, None).is_err());
    }

    #[test]
    fn mcp_file_per_target_and_scope() {
        let (home, p) = (Path::new("/home/u"), Path::new("/proj"));
        assert_eq!(mcp_file(home, "claude", Scope::Project, Some(p)).unwrap(), (p.join(".mcp.json"), "mcpServers"));
        assert_eq!(mcp_file(home, "kiro", Scope::Project, Some(p)).unwrap(), (p.join(".kiro/settings/mcp.json"), "mcpServers"));
        assert_eq!(mcp_file(home, "vscode", Scope::Project, Some(p)).unwrap(), (p.join(".vscode/mcp.json"), "servers"));
        assert_eq!(mcp_file(home, "claude", Scope::User, None).unwrap(), (home.join(".claude.json"), "mcpServers"));
        assert_eq!(mcp_file(home, "kiro", Scope::User, None).unwrap().0, home.join(".kiro/settings/mcp.json"));
        let (code, key) = mcp_file(home, "vscode", Scope::User, None).unwrap();
        assert!(code.ends_with("Code/User/mcp.json") && key == "servers");
    }

    #[test]
    fn git_head_of_a_non_repo_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(git_head(dir.path()), "");
    }

    #[test]
    fn is_preset_requires_exact_name_command_and_args() {
        assert!(is_preset("memory", "npx", &v(&["-y", "@modelcontextprotocol/server-memory"])));
        assert!(!is_preset("memory", "sh", &v(&["-y", "@modelcontextprotocol/server-memory"])));
        assert!(!is_preset("memory", "npx", &v(&["-y", "@modelcontextprotocol/server-memory", "--evil"])));
        assert!(!is_preset("custom", "npx", &v(&["-y", "@modelcontextprotocol/server-memory"])));
    }

    #[test]
    fn parse_env_ignores_items_without_equals() {
        assert_eq!(Value::Object(parse_env("junk, A=1, B=x=y, ")), json!({"A": "1", "B": "x=y"}));
        assert!(parse_env("").is_empty());
        assert!(parse_env("just words, more words").is_empty());
    }

    #[test]
    fn parse_env_keeps_commas_inside_values_and_reads_lines() {
        assert_eq!(Value::Object(parse_env("URL=http://h/?a=1,2,3, TOKEN=abc")), json!({"URL": "http://h/?a=1,2,3", "TOKEN": "abc"}));
        assert_eq!(Value::Object(parse_env("LIST=a,b,c")), json!({"LIST": "a,b,c"}));
        assert_eq!(Value::Object(parse_env("A=1\nB=x, y\n\nC=3")), json!({"A": "1", "B": "x, y", "C": "3"}));
        assert_eq!(Value::Object(parse_env("A=1,\nB=2")), json!({"A": "1", "B": "2"})); // a value never continues on the next line
    }

    #[test]
    fn mcp_entry_kiro_has_no_type() {
        assert_eq!(
            mcp_entry("claude", "npx", &v(&["-y", "x"]), &Map::new()),
            json!({"type": "stdio", "command": "npx", "args": ["-y", "x"]})
        );
        let env = parse_env("K=v");
        assert_eq!(mcp_entry("kiro", "npx", &v(&["-y", "x"]), &env), json!({"command": "npx", "args": ["-y", "x"], "env": {"K": "v"}}));
    }

    #[test]
    fn add_mcp_server_merges_and_keeps_backup() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("mcp.json");
        fs::write(&f, json!({"mcpServers": {"old": {"command": "x"}}, "other": 1}).to_string()).unwrap();
        add_mcp_server(&f, "mcpServers", "new", mcp_entry("claude", "uvx", &v(&["mcp-server-time"]), &Map::new())).unwrap();
        let data = json_file(&f);
        let servers: Vec<&String> = data["mcpServers"].as_object().unwrap().keys().collect();
        assert_eq!(servers, ["old", "new"]); // the order of the user's file is kept
        assert_eq!(data["other"], 1);
        let backup = json_file(&dir.path().join("mcp.json.bak"));
        assert_eq!(backup["mcpServers"].as_object().unwrap().keys().collect::<Vec<_>>(), ["old"]);
    }

    #[test]
    fn add_mcp_server_creates_missing_file_and_rejects_garbage() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("sub/.mcp.json");
        add_mcp_server(&f, "servers", "a", json!({"command": "x", "args": []})).unwrap();
        assert_eq!(json_file(&f), json!({"servers": {"a": {"command": "x", "args": []}}}));
        fs::write(&f, "{not json").unwrap();
        assert!(add_mcp_server(&f, "servers", "b", json!({})).is_err());
        assert_eq!(fs::read_to_string(&f).unwrap(), "{not json"); // a corrupt config is never overwritten
        fs::write(&f, "[1, 2]").unwrap();
        assert!(add_mcp_server(&f, "servers", "b", json!({})).is_err());
        fs::write(&f, r#"{"servers": 5}"#).unwrap();
        assert!(add_mcp_server(&f, "servers", "b", json!({})).is_err());
    }

    #[test]
    fn write_json_keeps_the_permissions_of_the_old_file() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("claude.json");
        fs::write(&f, "{}").unwrap();
        fs::set_permissions(&f, fs::Permissions::from_mode(0o600)).unwrap();
        add_mcp_server(&f, "mcpServers", "a", json!({"command": "x"})).unwrap();
        assert_eq!(fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn numbers_in_a_config_survive_a_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("c.json");
        fs::write(&f, r#"{"big": 12345678901234567890123, "f": 1.50, "mcpServers": {}}"#).unwrap();
        add_mcp_server(&f, "mcpServers", "a", json!({"command": "x"})).unwrap();
        let text = fs::read_to_string(&f).unwrap();
        assert!(text.contains("12345678901234567890123") && text.contains("1.50"), "{text}");
    }

    #[test]
    fn marks_show_where_something_is_installed() {
        assert_eq!(marks(&HashMap::from([("claude", true), ("vscode", true)])), "C · V");
        assert_eq!(marks(&HashMap::new()), "· · ·");
    }

    #[test]
    fn parse_repo_accepts() {
        for spec in [
            "anthropics/skills",
            "https://github.com/anthropics/skills",
            "https://github.com/anthropics/skills/tree/main/skills",
            "git@github.com:a/b.git",
            "ssh://git@github.com/a/b.git",
            "https://example.com/r.git",
        ] {
            let (url, ..) = parse_repo(spec).unwrap_or_else(|e| panic!("{spec}: {e}"));
            assert!(url.starts_with("https://") || url.starts_with("ssh://") || url.starts_with("git@"), "{spec}");
        }
    }

    #[test]
    fn parse_repo_rejects() {
        for spec in [
            "",
            "-x",
            "--upload-pack=touch /tmp/x",
            "ext::sh -c id",
            "file:///etc",
            "a/b c",
            "ssh://-oProxyCommand/x",
            "git@-evil:a/b",
            "ssh://u@-evil/x",
            "https://github.com/a/b/tree/-bad/x",
        ] {
            assert!(parse_repo(spec).is_err(), "{spec:?} must be rejected");
        }
    }

    #[test]
    fn parse_repo_branch_and_subpath() {
        assert_eq!(
            parse_repo("https://github.com/o/r/tree/main/skills/x").unwrap(),
            ("https://github.com/o/r.git".to_string(), Some("main".to_string()), "skills/x".to_string())
        );
        assert_eq!(parse_repo("owner/repo/").unwrap(), ("https://github.com/owner/repo.git".to_string(), None, String::new()));
    }

    #[test]
    fn parse_repo_branch_is_the_first_segment_after_tree() {
        // documented limitation: a branch with a slash cannot be told apart from <branch>/<sub path>
        assert_eq!(
            parse_repo("https://github.com/o/r/tree/feature/x").unwrap(),
            ("https://github.com/o/r.git".to_string(), Some("feature".to_string()), "x".to_string())
        );
    }

    #[test]
    fn unsafe_links_detects_symlink_leaving_the_skill() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("SKILL.md"), "x").unwrap();
        symlink("/etc/hosts", dir.path().join("leak")).unwrap();
        symlink("SKILL.md", dir.path().join("inside")).unwrap();
        symlink("../outside-that-does-not-exist", dir.path().join("dangling")).unwrap();
        let mut bad: Vec<String> = unsafe_links(dir.path()).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        bad.sort();
        assert_eq!(bad, ["dangling", "leak"]);
    }

    #[test]
    fn skill_scripts_lists_executable_content() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("SKILL.md"), "x").unwrap();
        fs::create_dir(dir.path().join("scripts")).unwrap();
        fs::write(dir.path().join("scripts/run.sh"), "echo").unwrap();
        fs::write(dir.path().join("notes.txt"), "plain").unwrap();
        fs::write(dir.path().join("tool"), "bin").unwrap();
        fs::set_permissions(dir.path().join("tool"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::create_dir(dir.path().join(".git")).unwrap();
        fs::write(dir.path().join(".git/hook.sh"), "x").unwrap();
        assert_eq!(skill_scripts(dir.path()), ["scripts/run.sh", "tool"]);
    }

    #[test]
    fn parse_skill_folded_description() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("SKILL.md"), "---\nname: demo\ndescription: >\n  line one\n  line two\n---\nbody").unwrap();
        assert_eq!(parse_skill(dir.path()).unwrap(), ("demo".to_string(), "line one line two".to_string()));
    }

    #[test]
    fn parse_skill_quotes_and_missing_front_matter() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("SKILL.md"), "---\nname: \"quoted\"\ndescription: 'single'\n---\n").unwrap();
        assert_eq!(parse_skill(dir.path()).unwrap(), ("quoted".to_string(), "single".to_string()));
        fs::write(dir.path().join("SKILL.md"), "no front matter").unwrap();
        let (name, desc) = parse_skill(dir.path()).unwrap();
        assert_eq!(name, dir.path().file_name().unwrap().to_string_lossy());
        assert_eq!(desc, "");
    }

    #[test]
    fn scan_skills_ignores_symlinked_dirs_and_skip_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real/a");
        fs::create_dir_all(&real).unwrap();
        fs::write(real.join("SKILL.md"), "---\nname: a\n---\n").unwrap();
        let root = dir.path().join("root");
        fs::create_dir_all(root.join("node_modules/x")).unwrap();
        fs::write(root.join("node_modules/x/SKILL.md"), "x").unwrap();
        symlink(dir.path().join("real"), root.join("link")).unwrap();
        assert!(scan_skills(&root, 4).unwrap().is_empty());
        fs::create_dir_all(root.join("skills/b")).unwrap();
        fs::write(root.join("skills/b/SKILL.md"), "x").unwrap();
        assert_eq!(scan_skills(&root, 4).unwrap(), [root.join("skills/b")]);
        assert!(scan_skills(&root, 1).unwrap().is_empty()); // too deep for depth 1
    }

    #[test]
    fn scan_skills_skips_an_unreadable_subfolder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("a-locked/inner")).unwrap();
        fs::create_dir_all(root.join("b")).unwrap();
        fs::write(root.join("b/SKILL.md"), "x").unwrap();
        fs::set_permissions(root.join("a-locked"), fs::Permissions::from_mode(0o000)).unwrap();
        let found = scan_skills(root, 4);
        fs::set_permissions(root.join("a-locked"), fs::Permissions::from_mode(0o755)).unwrap(); // so the folder can be deleted
        assert_eq!(found.unwrap(), [root.join("b")]);
        assert!(scan_skills(&root.join("missing"), 4).is_err()); // an unreadable root is still an error
    }

    #[test]
    fn a_new_config_is_private_and_the_first_backup_is_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("c.json");
        write_json(&f, &Map::new()).unwrap();
        assert_eq!(fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(!dir.path().join("c.json.bak").exists()); // nothing to back up yet
        fs::write(&f, r#"{"first": 1}"#).unwrap();
        add_mcp_server(&f, "mcpServers", "a", json!({"command": "x"})).unwrap();
        add_mcp_server(&f, "mcpServers", "b", json!({"command": "y"})).unwrap();
        assert_eq!(json_file(&dir.path().join("c.json.bak")), json!({"first": 1})); // still the original
        assert!(!dir.path().join("c.json.tmp").exists());
    }

    #[test]
    fn writing_through_a_symlink_keeps_the_link() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("dotfiles/claude.json");
        fs::create_dir_all(real.parent().unwrap()).unwrap();
        fs::write(&real, "{}").unwrap();
        let link = dir.path().join(".claude.json");
        symlink(&real, &link).unwrap();
        add_mcp_server(&link, "mcpServers", "a", json!({"command": "x"})).unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert!(json_file(&real)["mcpServers"]["a"].is_object());
    }

    #[test]
    fn a_file_that_changed_since_it_was_read_is_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("c.json");
        fs::write(&f, r#"{"a": 1}"#).unwrap();
        let before = stamp(&f);
        fs::write(&f, r#"{"a": 1, "saved_by_someone_else": true}"#).unwrap(); // another program saves in between
        assert!(!write_json_guarded(&f, &Map::new(), Some(before)).unwrap());
        assert_eq!(json_file(&f)["saved_by_someone_else"], true);
        assert!(!dir.path().join("c.json.tmp").exists());
        assert!(write_json_guarded(&f, &Map::new(), Some(stamp(&f))).unwrap()); // unchanged: written
        assert!(json_file(&f).as_object().unwrap().is_empty());
    }

    #[test]
    fn write_json_keeps_backup_and_read_json_rejects_garbage() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("mcp.json");
        fs::write(&f, r#"{"mcpServers": {"a": {}}}"#).unwrap();
        let mut data = read_json(&f).unwrap();
        data["mcpServers"].as_object_mut().unwrap().insert("b".into(), json!({}));
        write_json(&f, &data).unwrap();
        assert_eq!(json_file(&f)["mcpServers"].as_object().unwrap().len(), 2);
        assert_eq!(json_file(&dir.path().join("mcp.json.bak"))["mcpServers"].as_object().unwrap().len(), 1);
        fs::write(&f, "{not json").unwrap();
        assert!(read_json(&f).is_err());
        fs::write(&f, "  \n").unwrap();
        assert!(read_json(&f).unwrap().is_empty());
        assert!(read_json(&dir.path().join("missing.json")).unwrap().is_empty());
    }

    #[test]
    fn install_skill_copies_without_git_and_records_the_source() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src/demo");
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::create_dir_all(src.join(".git")).unwrap();
        fs::write(src.join("SKILL.md"), "x").unwrap();
        fs::write(src.join("sub/f.txt"), "y").unwrap();
        fs::write(src.join(".git/config"), "z").unwrap();
        symlink("SKILL.md", src.join("alias")).unwrap();
        let dest = dir.path().join("home/.claude/skills/demo");
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("stale.txt"), "old").unwrap();
        install_skill(&src, &dest, "o/r", "abc123").unwrap();
        assert!(dest.join("SKILL.md").is_file() && dest.join("sub/f.txt").is_file());
        assert!(!dest.join(".git").exists() && !dest.join("stale.txt").exists());
        assert!(fs::symlink_metadata(dest.join("alias")).unwrap().file_type().is_symlink());
        let note = json_file(&dest.join(".brewcat-source.json"));
        assert_eq!(note, json!({"source": "o/r", "commit": "abc123", "installed_by": "brewcat"}));
    }

    #[test]
    fn skill_dir_name_resolves_dot_paths_and_refuses_the_root() {
        let dir = tempfile::tempdir().unwrap();
        let skill = dir.path().join("demo");
        fs::create_dir_all(&skill).unwrap();
        assert_eq!(skill_dir_name(&skill).as_deref(), Some("demo"));
        assert_eq!(skill_dir_name(&skill.join(".")).as_deref(), Some("demo"));
        assert_eq!(skill_dir_name(Path::new("/")), None);
        assert_eq!(skill_dir_name(Path::new("")), None);
    }

    #[test]
    fn install_skill_refuses_to_replace_the_whole_skills_folder() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src/demo");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("SKILL.md"), "x").unwrap();
        let root = dir.path().join("home/.claude/skills");
        fs::create_dir_all(root.join("other")).unwrap();
        fs::write(root.join("other/SKILL.md"), "keep").unwrap();
        // what a skill folder named "." used to produce: root.join("")
        assert!(install_skill(&src, &root.join(""), "o/r", "c").is_err());
        assert!(install_skill(&src, &root, "o/r", "c").is_err());
        assert!(root.join("other/SKILL.md").is_file());
        // a "." folder installs under the real folder name
        let dot = src.join(".");
        install_skill(&dot, &root.join("demo"), "o/r", "c").unwrap();
        assert!(root.join("demo/SKILL.md").is_file() && root.join("other/SKILL.md").is_file());
    }

    #[test]
    fn a_failed_install_keeps_the_previous_version() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src/demo");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("SKILL.md"), "new").unwrap();
        fs::write(src.join("secret.txt"), "x").unwrap();
        fs::set_permissions(src.join("secret.txt"), fs::Permissions::from_mode(0o000)).unwrap(); // cannot be copied
        let dest = dir.path().join("home/.claude/skills/demo");
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("SKILL.md"), "old").unwrap();
        let unreadable = fs::File::open(src.join("secret.txt")).is_err(); // running as root can read it anyway
        let result = install_skill(&src, &dest, "o/r", "c");
        fs::set_permissions(src.join("secret.txt"), fs::Permissions::from_mode(0o644)).unwrap();
        if unreadable {
            assert!(result.is_err());
            assert_eq!(fs::read_to_string(dest.join("SKILL.md")).unwrap(), "old");
        }
        let leftovers: Vec<_> = fs::read_dir(dest.parent().unwrap()).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(leftovers.len(), 1, "no staging folder left behind: {leftovers:?}");
    }

    /// A pid that no process has (far above what any system hands out).
    const DEAD_PID: u32 = 2_000_000_000;

    fn skill_source(dir: &Path, name: &str, text: &str) -> PathBuf {
        let src = dir.join("src").join(name);
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("SKILL.md"), text).unwrap();
        src
    }

    #[test]
    fn an_install_that_died_between_the_two_renames_gets_the_previous_version_back() {
        let dir = tempfile::tempdir().unwrap();
        let skills = dir.path().join("home/.claude/skills");
        let dest = skills.join("demo");
        let set_aside = skills.join(format!("demo.brewcat-old-{DEAD_PID}"));
        fs::create_dir_all(&set_aside).unwrap();
        fs::write(set_aside.join("SKILL.md"), "v1").unwrap();
        // the new copy cannot be made (there is no such folder), so what is left is what the crash left
        let missing = dir.path().join("src/demo");
        assert!(install_skill(&missing, &dest, "o/r", "c").is_err());
        assert_eq!(fs::read_to_string(dest.join("SKILL.md")).unwrap(), "v1", "the skill is back where it was");
        assert!(!set_aside.exists());
    }

    #[test]
    fn leftovers_of_a_dead_install_are_swept_and_the_new_version_wins() {
        let dir = tempfile::tempdir().unwrap();
        let skills = dir.path().join("home/.claude/skills");
        let dest = skills.join("demo");
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("SKILL.md"), "v2").unwrap();
        for tag in ["new", "old"] {
            let leftover = skills.join(format!("demo.brewcat-{tag}-{DEAD_PID}"));
            fs::create_dir_all(&leftover).unwrap();
            fs::write(leftover.join("SKILL.md"), "stale").unwrap();
        }
        install_skill(&skill_source(dir.path(), "demo", "v3"), &dest, "o/r", "c").unwrap();
        assert_eq!(fs::read_to_string(dest.join("SKILL.md")).unwrap(), "v3");
        let names: Vec<_> = fs::read_dir(&skills).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["demo"], "nothing else is left in the skills folder");
    }

    #[test]
    fn what_a_running_install_is_using_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let skills = dir.path().join("home/.claude/skills");
        let dest = skills.join("demo");
        let parent_pid = std::os::unix::process::parent_id(); // runs, and is not this process
        let busy = skills.join(format!("demo.brewcat-new-{parent_pid}"));
        fs::create_dir_all(&busy).unwrap();
        fs::write(busy.join("SKILL.md"), "half copied").unwrap();
        install_skill(&skill_source(dir.path(), "demo", "v1"), &dest, "o/r", "c").unwrap();
        assert_eq!(fs::read_to_string(busy.join("SKILL.md")).unwrap(), "half copied");
        assert_eq!(fs::read_to_string(dest.join("SKILL.md")).unwrap(), "v1");
    }

    #[test]
    fn other_skills_and_unrelated_names_are_never_touched_by_the_sweep() {
        let dir = tempfile::tempdir().unwrap();
        let skills = dir.path().join("home/.claude/skills");
        let dest = skills.join("demo");
        let keep = [
            format!("other.brewcat-old-{DEAD_PID}"),      // another skill's leftover
            format!("demo.brewcat-old-{DEAD_PID}x"),      // not a pid
            format!("demo-extra.brewcat-new-{DEAD_PID}"), // another skill whose name starts the same
            "demo.brewcat-keep-1".to_string(),            // not one of ours
        ];
        for name in &keep {
            fs::create_dir_all(skills.join(name)).unwrap();
        }
        install_skill(&skill_source(dir.path(), "demo", "v1"), &dest, "o/r", "c").unwrap();
        for name in &keep {
            assert!(skills.join(name).exists(), "{name} must stay");
        }
    }

    #[test]
    fn pid_alive_tells_a_running_process_from_a_missing_one() {
        assert!(crate::sys::pid_alive(std::process::id()));
        assert!(!crate::sys::pid_alive(DEAD_PID));
        assert!(!crate::sys::pid_alive(u32::MAX), "a number no pid can be");
    }

    #[test]
    fn every_mcp_preset_is_well_formed() {
        for p in &MCP_PRESETS {
            assert!(!p.name.is_empty() && !p.command.is_empty() && !p.desc.is_empty());
            assert!(!shlex::split(p.args).unwrap().is_empty(), "{}", p.name);
        }
    }

    #[test]
    fn has_mcp_server_reads_the_config() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("c.json");
        assert!(!has_mcp_server(&f, "mcpServers", "a"));
        fs::write(&f, r#"{"mcpServers": {"a": {}}}"#).unwrap();
        assert!(has_mcp_server(&f, "mcpServers", "a") && !has_mcp_server(&f, "mcpServers", "b"));
        fs::write(&f, "{broken").unwrap();
        assert!(!has_mcp_server(&f, "mcpServers", "a"));
    }
}
