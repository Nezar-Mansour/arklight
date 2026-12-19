//! Automatic update checks and one-click in-app self-update via GitHub Releases.

use std::{
    fs::{self, File},
    io::{self, Read},
    path::PathBuf,
    process::Command as Process,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde_json::{Value, json};

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const LATEST_URL: &str = "https://api.github.com/repos/Nezar-Mansour/arklight/releases/latest";

#[derive(Clone, Debug, PartialEq)]
pub struct UpdateInfo {
    pub version: String,
    pub tag: String,
    pub html_url: String,
    pub download_url: Option<String>,
    pub notes: String,
}

#[derive(Default)]
struct UpdateStateFile {
    skipped_version: Option<String>,
    last_checked: u64,
}

fn state_path() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join(r"arklight\update_state.json"))
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn load_state() -> UpdateStateFile {
    let Some(path) = state_path() else {
        return UpdateStateFile::default();
    };
    let Ok(text) = fs::read_to_string(path) else {
        return UpdateStateFile::default();
    };
    let Ok(v) = serde_json::from_str::<Value>(&text) else {
        return UpdateStateFile::default();
    };
    UpdateStateFile {
        skipped_version: v["skipped_version"].as_str().map(ToString::to_string),
        last_checked: v["last_checked"].as_u64().unwrap_or(0),
    }
}

fn save_state(state: &UpdateStateFile) {
    let Some(path) = state_path() else { return };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let body = json!({
        "skipped_version": state.skipped_version,
        "last_checked": state.last_checked,
    });
    if let Ok(text) = serde_json::to_string_pretty(&body) {
        let _ = fs::write(path, format!("{text}\n"));
    }
}

fn parse_version(raw: &str) -> Option<((u64, u64, u64), bool)> {
    let s = raw.trim().strip_prefix(['v', 'V']).unwrap_or(raw.trim());
    let (core, is_pre) = match s.split_once('-') {
        Some((c, _)) => (c, true),
        None => (s, false),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some(((major, minor, patch), is_pre))
}

/// True when `remote` is strictly newer than `current` (semver `major.minor.patch`, stable > prerelease).
pub fn is_newer(remote: &str, current: &str) -> bool {
    let (Some((r_ver, r_pre)), Some((c_ver, c_pre))) = (parse_version(remote), parse_version(current)) else {
        return false;
    };
    r_ver > c_ver || (r_ver == c_ver && c_pre && !r_pre)
}

/// Parse a GitHub Releases API `latest` JSON payload into `UpdateInfo` if it is newer than `current`.
pub fn parse_release(v: &Value, current: &str) -> Option<UpdateInfo> {
    if v["draft"].as_bool() == Some(true) || v["prerelease"].as_bool() == Some(true) {
        return None;
    }
    let tag = v["tag_name"].as_str()?.trim().to_string();
    if !is_newer(&tag, current) {
        return None;
    }
    let version = tag.strip_prefix(['v', 'V']).unwrap_or(&tag).to_string();
    let html_url = v["html_url"].as_str()?.to_string();
    let download_url = v["assets"]
        .as_array()
        .and_then(|assets| {
            assets.iter().find(|a| {
                a["name"]
                    .as_str()
                    .is_some_and(|n| n.eq_ignore_ascii_case("arklight.exe"))
            })
        })
        .and_then(|a| a["browser_download_url"].as_str())
        .map(ToString::to_string);
    let raw_notes = v["body"].as_str().unwrap_or_default().trim();
    let notes = if raw_notes.is_empty() {
        "No release notes.".to_string()
    } else {
        raw_notes.to_string()
    };
    Some(UpdateInfo { version, tag, html_url, download_url, notes })
}

/// Check GitHub Releases for a newer version. When `force` is false, respects `skipped_version`.
/// Blocking: call off the UI thread.
pub fn check_latest(force: bool) -> Result<Option<UpdateInfo>, String> {
    let resp = ureq::get(LATEST_URL)
        .set("User-Agent", &format!("arklight/{CURRENT_VERSION}"))
        .set("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(8))
        .call()
        .map_err(|e| e.to_string())?;
    let json: Value = resp.into_json().map_err(|e| e.to_string())?;
    let mut state = load_state();
    state.last_checked = unix_now();
    save_state(&state);
    let Some(info) = parse_release(&json, CURRENT_VERSION) else {
        return Ok(None);
    };
    if !force && state.skipped_version.as_deref() == Some(info.version.as_str()) {
        return Ok(None);
    }
    Ok(Some(info))
}

pub fn skip_version(version: &str) {
    let mut state = load_state();
    state.skipped_version = Some(version.to_string());
    save_state(&state);
}

fn old_binary_path(exe: &std::path::Path) -> PathBuf {
    let file_name = exe
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "arklight.exe".into());
    exe.with_file_name(format!("{file_name}.old"))
}

fn new_binary_path(exe: &std::path::Path) -> PathBuf {
    let file_name = exe
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "arklight.exe".into());
    exe.with_file_name(format!("{file_name}.new"))
}

