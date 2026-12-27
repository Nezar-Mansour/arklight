//! What the launcher can find without asking anybody: apps, commands, emoji. Also how rows are ranked,
//! labelled and put into sections.

use std::{
    os::windows::process::CommandExt,
    process::{Command as Process, Stdio},
};

use gpui::{Hsla, SharedString, hsla};
use gpui_component::IconName;
use nucleo_matcher::{
    Config, Matcher,
    pattern::{CaseMatching, Normalization, Pattern},
};
use serde_json::Value;

use crate::{CREATE_NO_WINDOW, Entry, Target, arke, extensions, extras, integrations, shell_modes, updater};

/// Every app in the Start menu, Store apps included, from Windows' own list (`Get-StartApps`).
/// Blocking (about a second): call off the UI thread.
pub(crate) fn installed_apps() -> Vec<Entry> {
    let out = Process::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "[Console]::OutputEncoding=[Text.Encoding]::UTF8; Get-StartApps | ConvertTo-Json -Compress",
        ])
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    out.map(|o| parse_start_apps(&o.stdout)).unwrap_or_default()
}

pub(crate) fn parse_start_apps(json: &[u8]) -> Vec<Entry> {
    let Ok(Value::Array(apps)) = serde_json::from_slice::<Value>(json) else {
        return Vec::new();
    };
    let mut entries: Vec<Entry> = apps
        .iter()
        .filter_map(|a| {
            let name = a["Name"].as_str()?;
            if name.to_lowercase().contains("uninstall") {
                return None;
            }
            Some(Entry {
                label: name.to_string().into(),
                detail: "Application".into(),
                target: Target::App(a["AppID"].as_str()?.to_string()),
            })
        })
        .collect();
    entries.sort_by(|a, b| a.label.cmp(&b.label));
    entries.dedup_by(|a, b| a.label.eq_ignore_ascii_case(&b.label));
    entries
}

/// How directly `label` answers `query`: 3 exact, 2 prefix, 1 a word starts with it, 0 fuzzy only.
pub(crate) fn tier(label: &str, query: &str) -> u8 {
    let (l, q) = (label.to_lowercase(), query.trim().to_lowercase());
    if l == q {
        3
    } else if l.starts_with(&q) {
        2
    } else if l.split([' ', '-', '_', '.', ':']).any(|w| w.starts_with(&q)) {
        1
    } else {
        0
    }
}

/// Best matches of `query` in `entries` with their tier: direct matches first, then fuzzy score + frecency bonus.
pub(crate) fn rank(query: &str, entries: &[Entry], limit: usize, frecency: Option<&extras::Frecency>) -> Vec<(Entry, u8)> {
    let pattern = Pattern::parse(query, CaseMatching::Ignore, Normalization::Smart);
    let mut matcher = Matcher::new(Config::DEFAULT);
    let mut buf = Vec::new();
    let mut hits: Vec<(Entry, u8, u32)> = entries
        .iter()
        .filter_map(|e| {
            let mut best: Option<(u8, u32)> = pattern
                .score(nucleo_matcher::Utf32Str::new(&e.label, &mut buf), &mut matcher)
                .map(|score| (tier(&e.label, query), score));
            if let Target::Extension(ext) = &e.target {
                for kw in &ext.keywords {
                    if let Some(score) =
                        pattern.score(nucleo_matcher::Utf32Str::new(kw, &mut buf), &mut matcher)
                    {
                        let cand = (tier(kw, query), score);
                        if best.is_none_or(|b| cand > b) {
                            best = Some(cand);
                        }
                    }
                }
            }
            let (t, score) = best?;
            let bonus = frecency.map(|f| f.bonus(e.label.as_ref())).unwrap_or(0);
            Some((e.clone(), t, score.saturating_add(bonus)))
        })
        .collect();
    hits.sort_by_key(|h| std::cmp::Reverse((h.1, h.2)));
    hits.into_iter().take(limit).map(|(e, t, _)| (e, t)).collect()
}

