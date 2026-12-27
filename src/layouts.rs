//! Named Multi-Monitor Window Layouts (`layout` / `layouts` mode), persisted to
//! `%APPDATA%\arklight\layouts.json`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{Entry, Target, extras};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedWin {
    pub exe_name: String,
    pub title_hint: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub maximized: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowLayout {
    pub name: String,
    pub saved_at: i64,
    pub windows: Vec<SavedWin>,
}

pub fn query(lower: &str) -> Option<&str> {
    ["layouts", "layout", "workspaces", "workspace"].iter().find_map(|p| {
        lower
            .strip_prefix(p)
            .filter(|r| r.is_empty() || r.starts_with(' '))
            .map(str::trim)
    })
}

fn path() -> Option<PathBuf> {
    extras::data_file("layouts.json")
}

pub fn load_from(p: &Path) -> Vec<WindowLayout> {
    let Ok(text) = std::fs::read_to_string(p) else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<WindowLayout>>(&text).unwrap_or_default()
}

pub fn load() -> Vec<WindowLayout> {
    path().map(|p| load_from(&p)).unwrap_or_default()
}

fn save_to(p: &Path, list: &[WindowLayout]) -> Result<(), String> {
    let json = serde_json::to_string_pretty(list).map_err(|e| format!("Serialize error: {e}"))?;
    extras::write_data(p, &(json + "\n")).map_err(|e| format!("Could not save layouts: {e}"))
}

fn exe_basename(exe: &str) -> String {
    exe.rsplit(['\\', '/'])
        .next()
        .unwrap_or(exe)
        .trim()
        .to_ascii_lowercase()
}

/// Snapshot all visible desktop windows across every monitor under `name`.
pub fn save_current(name: &str) -> Result<usize, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Layout name cannot be empty".into());
    }
    let lister = smooth_shell::WindowLister::default();
    let live = lister.list();
    let mut windows = Vec::new();
    for w in live {
        if w.minimized || w.exe.is_empty() {
            continue;
        }
        let Some((x, y, width, height, maximized)) = smooth_shell::window_bounds(w.hwnd) else {
            continue;
        };
        windows.push(SavedWin {
            exe_name: exe_basename(&w.exe),
            title_hint: w.title.chars().take(80).collect(),
            x,
            y,
            w: width,
            h: height,
            maximized,
        });
    }
    if windows.is_empty() {
        return Err("No visible desktop windows to snapshot".into());
    }
    let count = windows.len();
    let p = path().ok_or_else(|| "APPDATA is not set".to_string())?;
    save_layout_in(
        &p,
        WindowLayout {
            name: name.to_string(),
            saved_at: smooth_platform::util::now(),
            windows,
        },
    )?;
    Ok(count)
}

fn save_layout_in(p: &Path, layout: WindowLayout) -> Result<(), String> {
    let mut all = load_from(p);
    all.retain(|l| !l.name.eq_ignore_ascii_case(&layout.name));
    all.insert(0, layout);
    all.truncate(32);
    save_to(p, &all)
}

/// Restore matching live windows to the bounds captured in `name`. Returns `(moved, saved_total)`.
pub fn apply(name: &str) -> Result<(usize, usize), String> {
    let all = load();
    let layout = all
        .iter()
        .find(|l| l.name.eq_ignore_ascii_case(name.trim()))
        .ok_or_else(|| format!("Layout '{name}' not found"))?;
    let lister = smooth_shell::WindowLister::default();
    let live = lister.list();
    let matches = match_windows(&layout.windows, &live);
    let mut moved = 0usize;
    for (saved, hwnd) in matches {
        if smooth_shell::restore_window_bounds(hwnd, saved.x, saved.y, saved.w, saved.h, saved.maximized) {
            moved += 1;
        }
    }
    Ok((moved, layout.windows.len()))
}

/// Match saved windows 1-to-1 against live windows by executable name, preferring matching titles.
fn match_windows<'a>(saved: &'a [SavedWin], live: &[smooth_shell::WindowInfo]) -> Vec<(&'a SavedWin, isize)> {
    let mut used = vec![false; live.len()];
    let mut pairs = Vec::new();
    for s in saved {
        let best = live
            .iter()
            .enumerate()
            .filter(|(i, w)| !used[*i] && exe_basename(&w.exe) == s.exe_name)
            .max_by_key(|(_, w)| title_similarity(&s.title_hint, &w.title))
            .map(|(i, w)| (i, w.hwnd));
        if let Some((idx, hwnd)) = best {
            used[idx] = true;
            pairs.push((s, hwnd));
        }
    }
    pairs
}

