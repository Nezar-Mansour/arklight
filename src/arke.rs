//! Arke v0.14.0 integration API client (`arke.exe --api -`).

use std::{
    io::Write,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command as Process, Stdio},
};

use serde_json::{Value, json};

use crate::{Entry, Target, extras};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Locations Arke v0.14.0 can display in a tab or pane.
#[derive(Clone, Debug, PartialEq)]
pub enum ArkeLocation {
    Folder(PathBuf),
    Archive { path: PathBuf, inside: String },
    Remote(String),
}

impl ArkeLocation {
    pub fn label(&self) -> String {
        match self {
            ArkeLocation::Folder(p) => p
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| p.display().to_string()),
            ArkeLocation::Archive { path, inside } => {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| path.display().to_string());
                if inside.is_empty() {
                    name
                } else {
                    format!("{name} / {inside}")
                }
            }
            ArkeLocation::Remote(url) => url.clone(),
        }
    }

    pub fn detail(&self) -> String {
        match self {
            ArkeLocation::Folder(p) => p.display().to_string(),
            ArkeLocation::Archive { path, inside } => {
                if inside.is_empty() {
                    format!("Archive · {}", path.display())
                } else {
                    format!("Archive · {}\\{}", path.display(), inside.replace('/', "\\"))
                }
            }
            ArkeLocation::Remote(_) => "Remote location".into(),
        }
    }

    /// Path string sent to Arke's `open` command.
    pub fn open_arg(&self) -> String {
        match self {
            ArkeLocation::Folder(p) => p.display().to_string(),
            ArkeLocation::Archive { path, inside } => archive_open_path(path, inside),
            ArkeLocation::Remote(url) => url.clone(),
        }
    }
}

/// Snapshot of Arke's current selection (active pane) and open tab locations.
#[derive(Clone, Debug, Default)]
pub struct ArkeState {
    pub selection: Vec<PathBuf>,
    pub tabs: Vec<ArkeLocation>,
}

pub fn arke_exe() -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(r"Programs\Arke\arke.exe");
    p.exists().then_some(p)
}

/// Whether `path` has an archive extension that Arke v0.14.0 can browse as a folder.
pub fn is_archive(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "zst" | "iso" | "cab"
    )
}

/// Format an archive path with a trailing backslash (or `\<inside>`) so Arke opens it as a folder.
pub fn archive_open_path(path: &Path, inside: &str) -> String {
    let base = path.display().to_string();
    let trimmed_base = base.trim_end_matches(['\\', '/']);
    let trimmed_inside = inside.trim_matches(['\\', '/']).replace('/', "\\");
    if trimmed_inside.is_empty() {
        format!("{trimmed_base}\\")
    } else {
        format!("{trimmed_base}\\{trimmed_inside}")
    }
}