pub(crate) fn system_entries() -> Vec<Entry> {
    let mut entries: Vec<Entry> = extras::System::ALL
        .iter()
        .map(|(cmd, name)| Entry { label: (*name).into(), detail: "System".into(), target: Target::System(*cmd) })
        .collect();
    let mode = |label: &str, detail: &str, prefix: &'static str| Entry {
        label: label.to_string().into(),
        detail: detail.to_string().into(),
        target: Target::Mode(prefix),
    };
    entries.push(mode("Switch window", "Type win and a title", "win "));
    entries.push(mode("Clipboard history", "Type clip", "clip "));
    entries.push(mode("Snippets", "Type ; and a name", ";"));
    entries.push(mode("Emoji & textmoji", "Type : and a word", ":"));
    entries.push(mode("Screenshots", "Type ss or screenshots · multi-select & drag-out", "screenshots "));
    entries.push(mode("Convert currency & units", "Type 100 usd to eur, or 5 km in mi", "100 usd to eur"));
    entries.push(mode("Launcher transparency & glass", "Type glass, fade, or glass 30 to adjust opacity", "glass "));
    entries.push(Entry {
        label: "Center launcher window".into(),
        detail: "Reset moved window back to the center of your screen".into(),
        target: Target::ResetLauncherPosition,
    });
    entries.extend(shell_modes::catalog_entries());
    entries.push(mode("Arke tabs & selection", "Type arke to jump to open tabs, archives & selection", "arke "));
    entries.push(mode("Processes", "Type ps, ps mem, ps group or ps chrome", "ps "));
    if integrations::rust_torrent_exe().is_some() {
        entries.push(mode("Torrents", "Type tor or torrent to view and control rustTorrent", "tor "));
    }
    if let Some(dir) = extensions::ensure_extensions_dir() {
        entries.push(Entry {
            label: "Open Extensions Folder".into(),
            detail: dir.display().to_string().into(),
            target: Target::Folder(dir),
        });
    }
    entries.push(Entry {
        label: "Reload Extensions".into(),
        detail: "Reload JSON script extensions from disk".into(),
        target: Target::ReloadExtensions,
    });
    if let Some(path) = extras::snippets_path() {
        entries.push(Entry { label: "Edit snippets".into(), detail: path.display().to_string().into(), target: Target::Open(path) });
    }
    entries.push(Entry {
        label: "Check for updates".into(),
        detail: format!("Currently v{}", updater::CURRENT_VERSION).into(),
        target: Target::CheckUpdate,
    });
    entries.push(Entry { label: "Quit Arklight".into(), detail: "Arklight".into(), target: Target::Quit });
    entries
}

