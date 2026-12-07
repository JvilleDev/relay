//! Self-update from the latest GitHub release, using the system `curl`.
//! Only installed copies update; builds run by Cargo are left alone.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

const RELEASES: &str = "https://github.com/JvilleDev/relay/releases";
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
#[cfg(target_os = "windows")]
const ASSET: &str = "Relay-Setup-x64.exe";
#[cfg(not(target_os = "windows"))]
const ASSET: &str = "Relay-macos-arm64.zip";

fn command(program: &str) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    command
}

/// The `.app` bundle on macOS, or the install folder on Windows.
fn installation() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    if cfg!(target_os = "macos") {
        exe.ancestors()
            .find(|p| p.extension().is_some_and(|e| e == "app"))
            .map(Path::to_owned)
    } else if cfg!(target_os = "windows") {
        let folder = exe.parent()?;
        folder
            .join("uninstall.exe")
            .exists()
            .then(|| folder.to_owned())
    } else {
        None
    }
}

pub fn supported() -> bool {
    installation().is_some()
}

fn version(tag: &str) -> Option<(u32, u32, u32)> {
    let mut parts = tag.trim().trim_start_matches('v').split('.');
    let mut next = || parts.next()?.parse().ok();
    Some((next()?, next()?, next()?))
}

/// `releases/latest` redirects to `releases/tag/<tag>`.
fn tag_in(headers: &str) -> Option<&str> {
    headers.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("location")
            .then(|| value.trim().rsplit_once("/tag/"))?
            .map(|(_, tag)| tag)
    })
}

/// The tag of a newer release, if there is one.
pub fn check() -> Result<Option<String>, String> {
    let output = command("curl")
        .args(["-fsSI", "--max-time", "20"])
        .arg(format!("{RELEASES}/latest"))
        .output()
        .map_err(|e| format!("Could not run curl: {e}"))?;
    if !output.status.success() {
        return Err("Could not reach GitHub".into());
    }
    let headers = String::from_utf8_lossy(&output.stdout);
    // No release yet means no `/tag/` redirect.
    Ok(tag_in(&headers)
        .filter(|tag| version(tag) > version(CURRENT))
        .map(str::to_owned))
}

/// Download `tag` and replace this copy. The caller must then quit; Relay
/// starts again once this process is gone.
pub fn install(tag: &str) -> Result<(), String> {
    let target = installation().ok_or("This copy of Relay was not installed")?;
    let folder = std::env::temp_dir().join(format!("relay-update-{}", std::process::id()));
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let download = folder.join(ASSET);
    let status = command("curl")
        .args(["-fsSL", "--max-time", "600", "-o"])
        .arg(&download)
        .arg(format!("{RELEASES}/download/{tag}/{ASSET}"))
        .status()
        .map_err(|e| format!("Could not run curl: {e}"))?;
    if !status.success() {
        return Err("The download failed".into());
    }
    apply(&download, &target)
}

/// Silent installer: it waits for Relay to exit, then starts the new one.
#[cfg(target_os = "windows")]
fn apply(setup: &Path, folder: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    command(&setup.to_string_lossy())
        .arg("/S")
        // NSIS wants `/D=` last and unquoted.
        .raw_arg(format!("/D={}", folder.display()))
        .spawn()
        .map(drop)
        .map_err(|e| format!("Could not start the installer: {e}"))
}

/// Swap the bundle in place, keeping the old one until the new one is there.
#[cfg(not(target_os = "windows"))]
fn apply(zip: &Path, app: &Path) -> Result<(), String> {
    let staging = app.with_file_name(".relay-update");
    let _ = std::fs::remove_dir_all(&staging);
    let unpacked = command("ditto")
        .args(["-x", "-k"])
        .arg(zip)
        .arg(&staging)
        .status()
        .map_err(|e| e.to_string())?;
    let new = staging.join("Relay.app");
    if !unpacked.success() || !new.join("Contents/MacOS/relay-desktop").exists() {
        return Err("The downloaded app is incomplete".into());
    }
    let old = staging.join("old.app");
    std::fs::rename(app, &old).map_err(|e| format!("Could not replace Relay: {e}"))?;
    if let Err(error) = std::fs::rename(&new, app) {
        let _ = std::fs::rename(&old, app);
        return Err(format!("Could not replace Relay: {error}"));
    }
    command("sh")
        .args([
            "-c",
            r#"while kill -0 "$1" 2>/dev/null; do sleep 0.2; done; open "$2"; rm -rf "$3""#,
            "sh",
        ])
        .arg(std::process::id().to_string())
        .arg(app)
        .arg(&staging)
        .spawn()
        .map(drop)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_tag_from_the_redirect() {
        let headers = "HTTP/2 302\r\nLocation: https://github.com/a/b/releases/tag/v1.2.3\r\n";
        assert_eq!(tag_in(headers), Some("v1.2.3"));
        assert_eq!(
            tag_in("location: https://github.com/a/b/releases\r\n"),
            None
        );
    }

    #[test]
    fn compares_versions_by_number() {
        assert!(version("v0.10.0") > version("0.9.9"));
        assert_eq!(version("nightly"), None);
    }
}
