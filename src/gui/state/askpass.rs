//! The SUDO_ASKPASS helper brew uses to ask for a password without a terminal.

use std::fs;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::sys;

/// The body of the SUDO_ASKPASS helper. brew runs without a terminal, so casks that need `sudo` (Microsoft Office,
/// drivers, pkg installers…) would hang; with this helper sudo asks for the password in a native dialog instead.
pub fn askpass_body(mac: bool) -> String {
    if mac {
        concat!(
            "#!/bin/bash\n",
            "/usr/bin/osascript -e 'on run argv' ",
            "-e 'set pkg to item 1 of argv' ",
            "-e 'set msg to \"brewcat: enter your macOS password\"' ",
            "-e 'if pkg is not \"\" then set msg to msg & \" to install \" & pkg' ",
            "-e 'text returned of (display dialog msg default answer \"\" with hidden answer ",
            "with icon caution with title \"brewcat\")' ",
            "-e 'end run' -- \"${BREWCAT_PKG:-}\"\n",
        )
        .to_string()
    } else {
        concat!(
            "#!/bin/bash\n",
            "if command -v zenity >/dev/null; then exec zenity --password --title=\"brewcat ${BREWCAT_PKG:-}\"\n",
            "elif command -v kdialog >/dev/null; then exec kdialog --password \"brewcat: enter your password ${BREWCAT_PKG:-}\"\n",
            "else exit 1; fi\n",
        )
        .to_string()
    }
}

/// Create the SUDO_ASKPASS helper in `cfg` (never group/world readable) and return its path. A helper that is
/// already right is left alone (another brewcat, or a running sudo, may be executing it: rewriting a running script
/// in place fails with "text file busy"); otherwise the new one is written next to it and renamed over it.
pub fn ensure_askpass(cfg: &Path) -> Option<PathBuf> {
    let path = cfg.join("askpass.sh");
    fs::create_dir_all(cfg).ok()?;
    let body = askpass_body(sys::is_mac());
    let already_right = fs::metadata(&path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o777 == 0o700)
        && fs::read(&path).is_ok_and(|current| current == body.as_bytes());
    if already_right {
        return Some(path);
    }
    let tmp = cfg.join(format!("askpass.sh.tmp-{}", std::process::id()));
    let _ = fs::remove_file(&tmp);
    let written = (|| {
        let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o700).open(&tmp)?;
        file.write_all(body.as_bytes())?;
        drop(file);
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o700))?;
        fs::rename(&tmp, &path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
        return None;
    }
    Some(path)
}