/// How a row looks: its tag on the right, its icon and the tint of its icon chip.
pub(crate) fn kind(e: &Entry) -> (&'static str, IconName, Hsla) {
    let tint = |h: f32| hsla(h / 360., 0.75, 0.62, 1.);
    match &e.target {
        Target::App(_) => ("Application", IconName::SquareTerminal, tint(222.)),
        Target::Folder(_) => ("Folder", IconName::Folder, tint(40.)),
        Target::Open(p) if arke::is_archive(p) => ("Archive", IconName::FolderOpen, tint(28.)),
        Target::Open(_) => ("File", IconName::File, tint(32.)),
        Target::ArkeCommand(_) => ("Arke", IconName::Search, tint(265.)),
        Target::ArkeLocation(arke::ArkeLocation::Archive { .. }) => ("Archive", IconName::FolderOpen, tint(265.)),
        Target::ArkeLocation(arke::ArkeLocation::Remote(_)) => ("Remote", IconName::Network, tint(200.)),
        Target::ArkeLocation(arke::ArkeLocation::Folder(_)) => ("Tab", IconName::Folder, tint(265.)),
        Target::Calc { .. } => ("Copy", IconName::Copy, tint(150.)),
        Target::Snippet { .. } => ("Snippet", IconName::FileText, tint(170.)),
        Target::Paste(_) => ("Emoji", IconName::Star, tint(48.)),
        Target::WebSearch { .. } | Target::OpenUrl(_) => ("Web", IconName::Globe, tint(190.)),
        Target::Window(..) => ("Window", IconName::PanelLeft, tint(330.)),
        Target::System(_) | Target::Quit => ("System", IconName::Settings, hsla(0., 0., 0.7, 1.)),
        Target::Mode(prefix) => match *prefix {
            "shell " => ("Shell", IconName::Settings, tint(215.)),
            "suite " => ("Suite", IconName::Plus, tint(165.)),
            "note " => ("Notes", IconName::FileText, tint(45.)),
            "layout " => ("Layout", IconName::LayoutDashboard, tint(250.)),
            "shelf " => ("Shelf", IconName::Folder, tint(185.)),
            "chat " => ("AI Chat", IconName::Bot, tint(265.)),
            "vol " => ("Audio", IconName::Bell, tint(200.)),
            "quick " => ("Quick", IconName::PanelLeft, tint(190.)),
            "pick " => ("Color", IconName::Eye, tint(330.)),
            "usage " => ("Usage", IconName::Cpu, tint(265.)),
            "timer " => ("Timer", IconName::RefreshCw, tint(38.)),
            "todo " => ("Todo", IconName::Check, tint(145.)),
            "otp " => ("2FA", IconName::Bell, tint(150.)),
            "media " => ("Media", IconName::Play, tint(340.)),
            "clip " => ("Clip", IconName::Copy, tint(155.)),
            "win " => ("Windows", IconName::PanelLeft, tint(320.)),
            "screenshots " => ("Shots", IconName::Eye, tint(290.)),
            "glass " => ("Glass", IconName::Eye, tint(205.)),
            "arke " => ("Arke", IconName::Folder, tint(265.)),
            "ps " => ("Argus", IconName::Cpu, tint(8.)),
            "tor " => ("Torrent", IconName::Network, tint(195.)),
            ";" => ("Snippets", IconName::FileText, tint(170.)),
            ":" => ("Emoji", IconName::Star, tint(48.)),
            _ => ("Tool", IconName::Globe, tint(210.)),
        },
        Target::Run(..) => ("LLM", IconName::Cpu, tint(280.)),
        Target::Post(..) => ("PhoneBox", IconName::Bell, tint(160.)),
        Target::Game(..) => ("Game", IconName::SquareTerminal, tint(10.)),
        Target::Project(_) => ("Project", IconName::Folder, tint(200.)),
        Target::Ask(_) => ("Ask", IconName::Bot, tint(280.)),
        Target::Process(..) => ("Process", IconName::Cpu, tint(0.)),
        Target::Torrent(_) | Target::LaunchRustTorrent => ("Torrent", IconName::Network, tint(195.)),
        Target::Extension(_) => ("Extension", IconName::SquareTerminal, tint(175.)),
        Target::ReloadExtensions => ("Arklight", IconName::RefreshCw, tint(175.)),
        Target::ShellModule { enabled: true, .. } => ("ON", IconName::Check, tint(145.)),
        Target::ShellModule { enabled: false, .. } => ("OFF", IconName::Ban, hsla(0., 0., 0.55, 1.)),
        Target::ShellPanel(_) => ("Panel", IconName::PanelLeft, tint(215.)),
        Target::ShellCmd { .. } => ("Shell", IconName::Settings, tint(215.)),
        Target::StashItem(item) => match &item.kind {
            smooth_shell::StashKind::Image(_) => ("Image", IconName::Eye, tint(300.)),
            smooth_shell::StashKind::Files(_) => ("Files", IconName::Folder, tint(40.)),
            smooth_shell::StashKind::Code { .. } => ("2FA", IconName::Bell, tint(150.)),
            smooth_shell::StashKind::Text(_) if item.color().is_some() => ("Color", IconName::Copy, tint(330.)),
            smooth_shell::StashKind::Text(_) if item.pinned => ("Pinned", IconName::StarFill, tint(48.)),
            smooth_shell::StashKind::Text(_) if item.link().is_some() => ("Link", IconName::Globe, tint(190.)),
            smooth_shell::StashKind::Text(_) => ("Clip", IconName::Copy, tint(150.)),
        },
        Target::Update(..) => ("Update", IconName::RefreshCw, tint(145.)),
        Target::CheckUpdate => ("Arklight", IconName::RefreshCw, tint(232.)),
        Target::SetLauncherOpacity(_) => {
            if e.detail.as_ref().starts_with("Active") {
                ("ON", IconName::Check, tint(145.))
            } else {
                ("Glass", IconName::Eye, tint(205.))
            }
        }
        Target::ResetLauncherPosition => ("Window", IconName::Maximize, tint(215.)),
        Target::SuiteApp { installed: true, .. } => ("Installed", IconName::Check, tint(145.)),
        Target::SuiteApp { installed: false, .. } | Target::SuiteInstallAll | Target::SuitePrompt => {
            ("Suite", IconName::Plus, tint(165.))
        }
        Target::NoteAdd(_) => ("Add Note", IconName::Plus, tint(45.)),
        Target::NoteLine { text, .. } => {
            if text.starts_with("- [x] ") || text.starts_with("- [X] ") {
                ("Done", IconName::Check, tint(145.))
            } else {
                ("Note", IconName::FileText, tint(45.))
            }
        }
        Target::LayoutSave(_) => ("Save", IconName::Plus, tint(250.)),
        Target::LayoutApply { .. } => ("Layout", IconName::LayoutDashboard, tint(250.)),
    }
}

