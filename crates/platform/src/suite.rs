//! Detection and official GitHub Release 1-click installer for the Arklight Rust Companion Suite
//! (Arke, Argus, FrameRust).

use smooth_core::suite::{pick_installer_asset, Companion, CORE};
use std::path::PathBuf;

/// Live detection state for one Rust Suite companion app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompanionState {
    pub id: &'static str,
    pub installed: bool,
    pub exe: Option<PathBuf>,
}

/// Detect the installed executable of a companion app by id (`"arke"`, `"argus"`, `"framerust"`).
pub fn detect(id: &str) -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let pf = std::env::var_os("ProgramFiles").map(PathBuf::from);
    let candidates: Vec<PathBuf> = match id {
        "arke" => [
            local.as_ref().map(|d| d.join(r"Programs\Arke\arke.exe")),
            pf.as_ref().map(|d| d.join(r"Arke\arke.exe")),
        ]
        .into_iter()
        .flatten()
        .collect(),
        "argus" => [
            pf.as_ref().map(|d| d.join(r"Argus\argus.exe")),
            local.as_ref().map(|d| d.join(r"Programs\Argus\argus.exe")),
            local.as_ref().map(|d| d.join(r"Argus\argus.exe")),
        ]
        .into_iter()
        .flatten()
        .collect(),
        "framerust" => [
            local.as_ref().map(|d| d.join(r"Programs\FrameRust\frame-rust.exe")),
            local.as_ref().map(|d| d.join(r"Programs\FrameRust\FrameRust.exe")),
            pf.as_ref().map(|d| d.join(r"FrameRust\frame-rust.exe")),
            pf.as_ref().map(|d| d.join(r"FrameRust\FrameRust.exe")),
        ]
        .into_iter()
        .flatten()
        .collect(),
        _ => Vec::new(),
    };
    candidates.into_iter().find(|p| p.is_file())
}

/// Snapshot installed status for all Core Trio companions.
pub fn status_all() -> Vec<CompanionState> {
    CORE.iter()
        .map(|c| {
            let exe = detect(c.id);
            CompanionState { id: c.id, installed: exe.is_some(), exe }
        })
        .collect()
}

/// Download the latest official GitHub release installer for `id` and launch it.
/// Blocking: call off the UI thread.
pub fn install_companion(id: &str) -> std::result::Result<String, String> {
    let comp = Companion::by_id(id).ok_or_else(|| format!("Unknown companion: {id}"))?;
    let json = crate::web::get(&comp.api_latest_url())
        .map_err(|e| format!("Could not check {} release: {e}", comp.name))?;
    let asset = pick_installer_asset(comp.id, &json)
        .ok_or_else(|| format!("No Windows installer found in {}'s latest release", comp.name))?;
    let sum = asset.sum.as_deref().ok_or_else(|| format!("{}'s installer can't be checked, please get it from GitHub", comp.name))?;
    let bytes = crate::web::fetch(&asset.download_url, 160 << 20, |_| {})
        .map_err(|e| format!("Download failed for {}: {e}", comp.name))?;
    if bytes.len() as u64 != asset.size || crate::util::sha256(&bytes) != sum {
        return Err(format!("{}'s installer did not arrive intact, so it was not started", comp.name));
    }
    let dir = std::env::temp_dir().join("arklight-suite");
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not create temp dir: {e}"))?;
    let dest = dir.join(&asset.filename);
    std::fs::write(&dest, &bytes).map_err(|e| format!("Could not save installer: {e}"))?;
    crate::util::start(&dest.to_string_lossy(), "", false)
        .map_err(|e| format!("Could not launch {} installer: {}", comp.name, e.message()))?;
    Ok(format!("Launching {} {} installer…", comp.name, asset.tag))
}
