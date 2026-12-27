//! Arklight Rust Companion Suite — the curated core trio of native Rust Windows apps that
//! supercharge Arklight's file search, task/process management, and live wallpapers.

use serde_json::Value;

/// One companion application in the Arklight Rust Suite.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Companion {
    pub id: &'static str,
    pub name: &'static str,
    pub role: &'static str,
    pub tagline: &'static str,
    pub repo: &'static str,
    pub unlocks: &'static str,
}

/// Core recommended Rust companions shipped alongside Arklight.
pub const CORE: [Companion; 3] = [
    Companion {
        id: "arke",
        name: "Arke",
        role: "File Explorer",
        tagline: "GPU-accelerated Rust file manager with instant PC-wide search, split panes & archive browsing",
        repo: "Koimsurai/Arke",
        unlocks: "Powers instant file search, arke mode, Save popover tabs & Show in Arke",
    },
    Companion {
        id: "argus",
        name: "Argus",
        role: "Task Manager",
        tagline: "Native Rust task manager with 30-day telemetry, temps, file locks & process tree control",
        repo: "Ray-lea/Argus",
        unlocks: "Powers ps / kill process mode, live CPU/RAM inspection & process tree management",
    },
    Companion {
        id: "framerust",
        name: "FrameRust",
        role: "Live Wallpapers",
        tagline: "Lightweight Rust live wallpaper engine supporting video, web & Steam Wallpaper Engine scenes",
        repo: "aliumutidiz/frame-rust",
        unlocks: "Replaces heavy Wallpaper Engine with ultra-low RAM live wallpapers that auto-pause in games",
    },
];

impl Companion {
    pub fn by_id(id: &str) -> Option<Companion> {
        CORE.iter().copied().find(|c| c.id.eq_ignore_ascii_case(id))
    }

    pub fn github_url(self) -> String {
        format!("https://github.com/{}", self.repo)
    }

    pub fn releases_url(self) -> String {
        format!("https://github.com/{}/releases/latest", self.repo)
    }

    pub fn api_latest_url(self) -> String {
        format!("https://api.github.com/repos/{}/releases/latest", self.repo)
    }
}

/// Resolved downloadable installer asset from a companion's official GitHub release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompanionAsset {
    pub tag: String,
    pub filename: String,
    pub download_url: String,
    pub size: u64,
    /// SHA-256 in small hexadecimal letters, if GitHub gives one.
    pub sum: Option<String>,
}

/// Pick the best x64 Windows installer (`.exe` / `.msi`) from a GitHub Releases API JSON payload.
pub fn pick_installer_asset(id: &str, json: &str) -> Option<CompanionAsset> {
    let v: Value = serde_json::from_str(json).ok()?;
    let tag = v["tag_name"].as_str()?.trim().to_string();
    let assets = v["assets"].as_array()?;
    let mut best: Option<(i32, CompanionAsset)> = None;
    for a in assets {
        let Some(name) = a["name"].as_str() else { continue };
        let Some(url) = a["browser_download_url"].as_str() else { continue };
        if !url.starts_with("https://github.com/") {
            continue;
        }
        let low = name.to_ascii_lowercase();
        if low.contains("arm64") || low.contains("aarch64") || low.ends_with(".sha256") || low.ends_with(".minisig") || low.ends_with(".sig") || low.ends_with(".pdb") {
            continue;
        }
        let score = score_asset(id, &low);
        if score <= 0 {
            continue;
        }
        let cand = CompanionAsset {
            tag: tag.clone(),
            filename: name.to_string(),
            download_url: url.to_string(),
            size: a["size"].as_u64().unwrap_or(0),
            sum: a["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).map(str::to_ascii_lowercase),
        };
        if best.as_ref().is_none_or(|(s, _)| score > *s) {
            best = Some((score, cand));
        }
    }
    best.map(|(_, a)| a)
}

fn score_asset(id: &str, low: &str) -> i32 {
    match id {
        "arke" => {
            if low == "arke-setup.exe" {
                100
            } else if low.ends_with("-setup.exe") && !low.contains("arm") {
                90
            } else if low == "arke.exe" {
                50
            } else {
                0
            }
        }
        "argus" => {
            if low.contains("x64") && low.ends_with("-setup.exe") {
                100
            } else if low.ends_with("-setup.exe") {
                80
            } else if low.contains("x64") && low.ends_with(".exe") {
                50
            } else {
                0
            }
        }
        "framerust" => {
            if low.contains("win64") && low.ends_with(".msi") {
                100
            } else if low.ends_with(".msi") {
                85
            } else if low.contains("win64") && low.ends_with(".exe") {
                70
            } else {
                0
            }
        }
        _ => {
            if low.ends_with("-setup.exe") || low.ends_with(".msi") {
                80
            } else if low.ends_with(".exe") {
                40
            } else {
                0
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_exact_x64_windows_installers_and_skips_arm64_and_sigs() {
        let arke_json = r#"{
            "tag_name": "v0.15.1",
            "assets": [
                {"name": "arke-arm64-setup.exe", "browser_download_url": "https://github.com/Koimsurai/Arke/releases/download/v0.15.1/arke-arm64-setup.exe", "size": 100},
                {"name": "arke-setup.exe.sha256", "browser_download_url": "https://github.com/Koimsurai/Arke/releases/download/v0.15.1/arke-setup.exe.sha256", "size": 64},
                {"name": "arke-setup.exe", "browser_download_url": "https://github.com/Koimsurai/Arke/releases/download/v0.15.1/arke-setup.exe", "size": 12000000, "digest": "sha256:55E8D525"}
            ]
        }"#;
        let a = pick_installer_asset("arke", arke_json).unwrap();
        assert_eq!(a.filename, "arke-setup.exe");
        assert_eq!(a.sum.as_deref(), Some("55e8d525"));

        let argus_json = r#"{
            "tag_name": "v0.9.2",
            "assets": [
                {"name": "Argus_0.9.2_arm64-setup.exe", "browser_download_url": "https://github.com/Ray-lea/Argus/releases/download/v0.9.2/Argus_0.9.2_arm64-setup.exe", "size": 100},
                {"name": "Argus_0.9.2_x64-setup.exe", "browser_download_url": "https://github.com/Ray-lea/Argus/releases/download/v0.9.2/Argus_0.9.2_x64-setup.exe", "size": 15000000}
            ]
        }"#;
        let g = pick_installer_asset("argus", argus_json).unwrap();
        assert_eq!(g.filename, "Argus_0.9.2_x64-setup.exe");
        assert_eq!(g.sum, None);

        let frame_json = r#"{
            "tag_name": "v3.4.0",
            "assets": [
                {"name": "frame-rust-v3.4.0-win64-portable.zip", "browser_download_url": "https://github.com/aliumutidiz/frame-rust/releases/download/v3.4.0/frame-rust-v3.4.0-win64-portable.zip", "size": 100},
                {"name": "frame-rust-v3.4.0-win64-setup.msi", "browser_download_url": "https://github.com/aliumutidiz/frame-rust/releases/download/v3.4.0/frame-rust-v3.4.0-win64-setup.msi", "size": 9000000}
            ]
        }"#;
        let f = pick_installer_asset("framerust", frame_json).unwrap();
        assert_eq!(f.filename, "frame-rust-v3.4.0-win64-setup.msi");
    }
}