/// Raycast-style sections: the best row as "Top hit", then the rest by kind.
pub(crate) fn sections(shown: Vec<Entry>, mode: Option<&'static str>) -> Vec<(SharedString, Vec<Entry>)> {
    if let Some(title) = mode {
        return if shown.is_empty() { Vec::new() } else { vec![(title.into(), shown)] };
    }
    let mut rows = shown.into_iter();
    let Some(top) = rows.next() else { return Vec::new() };
    let rest: Vec<Entry> = rows.collect();
    let mut out: Vec<(SharedString, Vec<Entry>)> = vec![("Top hit".into(), vec![top])];
    const ORDER: [(&str, &str); 28] = [
        ("Update", "Update"),
        ("Suite", "Rust Suite"),
        ("Installed", "Rust Suite"),
        ("Ask", "Ask"),
        ("Copy", "Calculator"),
        ("Application", "Applications"),
        ("Game", "Games"),
        ("Extension", "Extensions"),
        ("Panel", "Shell"),
        ("Shell", "Shell"),
        ("ON", "Shell"),
        ("OFF", "Shell"),
        ("Layout", "Layouts"),
        ("Note", "Scratchpad"),
        ("LLM", "Commands"),
        ("Arke", "Commands"),
        ("System", "Commands"),
        ("Arklight", "Commands"),
        ("Mode", "Commands"),
        ("Torrent", "Torrents"),
        ("PhoneBox", "PhoneBox"),
        ("Project", "Projects"),
        ("Tab", "Arke"),
        ("Remote", "Arke"),
        ("Archive", "Files"),
        ("Folder", "Files"),
        ("File", "Files"),
        ("Web", "Web"),
    ];
    for (tag, title) in ORDER {
        let group: Vec<Entry> = rest.iter().filter(|e| kind(e).0 == tag).cloned().collect();
        if group.is_empty() {
            continue;
        }
        match out.iter_mut().find(|(t, _)| t.as_ref() == title) {
            Some((_, g)) => g.extend(group),
            None => out.push((title.into(), group)),
        }
    }
    out
}

/// How well `words` match `q`: 2 when a word starts with it, 1 when it's inside, 0 otherwise.
pub(crate) fn word_score(words: &str, q: &str) -> u8 {
    if words.split([' ', '_', '-']).any(|w| w.starts_with(q)) {
        2
    } else {
        u8::from(words.contains(q))
    }
}

/// Textmoji and emoji rows for `q` (lowercase), best first; everything popular when `q` is empty.
pub(crate) fn emoji_rows(q: &str) -> (Vec<Entry>, Vec<Entry>) {
    let mut faces: Vec<(u8, Entry)> = extras::TEXTMOJI
        .iter()
        .map(|(face, words)| (if q.is_empty() { 1 } else { word_score(words, q) }, (face, words)))
        .filter(|(s, _)| *s > 0)
        .map(|(s, (face, words))| (s, Entry { label: (*face).into(), detail: (*words).into(), target: Target::Paste(face.to_string()) }))
        .collect();
    let mut emoji: Vec<(u8, Entry)> = extras::emoji()
        .map(|(e, name, code)| {
            let score = if q.is_empty() {
                1
            } else {
                word_score(name, q).max(code.iter().map(|c| word_score(c, q)).max().unwrap_or(0))
            };
            (score, (e, name, code))
        })
        .filter(|(s, _)| *s > 0)
        .map(|(s, (e, name, code))| {
            let detail = code.first().map(|c| format!(":{c}:")).unwrap_or_default();
            (s, Entry { label: format!("{e}   {name}").into(), detail: detail.into(), target: Target::Paste(e.to_string()) })
        })
        .collect();
    // Stable sorts: equal scores keep Unicode's order, which puts common smileys first.
    faces.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
    emoji.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
    let take = |v: Vec<(u8, Entry)>, n| v.into_iter().take(n).map(|(_, e)| e).collect::<Vec<_>>();
    (take(faces, if q.is_empty() { 8 } else { 12 }), take(emoji, 60))
}

/// What follows `ps` or `kill` when the query is in processes mode.
pub(crate) fn ps_query(lower: &str) -> Option<&str> {
    ["ps", "kill"]
        .iter()
        .find_map(|p| lower.strip_prefix(p).filter(|r| r.is_empty() || r.starts_with(' ')))
}