/// Remove a leftover `arklight.exe.old` from a previous self-update.
pub fn cleanup_old_binary() {
    let Ok(exe) = std::env::current_exe() else { return };
    let old = old_binary_path(&exe);
    if !old.exists() {
        return;
    }
    for _ in 0..4 {
        if fs::remove_file(&old).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

/// Download `arklight.exe` from the release asset, verify it, swap it in place, and relaunch.
/// Blocking: call off the UI thread. On `Ok(())`, caller should immediately quit.
pub fn install_update(info: &UpdateInfo) -> Result<(), String> {
    let url = info
        .download_url
        .as_deref()
        .ok_or_else(|| "Release is missing arklight.exe asset".to_string())?;
    if !(url.starts_with("https://github.com/") || url.starts_with("https://objects.githubusercontent.com/")) {
        return Err("Refusing unexpected download URL".into());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let new_path = new_binary_path(&exe);
    let old_path = old_binary_path(&exe);

    let resp = ureq::get(url)
        .set("User-Agent", &format!("arklight/{CURRENT_VERSION}"))
        .timeout(Duration::from_secs(60))
        .call()
        .map_err(|e| format!("Download failed: {e}"))?;

    let mut file = File::create(&new_path)
        .map_err(|_| "Can't write next to arklight.exe — please download from GitHub".to_string())?;
    let copy_res = io::copy(&mut resp.into_reader(), &mut file);
    drop(file);
    if let Err(e) = copy_res {
        let _ = fs::remove_file(&new_path);
        return Err(format!("Download interrupted: {e}"));
    }

    // Validate downloaded PE executable (size > 100 KB and MZ header).
    let meta = fs::metadata(&new_path).map_err(|e| {
        let _ = fs::remove_file(&new_path);
        e.to_string()
    })?;
    let mut magic = [0u8; 2];
    let magic_ok = File::open(&new_path)
        .and_then(|mut f| f.read_exact(&mut magic))
        .is_ok()
        && &magic == b"MZ";
    if meta.len() <= 100_000 || !magic_ok {
        let _ = fs::remove_file(&new_path);
        return Err("Downloaded file isn't a valid executable".into());
    }

    let _ = fs::remove_file(&old_path);
    if let Err(e) = fs::rename(&exe, &old_path) {
        let _ = fs::remove_file(&new_path);
        return Err(format!("Couldn't replace running exe ({e}) — download from GitHub"));
    }
    if let Err(e) = fs::rename(&new_path, &exe) {
        let _ = fs::rename(&old_path, &exe);
        let _ = fs::remove_file(&new_path);
        return Err(format!("Couldn't install new exe: {e}"));
    }

    Process::new(&exe)
        .args(["--after-update", "--show"])
        .spawn()
        .map_err(|e| format!("Updated, please reopen Arklight ({e})"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semver_versions() {
        assert!(is_newer("v0.6.0", "0.5.0"));
        assert!(is_newer("v0.10.0", "0.9.0"));
        assert!(is_newer("1.0.0", "0.99.99"));
        assert!(is_newer("v0.6.0", "0.6.0-rc.1"));
        assert!(!is_newer("v0.6.0", "0.6.0"));
        assert!(!is_newer("v0.5.9", "0.6.0"));
        assert!(!is_newer("v0.6.0-rc.1", "0.6.0"));
        assert!(!is_newer("not-a-version", "0.6.0"));
    }

    #[test]
    fn parses_github_release_and_extracts_exe_asset() {
        let release = json!({
            "tag_name": "v0.7.0",
            "html_url": "https://github.com/Nezar-Mansour/arklight/releases/tag/v0.7.0",
            "draft": false,
            "prerelease": false,
            "body": "  New features!  ",
            "assets": [
                {"name": "notes.txt", "browser_download_url": "https://github.com/Nezar-Mansour/arklight/releases/download/v0.7.0/notes.txt"},
                {"name": "arklight.exe", "browser_download_url": "https://github.com/Nezar-Mansour/arklight/releases/download/v0.7.0/arklight.exe"}
            ]
        });
        let info = parse_release(&release, "0.6.0").expect("should parse newer release");
        assert_eq!(info.version, "0.7.0");
        assert_eq!(info.tag, "v0.7.0");
        assert_eq!(info.notes, "New features!");
        assert_eq!(
            info.download_url.as_deref(),
            Some("https://github.com/Nezar-Mansour/arklight/releases/download/v0.7.0/arklight.exe")
        );

        assert!(parse_release(&release, "0.7.0").is_none());

        let mut draft = release.clone();
        draft["draft"] = json!(true);
        assert!(parse_release(&draft, "0.6.0").is_none());

        let mut pre = release;
        pre["prerelease"] = json!(true);
        assert!(parse_release(&pre, "0.6.0").is_none());
    }
}
