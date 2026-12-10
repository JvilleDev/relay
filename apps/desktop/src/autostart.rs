//! "Open at login": registers this copy with the system, started in the tray.

use crate::update;

/// Starts Relay with only its tray icon, no window.
pub const HIDDEN_FLAG: &str = "--hidden";

/// Only installed copies: registering a build folder would leave a login entry
/// pointing at a file that goes away.
pub fn supported() -> bool {
    cfg!(any(target_os = "macos", target_os = "windows")) && update::supported()
}

#[cfg(target_os = "windows")]
mod imp {
    use super::*;

    // The installer removes this value on uninstall (packaging/windows).
    const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

    fn reg(args: &[&str]) -> Result<bool, String> {
        update::command("reg")
            .args(args)
            .output()
            .map(|output| output.status.success())
            .map_err(|e| format!("Could not run reg: {e}"))
    }

    pub fn enabled() -> bool {
        reg(&["query", KEY, "/v", "Relay"]).unwrap_or(false)
    }

    pub fn set(on: bool) -> Result<(), String> {
        let done = if on {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let line = format!("\"{}\" {HIDDEN_FLAG}", exe.display());
            reg(&["add", KEY, "/v", "Relay", "/t", "REG_SZ", "/d", &line, "/f"])?
        } else {
            reg(&["delete", KEY, "/v", "Relay", "/f"])?
        };
        done.then_some(())
            .ok_or_else(|| "Windows refused the startup entry".into())
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use super::*;
    use std::path::PathBuf;

    const LABEL: &str = "dev.jvilledev.relay.login";

    fn agent() -> Result<PathBuf, String> {
        let home = std::env::var_os("HOME").ok_or("No home folder")?;
        Ok(PathBuf::from(home)
            .join("Library/LaunchAgents")
            .join(format!("{LABEL}.plist")))
    }

    pub fn enabled() -> bool {
        agent().is_ok_and(|path| path.exists())
    }

    pub fn set(on: bool) -> Result<(), String> {
        let path = agent()?;
        let result = if on {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            std::fs::create_dir_all(path.parent().ok_or("No LaunchAgents folder")?)
                .and_then(|()| std::fs::write(&path, plist(&exe.to_string_lossy())))
        } else {
            std::fs::remove_file(&path)
        };
        result.map_err(|e| format!("Could not change the login item: {e}"))
    }

    pub(super) fn plist(exe: &str) -> String {
        let exe = exe
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{exe}</string>
        <string>{HIDDEN_FLAG}</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
</dict>
</plist>
"#
        )
    }
}

pub use imp::{enabled, set};

#[cfg(all(test, not(target_os = "windows")))]
mod tests {
    #[test]
    fn login_item_starts_hidden_and_escapes_the_path() {
        let plist = super::imp::plist("/Apps/A&B/relay-desktop");
        assert!(plist.contains("<string>/Apps/A&amp;B/relay-desktop</string>"));
        assert!(plist.contains("<string>--hidden</string>"));
    }
}
