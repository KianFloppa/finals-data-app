//! Self-update from thefinals-data.pages.dev/app/ (the site's own folder on Cloudflare Pages), the same
//! system as the other KianFloppa apps: version.json names the file and its SHA-256, the download is
//! checked against it before anything is replaced, the running program is renamed (Windows allows that),
//! the new one takes its place and starts, and the old copy is deleted on the next start.
//! 1.0.12: the app checks right when it starts and installs before any window opens (a second or two). Later, a new
//! version installs by itself when the app is only in the tray and THE FINALS is closed; a click on Update installs
//! at once, also while the game runs (the app is a separate program, the game is never affected).

use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const BASE_LIVE: &str = "https://thefinals-data.pages.dev/app";

/// Where updates come from. Test builds (debug) can use FD_UPDATE=http://127.0.0.1:8765/app.
fn base() -> String {
    #[cfg(debug_assertions)]
    if let Ok(b) = std::env::var("FD_UPDATE") {
        return b.trim_end_matches('/').to_string();
    }
    BASE_LIVE.to_string()
}

#[derive(Clone, Debug, Deserialize)]
pub struct PlatformFile {
    pub file: String,
    pub sha256: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct UpdateInfo {
    pub version: String,
    #[serde(default)]
    pub notes: String,
    pub windows: Option<PlatformFile>,
    pub linux: Option<PlatformFile>,
}

impl UpdateInfo {
    fn mine(&self) -> Option<&PlatformFile> {
        if cfg!(windows) { self.windows.as_ref() } else { self.linux.as_ref() }
    }
}

fn parse(v: &str) -> Vec<u64> {
    v.trim().trim_start_matches('v').split('.').map(|p| p.parse().unwrap_or(0)).collect()
}

pub fn is_newer(remote: &str, local: &str) -> bool {
    parse(remote) > parse(local)
}

pub fn check() -> Result<Option<UpdateInfo>, String> {
    check_within(Duration::from_secs(40))
}

/// The check with a time limit: at start it gets a few seconds, then the app opens anyway.
pub fn check_within(limit: Duration) -> Result<Option<UpdateInfo>, String> {
    let t = crate::watch::now_s();
    let text = crate::net::get_text_within(&format!("{}/version.json?t={t}", base()), limit)?;
    let info: UpdateInfo = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    Ok((is_newer(&info.version, VERSION) && info.mine().is_some()).then_some(info))
}

fn sha_hex(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

fn side_files(exe: &Path) -> (PathBuf, PathBuf) {
    if cfg!(windows) {
        (exe.with_extension("new.exe"), exe.with_extension("old.exe"))
    } else {
        let s = exe.as_os_str().to_string_lossy();
        (PathBuf::from(format!("{s}.new")), PathBuf::from(format!("{s}.old")))
    }
}

/// Download, check, swap in, restart. Returns only on failure (nothing is changed then).
/// `tray`: the new version starts in the tray (no window), like the copy it replaces.
pub fn install(info: &UpdateInfo, args: &[String], tray: bool) -> Result<(), String> {
    let r = install_inner(info, args, tray);
    if let Err(e) = &r {
        crate::log::log(format!("update to {} failed: {e}", info.version));
    }
    r
}

fn install_inner(info: &UpdateInfo, args: &[String], tray: bool) -> Result<(), String> {
    let f = info.mine().ok_or("no file for this system")?;
    if f.file.contains('/') || f.file.contains('\\') || f.file.contains("..") {
        return Err("bad file name in version.json".into());
    }
    crate::log::log(format!("updating {VERSION} to {}", info.version));
    // the version in the address: a cache never hands out the previous file for the new version.json
    let mut data = crate::net::get_bytes(&format!("{}/{}?v={}", base(), f.file, info.version))?;
    if !sha_hex(&data).eq_ignore_ascii_case(f.sha256.trim()) {
        // a server cache can lag a minute behind a new release: try once more after a short wait
        std::thread::sleep(Duration::from_secs(3));
        data = crate::net::get_bytes(&format!("{}/{}?v={}&r={}", base(), f.file, info.version, crate::watch::now_s()))?;
        if !sha_hex(&data).eq_ignore_ascii_case(f.sha256.trim()) {
            return Err("the download did not match (the server may still be updating), nothing was changed".into());
        }
    }
    let magic: &[u8] = if cfg!(windows) { b"MZ" } else { b"\x7fELF" };
    if data.len() < 256 * 1024 || !data.starts_with(magic) {
        return Err("download is not a valid program file, nothing was changed".into());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let (new, old) = side_files(&exe);
    std::fs::write(&new, &data).map_err(|e| format!("could not save the update: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755));
    }
    let _ = std::fs::remove_file(&old);
    std::fs::rename(&exe, &old).map_err(|e| format!("could not replace the program: {e}"))?;
    if let Err(e) = std::fs::rename(&new, &exe) {
        let _ = std::fs::rename(&old, &exe);
        return Err(format!("could not replace the program: {e}"));
    }
    // the new version shows "updated to ..." with these notes on its first start
    let _ = std::fs::write(
        crate::settings::config_dir().join("updated.json"),
        serde_json::json!({"version": info.version, "notes": info.notes}).to_string(),
    );
    let mut a: Vec<String> = args.iter().filter(|a| a.as_str() != "--updated" && a.as_str() != "--tray").cloned().collect();
    if tray {
        a.push("--tray".into());
    }
    a.push("--updated".into());
    if let Err(e) = std::process::Command::new(&exe).args(&a).spawn() {
        // the new file is in place; put the old one back so the app still starts next time
        let _ = std::fs::rename(&exe, &new);
        let _ = std::fs::rename(&old, &exe);
        return Err(format!("could not start the new version: {e}"));
    }
    crate::log::log(format!("updated to {}, restarting", info.version));
    std::process::exit(0);
}

/// After an update: the version and notes it installed (read once, then removed).
pub fn take_notice() -> Option<(String, String)> {
    let path = crate::settings::config_dir().join("updated.json");
    let text = std::fs::read_to_string(&path).ok()?;
    let _ = std::fs::remove_file(&path);
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let ver = v["version"].as_str()?.to_string();
    (ver == VERSION).then(|| (ver, v["notes"].as_str().unwrap_or("").to_string()))
}

/// Removes the copy left over from the last update.
pub fn cleanup_old() {
    if let Ok(exe) = std::env::current_exe() {
        let (new, old) = side_files(&exe);
        let _ = std::fs::remove_file(new);
        for _ in 0..20 {
            if !old.exists() || std::fs::remove_file(&old).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn versions_compare_by_number() {
        assert!(is_newer("1.0.10", "1.0.9"));
        assert!(is_newer("v2.0.0", "1.9.9"));
        assert!(!is_newer("1.0.0", "1.0.0"));
        assert!(!is_newer("0.9.9", "1.0.0"));
    }
}