fn title_similarity(a: &str, b: &str) -> usize {
    let al = a.to_ascii_lowercase();
    let bl = b.to_ascii_lowercase();
    if al == bl {
        return 1000;
    }
    al.split_whitespace()
        .filter(|w| w.len() >= 3 && bl.contains(w))
        .count()
}

pub fn delete(name: &str) -> Result<(), String> {
    let p = path().ok_or_else(|| "APPDATA is not set".to_string())?;
    let mut all = load_from(&p);
    all.retain(|l| !l.name.eq_ignore_ascii_case(name.trim()));
    save_to(&p, &all)
}

pub fn entries(q: &str) -> Vec<Entry> {
    let mut out = Vec::new();
    let trimmed = q.trim();
    if let Some((_, rest)) = trimmed.split_once(' ').filter(|(word, _)| word.eq_ignore_ascii_case("save")) {
        let name = rest.trim();
        if !name.is_empty() {
            out.push(Entry {
                label: format!("Save current windows as '{name}'").into(),
                detail: "Snapshots open windows & positions across all monitors".into(),
                target: Target::LayoutSave(name.to_string()),
            });
        }
    }
    let all = load();
    let ql = trimmed.to_lowercase();
    let mut exact_exists = false;
    for l in &all {
        if l.name.eq_ignore_ascii_case(trimmed) {
            exact_exists = true;
        }
        if !ql.is_empty() && !ql.starts_with("save ") && !l.name.to_lowercase().contains(&ql) {
            continue;
        }
        let apps: Vec<String> = {
            let mut v: Vec<String> = l
                .windows
                .iter()
                .map(|w| w.exe_name.trim_end_matches(".exe").to_string())
                .collect();
            v.sort();
            v.dedup();
            v
        };
        let preview = if apps.len() > 4 {
            format!("{} +{}", apps[..4].join(", "), apps.len() - 4)
        } else {
            apps.join(", ")
        };
        out.push(Entry {
            label: format!("Apply layout: {}", l.name).into(),
            detail: format!("{} windows ({preview}) · Enter restores · Ctrl+Enter updates", l.windows.len()).into(),
            target: Target::LayoutApply { name: l.name.clone(), count: l.windows.len() },
        });
    }
    if !trimmed.is_empty() && !ql.starts_with("save ") && !exact_exists {
        out.push(Entry {
            label: format!("Save current windows as '{trimmed}'").into(),
            detail: "Snapshots every visible window's monitor & position".into(),
            target: Target::LayoutSave(trimmed.to_string()),
        });
    }
    if all.is_empty() && trimmed.is_empty() {
        for preset in ["Coding", "Gaming", "Focus"] {
            out.push(Entry {
                label: format!("Save current windows as '{preset}'").into(),
                detail: "Type 'layout save <name>' to create any custom multi-monitor layout".into(),
                target: Target::LayoutSave(preset.to_string()),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_reloads_and_matches_windows_one_to_one() {
        let dir = std::env::temp_dir().join(format!("arklight-layouts-{}", std::process::id()));
        let file = dir.join("layouts.json");
        let _ = std::fs::remove_dir_all(&dir);

        let w1 = SavedWin { exe_name: "code.exe".into(), title_hint: "arklight - Visual Studio Code".into(), x: 0, y: 0, w: 960, h: 1080, maximized: false };
        let w2 = SavedWin { exe_name: "code.exe".into(), title_hint: "notes - Visual Studio Code".into(), x: 960, y: 0, w: 960, h: 1080, maximized: false };
        save_layout_in(&file, WindowLayout { name: "Coding".into(), saved_at: 1, windows: vec![w1, w2] }).unwrap();
        let loaded = load_from(&file);
        assert_eq!(loaded.len(), 1);

        let live = vec![
            smooth_shell::WindowInfo { hwnd: 10, title: "notes - Visual Studio Code".into(), aumid: "".into(), exe: r"C:\VSCode\Code.exe".into(), pid: 1, minimized: false, monitor: 1 },
            smooth_shell::WindowInfo { hwnd: 20, title: "arklight - Visual Studio Code".into(), aumid: "".into(), exe: r"C:\VSCode\Code.exe".into(), pid: 2, minimized: false, monitor: 1 },
        ];
        let matched = match_windows(&loaded[0].windows, &live);
        assert_eq!(matched.len(), 2);
        assert_eq!(matched[0].1, 20, "matches arklight window first");
        assert_eq!(matched[1].1, 10, "matches notes window second");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