/// One request to Arke's integration API (`arke.exe --api -`). Blocking: call off the UI thread.
pub fn api(request: Value) -> Option<Value> {
    let mut child = Process::new(arke_exe()?)
        .args(["--api", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .ok()?;
    child.stdin.take()?.write_all(request.to_string().as_bytes()).ok()?;
    serde_json::from_slice(&child.wait_with_output().ok()?.stdout).ok()
}

/// Open a folder in Arke (optionally in a new tab), falling back to File Explorer.
pub fn open_folder(path: &Path, new_tab: bool) -> bool {
    let ok = api(json!({
        "v": 1,
        "cmd": "open",
        "path": path.display().to_string(),
        "new_tab": new_tab,
    }))
    .is_some_and(|r| r["ok"] == true);
    if !ok {
        let _ = Process::new("explorer.exe").arg(path).spawn();
    }
    ok
}

/// Reveal a file (or archive file without trailing backslash) selected inside its parent folder in Arke.
pub fn reveal_file(path: &Path, new_tab: bool) -> bool {
    let ok = api(json!({
        "v": 1,
        "cmd": "open",
        "path": path.display().to_string(),
        "new_tab": new_tab,
    }))
    .is_some_and(|r| r["ok"] == true);
    if !ok {
        let _ = Process::new("explorer.exe").arg(format!("/select,{}", path.display())).spawn();
    }
    ok
}

/// Open an archive as a browsable folder in Arke v0.14.0 (`pack.zip\`).
pub fn open_archive_as_folder(path: &Path, new_tab: bool) -> bool {
    let target = archive_open_path(path, "");
    let ok = api(json!({
        "v": 1,
        "cmd": "open",
        "path": target,
        "new_tab": new_tab,
    }))
    .is_some_and(|r| r["ok"] == true);
    if !ok {
        if let Some(exe) = arke_exe() {
            let _ = Process::new(exe).arg(path).spawn();
        } else {
            let _ = Process::new("explorer.exe").arg(path).spawn();
        }
    }
    ok
}

/// Open any `ArkeLocation` (folder, archive folder, or FTP/SFTP/WebDAV remote) in Arke.
pub fn open_location(loc: &ArkeLocation, new_tab: bool) -> bool {
    let target = loc.open_arg();
    let ok = api(json!({
        "v": 1,
        "cmd": "open",
        "path": target,
        "new_tab": new_tab,
    }))
    .is_some_and(|r| r["ok"] == true);
    if !ok {
        match loc {
            ArkeLocation::Folder(p) => {
                let _ = Process::new("explorer.exe").arg(p).spawn();
            }
            ArkeLocation::Archive { path, .. } => {
                if let Some(exe) = arke_exe() {
                    let _ = Process::new(exe).arg(path).spawn();
                }
            }
            ArkeLocation::Remote(_) => {}
        }
    }
    ok
}

pub fn run_command(id: &str) {
    let _ = api(json!({"v": 1, "cmd": "run", "id": id}));
}

/// Open a new Arke window searching the whole PC for `query` (`arke.exe --search <query>`).
pub fn open_search_window(query: &str) {
    if let Some(exe) = arke_exe() {
        let _ = Process::new(exe).args(["--search", query]).spawn();
    }
}

/// Fetch Arke's current active-pane selection and open tabs.
pub fn state(include_selection: bool) -> ArkeState {
    let Some(reply) = api(json!({"v": 1, "cmd": "state", "selection": include_selection})) else {
        return ArkeState::default();
    };
    parse_state(&reply)
}

fn parse_location(loc: &Value) -> Option<ArkeLocation> {
    match loc["kind"].as_str()? {
        "folder" => Some(ArkeLocation::Folder(PathBuf::from(loc["path"].as_str()?))),
        "archive" => Some(ArkeLocation::Archive {
            path: PathBuf::from(loc["path"].as_str()?),
            inside: loc["inside"].as_str().unwrap_or_default().to_string(),
        }),
        "remote" => Some(ArkeLocation::Remote(loc["url"].as_str()?.to_string())),
        _ => None,
    }
}

pub fn parse_state(reply: &Value) -> ArkeState {
    let mut selection = Vec::new();
    let mut tabs = Vec::new();
    let Some(windows) = reply["windows"].as_array() else {
        return ArkeState::default();
    };
    for win in windows {
        let win_active = win["active"].as_bool() == Some(true);
        for tab in win["tabs"].as_array().into_iter().flatten() {
            let tab_active = tab["active"].as_bool() == Some(true);
            for pane in tab["panes"].as_array().into_iter().flatten() {
                let pane_active = pane["active"].as_bool() == Some(true);
                if let Some(loc) = parse_location(&pane["location"]) {
                    if !tabs.contains(&loc) {
                        tabs.push(loc);
                    }
                }
                if win_active && tab_active && pane_active {
                    for s in pane["selection"].as_array().into_iter().flatten() {
                        if selection.len() >= 10 {
                            break;
                        }
                        let Some(path_str) = s.as_str() else { continue };
                        let lower = path_str.to_ascii_lowercase();
                        if lower.starts_with("ftp://")
                            || lower.starts_with("sftp://")
                            || lower.starts_with("http://")
                            || lower.starts_with("https://")
                        {
                            continue;
                        }
                        selection.push(PathBuf::from(path_str));
                    }
                }
            }
        }
    }
    ArkeState { selection, tabs }
}

fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.;
    const MB: f64 = 1024. * 1024.;
    const GB: f64 = 1024. * 1024. * 1024.;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

pub fn search(query: &str) -> Vec<Entry> {
    let reply = api(json!({"v": 1, "cmd": "search", "query": query, "limit": 80, "scope": "computer"}));
    let Some(hits) = reply.as_ref().and_then(|r| r["hits"].as_array()) else {
        return Vec::new();
    };
    hits.iter()
        .filter(|h| !h["path"].as_str().is_some_and(extras::is_noise))
        .take(8)
        .filter_map(|h| {
            let path = PathBuf::from(h["path"].as_str()?);
            let label = path.file_name()?.to_string_lossy().to_string();
            let parent = path.parent().map(|p| p.display().to_string()).unwrap_or_default();
            let is_dir = h["is_dir"].as_bool() == Some(true);
            let detail = match (!is_dir, h["size"].as_u64()) {
                (true, Some(sz)) if !parent.is_empty() => format!("{} · {parent}", format_size(sz)),
                (true, Some(sz)) => format_size(sz),
                _ => parent,
            };
            let target = if is_dir { Target::Folder(path) } else { Target::Open(path) };
            Some(Entry { label: label.into(), detail: detail.into(), target })
        })
        .collect()
}

pub fn commands() -> Vec<Entry> {
    let reply = api(json!({"v": 1, "cmd": "commands"}));
    let Some(cmds) = reply.as_ref().and_then(|r| r["commands"].as_array()) else {
        return Vec::new();
    };
    cmds.iter()
        .filter_map(|c| {
            Some(Entry {
                label: format!("Arke: {}", c["name"].as_str()?).into(),
                detail: "Arke command".into(),
                target: Target::ArkeCommand(c["id"].as_str()?.to_string()),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_archive_extensions() {
        assert!(is_archive(Path::new(r"C:\tmp\pack.zip")));
        assert!(is_archive(Path::new(r"C:\tmp\backup.7Z")));
        assert!(is_archive(Path::new(r"C:\tmp\data.tar.gz")));
        assert!(is_archive(Path::new(r"C:\tmp\disk.iso")));
        assert!(!is_archive(Path::new(r"C:\tmp\notes.txt")));
        assert!(!is_archive(Path::new(r"C:\tmp\noext")));
    }

    #[test]
    fn formats_archive_open_paths_with_trailing_backslash() {
        assert_eq!(archive_open_path(Path::new(r"C:\docs\pack.zip"), ""), r"C:\docs\pack.zip\");
        assert_eq!(
            archive_open_path(Path::new(r"C:\docs\pack.zip"), "photos/2024"),
            r"C:\docs\pack.zip\photos\2024"
        );
        assert_eq!(
            archive_open_path(Path::new(r"C:\docs\pack.zip\"), r"\sub\"),
            r"C:\docs\pack.zip\sub"
        );
    }

    #[test]
    fn parses_v014_state_with_folder_archive_remote_and_selection() {
        let reply = json!({
            "v": 1,
            "windows": [{
                "hwnd": "0x1",
                "active": true,
                "tabs": [
                    {
                        "active": true,
                        "panes": [
                            {
                                "active": true,
                                "location": {"kind": "folder", "path": r"D:\Work"},
                                "selection": [r"D:\Work\report.pdf", "ftp://user@host/file.txt"]
                            },
                            {
                                "active": false,
                                "location": {"kind": "archive", "path": r"D:\pack.zip", "inside": "photos/2024"},
                                "selection": []
                            }
                        ]
                    },
                    {
                        "active": false,
                        "panes": [
                            {"active": true, "location": {"kind": "remote", "url": "ftp://example.com/pub"}, "selection": []},
                            {"active": false, "location": {"kind": "home"}, "selection": []},
                            {"active": false, "location": {"kind": "future_kind", "foo": 1}, "selection": []}
                        ]
                    }
                ]
            }]
        });
        let st = parse_state(&reply);
        assert_eq!(st.selection, vec![PathBuf::from(r"D:\Work\report.pdf")]);
        assert_eq!(
            st.tabs,
            vec![
                ArkeLocation::Folder(PathBuf::from(r"D:\Work")),
                ArkeLocation::Archive { path: PathBuf::from(r"D:\pack.zip"), inside: "photos/2024".into() },
                ArkeLocation::Remote("ftp://example.com/pub".into()),
            ]
        );
    }
}
