//! Update checks via GitHub Releases. Fetching, checking and swapping the program is the shell's work.

use std::time::Duration;

use serde_json::{Value, json};
use smooth_shell::Release;

use crate::extras::{data_file, write_data};

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const LATEST_URL: &str = "https://api.github.com/repos/Nezar-Mansour/arklight/releases/latest";

#[derive(Clone, Debug, PartialEq)]
pub struct UpdateInfo {
    pub version: String,
    pub tag: String,
    pub html_url: String,
    pub notes: String,
    /// The program in it, if GitHub says enough about the file to check it.
    pub program: Option<Release>,
}

#[derive(Default)]
struct UpdateStateFile {
    skipped_version: Option<String>,
    last_checked: u64,
}

fn load_state() -> UpdateStateFile {
    let Some(path) = data_file("update_state.json") else {
        return UpdateStateFile::default();
    };
    let Ok(text) = std::fs::read_to_string(path) else {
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
    let Some(path) = data_file("update_state.json") else { return };
    let body = json!({
        "skipped_version": state.skipped_version,
        "last_checked": state.last_checked,
    });
    if let Ok(text) = serde_json::to_string_pretty(&body) {
        let _ = write_data(&path, &format!("{text}\n"));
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
    let raw_notes = v["body"].as_str().unwrap_or_default().trim();
    let notes = if raw_notes.is_empty() {
        "No release notes.".to_string()
    } else {
        raw_notes.to_string()
    };
    Some(UpdateInfo { version, tag, html_url, notes, program: smooth_shell::read_release(&v.to_string()) })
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
    state.last_checked = smooth_platform::util::now().max(0) as u64;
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

/// Fetch the new version, check it against the published SHA-256, try it, and swap it in. It starts when
/// this program ends, and if it does not get going the old one comes back.
/// Blocking: call off the UI thread. On `Ok(())`, caller should immediately quit.
pub fn install_update(info: &UpdateInfo) -> Result<(), String> {
    let program = info.program.as_ref().ok_or("this release can't be checked, please get it from GitHub")?;
    let trial = std::env::args().any(|a| a == "--try");
    smooth_shell::install_update(program, trial, "--after-update", |_| ())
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
                {"name": "arklight.exe", "size": 38_000_000, "digest": format!("sha256:{}", "ab".repeat(32)),
                 "url": "https://api.github.com/repos/Nezar-Mansour/arklight/releases/assets/1",
                 "browser_download_url": "https://github.com/Nezar-Mansour/arklight/releases/download/v0.7.0/arklight.exe"}
            ]
        });
        let info = parse_release(&release, "0.6.0").expect("should parse newer release");
        assert_eq!(info.version, "0.7.0");
        assert_eq!(info.tag, "v0.7.0");
        assert_eq!(info.notes, "New features!");
        let program = info.program.expect("a file that can be checked");
        assert_eq!(program.url, "https://github.com/Nezar-Mansour/arklight/releases/download/v0.7.0/arklight.exe");
        assert_eq!(program.sum, "ab".repeat(32));

        // Without a published checksum it is still announced, but never installed.
        let mut unchecked = release.clone();
        unchecked["assets"][1]["digest"] = json!(null);
        let info = parse_release(&unchecked, "0.6.0").expect("should still be announced");
        assert!(info.program.is_none() && install_update(&info).is_err());

        assert!(parse_release(&release, "0.7.0").is_none());

        let mut draft = release.clone();
        draft["draft"] = json!(true);
        assert!(parse_release(&draft, "0.6.0").is_none());

        let mut pre = release;
        pre["prerelease"] = json!(true);
        assert!(parse_release(&pre, "0.6.0").is_none());
    }
}
