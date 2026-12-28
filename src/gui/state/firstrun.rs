//! The small flags brewcat keeps about the first run: the welcome, and the Rosetta question on Apple silicon.

use std::fs;
use std::path::{Path, PathBuf};

pub fn welcome_flag(cfg: &Path) -> PathBuf {
    cfg.join("welcome_seen")
}

/// Decide whether to show the first-run welcome. The flag is written BEFORE showing it, so closing it in any way
/// (Skip, X, quit) still counts as seen. `BREWCAT_NO_WELCOME` (`suppressed`) shows nothing and writes nothing.
pub fn claim_welcome(cfg: &Path, suppressed: bool) -> bool {
    let flag = welcome_flag(cfg);
    if suppressed || flag.exists() {
        return false;
    }
    let _ = fs::create_dir_all(cfg).and_then(|()| fs::File::create(&flag).map(drop));
    true
}

pub fn rosetta_flag(cfg: &Path) -> PathBuf {
    cfg.join("rosetta_declined")
}

/// Many casks are Intel-only; without Rosetta 2 macOS shows an install prompt/error. Ask unless declined before.
pub fn rosetta_wanted(cfg: &Path, apple_silicon: bool, rosetta_present: bool) -> bool {
    apple_silicon && !rosetta_present && !rosetta_flag(cfg).exists()
}

pub fn rosetta_present() -> bool {
    Path::new("/Library/Apple/usr/share/rosetta/rosetta").exists()
}