/// What follows `tor` or `torrent` when the query is in rustTorrent mode.
pub(crate) fn tor_query(lower: &str) -> Option<&str> {
    ["torrent", "tor"]
        .iter()
        .find_map(|p| lower.strip_prefix(p).filter(|r| r.is_empty() || r.starts_with(' ')))
}

/// One line for a clipboard or snippet row.
pub(crate) fn one_line(text: &str) -> String {
    let line: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() > 90 {
        format!("{}…", line.chars().take(90).collect::<String>())
    } else {
        line
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn app(label: &str) -> Entry {
        Entry { label: label.to_string().into(), detail: "Application".into(), target: Target::Open(PathBuf::from(label)) }
    }

    #[test]
    fn rank_puts_the_best_fuzzy_match_first() {
        let apps = [app("Notepad"), app("Visual Studio Code"), app("Command Prompt")];
        let top = rank("vscode", &apps, 3, None);
        assert_eq!(top[0].0.label.as_ref(), "Visual Studio Code");
        assert!(rank("zzzz", &apps, 3, None).is_empty());
    }

    #[test]
    fn ps_and_kill_start_processes_mode() {
        assert_eq!(ps_query("ps"), Some(""));
        assert_eq!(ps_query("ps mem chrome"), Some(" mem chrome"));
        assert_eq!(ps_query("kill discord"), Some(" discord"));
        assert_eq!(ps_query("pstools"), None);
        assert_eq!(ps_query("killer"), None);
    }

    #[test]
    fn tor_and_torrent_start_torrents_mode() {
        assert_eq!(tor_query("tor"), Some(""));
        assert_eq!(tor_query("tor ubuntu"), Some(" ubuntu"));
        assert_eq!(tor_query("torrent"), Some(""));
        assert_eq!(tor_query("torrent arch"), Some(" arch"));
        assert_eq!(tor_query("toronto"), None);
        assert_eq!(tor_query("torrents"), None);
    }

    #[test]
    fn rank_matches_extension_keywords() {
        let ext = Entry {
            label: "Generate UUID".into(),
            detail: "Create a UUID v4 and copy it".into(),
            target: Target::Extension(extensions::ExtEntry {
                id: "uuid-gen".into(),
                name: "Generate UUID".into(),
                detail: "Create a UUID v4 and copy it".into(),
                keywords: vec!["uuid".into(), "guid".into(), "id".into()],
                program: "powershell.exe".into(),
                args: vec![],
                mode: extensions::ExtMode::Copy,
                url: None,
                terminal: false,
                source_path: None,
            }),
        };
        let entries = [app("Notepad"), ext];
        let hits = rank("guid", &entries, 5, None);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].0.label.as_ref(), "Generate UUID");
        assert_eq!(hits[0].1, 3);
    }

    #[test]
    fn finds_emoji_and_textmoji_by_word() {
        let (faces, emoji) = emoji_rows("shrug");
        assert_eq!(faces[0].target, Target::Paste(r"¯\_(ツ)_/¯".into()));
        assert!(emoji.iter().any(|e| e.target == Target::Paste("🤷".into())));
        let (_, emoji) = emoji_rows("thumbsup");
        assert_eq!(emoji[0].target, Target::Paste("👍".into()));
        let (faces, emoji) = emoji_rows("");
        assert!(!faces.is_empty() && emoji.len() == 60);
    }

    #[test]
    fn direct_matches_beat_fuzzy_ones() {
        let apps = [app("Quit Arklight"), app("Arke"), app("Spotify")];
        let top = rank("ark", &apps, 3, None);
        assert_eq!(top[0].0.label.as_ref(), "Arke");
        assert_eq!(tier("Quit Arklight", "arklight"), 1);
        assert_eq!(tier("arklight", "arklight"), 3);
    }

    #[test]
    fn parses_start_apps_and_skips_uninstallers() {
        let json = br#"[{"Name":"Spotify","AppID":"SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"},
                        {"Name":"Uninstall Foo","AppID":"x"},{"Name":"spotify","AppID":"dup"}]"#;
        let apps = parse_start_apps(json);
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].target, Target::App("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify".into()));
    }

    #[test]
    fn lists_installed_apps_once_each() {
        let apps = installed_apps();
        assert!(!apps.is_empty());
        assert!(apps.windows(2).all(|w| !w[0].label.eq_ignore_ascii_case(&w[1].label)));
    }
}
