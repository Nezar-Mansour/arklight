// Arklight: a Raycast-style launcher that uses Arke's index for file search.
#![windows_subsystem = "windows"]

mod actions;
mod arke;
mod extensions;
mod extras;
mod icons;
mod integrations;
mod shell_modes;
mod updater;

use std::{
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Command as Process, Stdio},
    sync::Arc,
    time::Duration,
};

use global_hotkey::{
    GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState,
    hotkey::{Code, HotKey, Modifiers},
};
use gpui::{
    AnyWindowHandle, App, AppContext, Bounds, ClipboardItem, Context, Entity, Global, Hsla,
    ImageSource, InteractiveElement, IntoElement, MouseButton, ParentElement, QuitMode, Render,
    RenderImage, SharedString, StatefulInteractiveElement, Styled, Task, Window,
    WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, div, hsla, img,
    prelude::FluentBuilder, px, size,
};
use gpui_component::{
    ActiveTheme, IconName, IndexPath, Root, Sizable, StyledExt, Theme, ThemeMode,
    command::{Command, CommandGroup, CommandItem, CommandState},
    text::TextView,
};
use nucleo_matcher::{
    Config, Matcher,
    pattern::{CaseMatching, Normalization, Pattern},
};
use serde_json::Value;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Debug, PartialEq)]
enum Target {
    /// A Start menu app id, launched through shell:AppsFolder.
    App(String),
    Open(PathBuf),
    Folder(PathBuf),
    ArkeCommand(String),
    /// An open Arke v0.14.0 tab/pane location (folder, archive folder, or FTP/SFTP/WebDAV remote).
    ArkeLocation(arke::ArkeLocation),
    /// Copy text and paste it into the app behind Arklight (emoji, textmoji).
    Paste(String),
    /// A top-level window and the program behind it (for its icon).
    Window(isize, String),
    System(extras::System),
    /// Switch the launcher to a mode by typing its prefix, e.g. "win ".
    Mode(&'static str),
    /// Run a program with arguments, no console window.
    Run(String, Vec<String>),
    /// POST a text body to a local URL (PhoneBox).
    Post(String, String),
    /// A Steam or Epic game with rich metadata (install dir, store/library URLs, icon).
    Game(integrations::GameInfo),
    /// A git folder: Enter opens it in Arke, Ctrl+Enter opens a terminal there.
    Project(PathBuf),
    /// Ask the local LLM.
    Ask(String),
    /// A running process listed by Argus: Enter ends it (after confirm), Ctrl+K opens contextual actions.
    Process(integrations::ProcessInfo),
    /// A clipboard history entry.
    ClipboardItem { text: String, pinned: bool },
    /// A snippet from snippets.json.
    Snippet { name: String, text: String },
    /// A calculator or unit conversion result.
    Calc { expr: String, result: String },
    /// A fallback web search query.
    WebSearch { query: String, url: String },
    /// A direct URL entry (e.g. Pyroclast Telemetry UI).
    OpenUrl(String),
    /// A torrent reported by rustTorrent / rtbit HTTP API.
    Torrent(integrations::TorrentInfo),
    /// Fallback entry to launch rustTorrent when rtbit API is offline or idle.
    LaunchRustTorrent,
    /// A Tier 3 JSON script extension from `%APPDATA%\arklight\extensions`.
    Extension(extensions::ExtEntry),
    /// Reload extension manifests from disk.
    ReloadExtensions,
    /// Toggle an embedded Smooth shell module ON/OFF at runtime.
    ShellModule { key: smooth_shell::ModuleKey, enabled: bool },
    /// Open a visual Smooth glass panel directly.
    ShellPanel(smooth_shell::PanelTarget),
    /// Execute an embedded Smooth shell command.
    ShellCmd { cmd: smooth_shell::ShellCmd, toast_msg: Option<String>, keep_open: bool },
    /// Unified rich clipboard / stash item (text, image, screenshot, hex color, files, 2FA code).
    StashItem(smooth_shell::StashItem),
    /// An available Arklight update from GitHub Releases.
    Update(updater::UpdateInfo),
    /// Manual check for updates command.
    CheckUpdate,
    Quit,
}

#[derive(Clone, Debug)]
struct Entry {
    label: SharedString,
    detail: SharedString,
    target: Target,
}

impl AsRef<str> for Entry {
    fn as_ref(&self) -> &str {
        &self.label
    }
}

/// Everything searchable without Arke's index, loaded once at startup.
struct Catalog(Vec<Entry>);
impl Global for Catalog {}

/// Persistent, password-safe clipboard history (`%APPDATA%\arklight\clipboard.json`).
use extras::ClipHistory;
impl Global for ClipHistory {}

/// Frecency scores persisted to `%APPDATA%\arklight\frecency.json`.
#[derive(Default)]
struct FrecencyState(extras::Frecency);
impl Global for FrecencyState {}

/// Embedded Smooth DirectComposition shell bridge.
#[derive(Default)]
struct ShellState(Option<Arc<smooth_shell::ShellBridge>>);
impl Global for ShellState {}

pub fn shell_bridge(cx: &App) -> Option<Arc<smooth_shell::ShellBridge>> {
    cx.try_global::<ShellState>().and_then(|s| s.0.clone())
}

fn shell_snapshot(cx: &App) -> smooth_shell::ShellSnapshot {
    shell_bridge(cx).map(|b| b.snapshot()).unwrap_or_default()
}

/// Available GitHub Release update, if any, and whether a download is in progress.
#[derive(Default, Clone)]
struct UpdateState {
    available: Option<updater::UpdateInfo>,
    installing: bool,
}
impl Global for UpdateState {}

/// Icons loaded so far, by shell parsing name, and the names already tried.
#[derive(Default)]
struct IconCache {
    loaded: std::collections::HashMap<String, Arc<RenderImage>>,
    tried: std::collections::HashSet<String>,
}
impl Global for IconCache {}

const ICON_PX: i32 = 48;

/// What to ask the shell for a row's icon, if it has a real one.
fn icon_key(target: &Target) -> Option<String> {
    match target {
        Target::App(id) => Some(format!(r"shell:AppsFolder\{id}")),
        Target::Open(path) | Target::Folder(path) => Some(path.display().to_string()),
        Target::ArkeLocation(arke::ArkeLocation::Folder(path)) => Some(path.display().to_string()),
        Target::ArkeLocation(arke::ArkeLocation::Archive { path, .. }) => Some(path.display().to_string()),
        Target::Window(_, exe) if !exe.is_empty() => Some(exe.clone()),
        Target::Process(p) => p.exe_path.as_ref().map(|e| e.display().to_string()),
        Target::Game(g) => g
            .icon
            .as_ref()
            .filter(|icon| icon.extension().is_some_and(|e| e == "exe"))
            .map(|icon| icon.display().to_string()),
        Target::StashItem(item) => match &item.kind {
            smooth_shell::StashKind::Image(path) => Some(format!("thumb:{path}")),
            smooth_shell::StashKind::Files(files) => files.first().cloned(),
            _ => None,
        },
        _ => None,
    }
}

/// Load icons in the background and redraw `view` as they arrive.
fn load_icons<V: 'static>(keys: Vec<String>, view: gpui::WeakEntity<V>, cx: &mut App) {
    if keys.is_empty() {
        return;
    }
    cx.global_mut::<IconCache>().tried.extend(keys.iter().cloned());
    cx.spawn(async move |cx| {
        for chunk in keys.chunks(24) {
            let chunk = chunk.to_vec();
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    chunk
                        .into_iter()
                        .filter_map(|k| {
                            let image = match k.strip_prefix("thumb:") {
                                Some(path) => icons::thumbnail(path, 320),
                                None => icons::load(&k, ICON_PX),
                            };
                            Some((k, image?))
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = cx.update(|cx| {
                cx.global_mut::<IconCache>().loaded.extend(loaded);
                let _ = view.update(cx, |_, cx| cx.notify());
            });
        }
    })
    .detach();
}

/// The open launcher window, if any.
#[derive(Default)]
struct OpenWindow(Option<AnyWindowHandle>);
impl Global for OpenWindow {}

/// Every app in the Start menu, Store apps included, from Windows' own list (`Get-StartApps`).
/// Blocking (about a second): call off the UI thread.
fn installed_apps() -> Vec<Entry> {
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

fn parse_start_apps(json: &[u8]) -> Vec<Entry> {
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
fn tier(label: &str, query: &str) -> u8 {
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
fn rank(query: &str, entries: &[Entry], limit: usize, frecency: Option<&extras::Frecency>) -> Vec<(Entry, u8)> {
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
    hits.sort_by(|a, b| (b.1, b.2).cmp(&(a.1, a.2)));
    hits.into_iter().take(limit).map(|(e, t, _)| (e, t)).collect()
}

fn system_entries() -> Vec<Entry> {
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
    entries.push(mode("Screenshots", "Type screenshots", "screenshots "));
    entries.push(mode("Convert currency & units", "Type 100 usd to egp, or 5 km in mi", "100 usd to egp"));
    entries.extend(shell_modes::catalog_entries());
    if arke::arke_exe().is_some() {
        entries.push(mode("Arke tabs & selection", "Type arke to jump to open tabs, archives & selection", "arke "));
    }
    if integrations::argus_exe().is_some() {
        entries.push(mode("Processes", "Type ps, ps mem, ps group or ps chrome", "ps "));
    }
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
fn kind(e: &Entry) -> (&'static str, IconName, Hsla) {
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
        Target::ClipboardItem { pinned: true, .. } => ("Pinned", IconName::StarFill, tint(48.)),
        Target::ClipboardItem { .. } => ("Clip", IconName::Copy, tint(150.)),
        Target::Snippet { .. } => ("Snippet", IconName::FileText, tint(170.)),
        Target::Paste(_) => ("Emoji", IconName::Star, tint(48.)),
        Target::WebSearch { .. } | Target::OpenUrl(_) => ("Web", IconName::Globe, tint(190.)),
        Target::Window(..) => ("Window", IconName::PanelLeft, tint(330.)),
        Target::System(_) | Target::Quit => ("System", IconName::Settings, hsla(0., 0., 0.7, 1.)),
        Target::Mode(_) => ("Mode", IconName::ChevronRight, tint(265.)),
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
    }
}

/// Raycast-style sections: the best row as "Top hit", then the rest by kind.
fn sections(shown: Vec<Entry>, mode: Option<&'static str>) -> Vec<(SharedString, Vec<Entry>)> {
    if let Some(title) = mode {
        return if shown.is_empty() { Vec::new() } else { vec![(title.into(), shown)] };
    }
    let mut rows = shown.into_iter();
    let Some(top) = rows.next() else { return Vec::new() };
    let rest: Vec<Entry> = rows.collect();
    let mut out: Vec<(SharedString, Vec<Entry>)> = vec![("Top hit".into(), vec![top])];
    const ORDER: [(&str, &str); 24] = [
        ("Update", "Update"),
        ("Ask", "Ask"),
        ("Copy", "Calculator"),
        ("Application", "Applications"),
        ("Game", "Games"),
        ("Extension", "Extensions"),
        ("Panel", "Shell"),
        ("Shell", "Shell"),
        ("ON", "Shell"),
        ("OFF", "Shell"),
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

/// Dark, translucent and quiet, to sit next to Arke.
fn apply_theme(cx: &mut App) {
    Theme::change(ThemeMode::Dark, None, cx);
    let t = Theme::global_mut(cx);
    let white = |a: f32| hsla(0., 0., 1., a);
    let clear = hsla(0., 0., 0., 0.);
    t.popover = clear;
    t.background = clear;
    t.foreground = hsla(240. / 360., 0.1, 0.94, 1.);
    t.popover_foreground = t.foreground;
    t.muted_foreground = hsla(235. / 360., 0.08, 0.6, 1.);
    t.accent = white(0.085);
    t.accent_foreground = t.foreground;
    t.border = white(0.07);
    t.input = clear;
    t.primary = hsla(232. / 360., 0.9, 0.72, 1.);
    t.caret = t.primary;
    t.ring = clear;
    t.selection = hsla(232. / 360., 0.9, 0.72, 0.3);
    t.radius = px(8.);
    t.radius_lg = px(12.);
}

fn kbd(key: impl Into<SharedString>, cx: &App) -> gpui::Div {
    div()
        .px_1p5()
        .rounded(px(4.))
        .bg(hsla(0., 0., 1., 0.08))
        .text_color(cx.theme().foreground)
        .child(key.into())
}

fn hint(label: impl Into<SharedString>, key: impl Into<SharedString>, cx: &App) -> gpui::Div {
    div().flex().items_center().gap_1p5().child(label.into()).child(kbd(key, cx))
}

fn short_hint_label(label: &str) -> SharedString {
    if label.chars().count() > 18 {
        format!("{}…", label.chars().take(17).collect::<String>()).into()
    } else {
        label.to_string().into()
    }
}

/// How well `words` match `q`: 2 when a word starts with it, 1 when it's inside, 0 otherwise.
fn word_score(words: &str, q: &str) -> u8 {
    if words.split([' ', '_', '-']).any(|w| w.starts_with(q)) {
        2
    } else {
        u8::from(words.contains(q))
    }
}

/// Textmoji and emoji rows for `q` (lowercase), best first; everything popular when `q` is empty.
fn emoji_rows(q: &str) -> (Vec<Entry>, Vec<Entry>) {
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
fn ps_query(lower: &str) -> Option<&str> {
    ["ps", "kill"]
        .iter()
        .find_map(|p| lower.strip_prefix(p).filter(|r| r.is_empty() || r.starts_with(' ')))
}

/// What follows `tor` or `torrent` when the query is in rustTorrent mode.
fn tor_query(lower: &str) -> Option<&str> {
    ["torrent", "tor"]
        .iter()
        .find_map(|p| lower.strip_prefix(p).filter(|r| r.is_empty() || r.starts_with(' ')))
}

/// One line for a clipboard or snippet row.
fn one_line(text: &str) -> String {
    let line: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() > 90 {
        format!("{}…", line.chars().take(90).collect::<String>())
    } else {
        line
    }
}

struct ActionPanelState {
    title: SharedString,
    actions: Vec<actions::ContextAction>,
    filter: String,
    selected: usize,
    armed: Option<usize>,
    scroll: gpui::ScrollHandle,
}

impl ActionPanelState {
    fn new(title: impl Into<SharedString>, actions: Vec<actions::ContextAction>) -> Self {
        Self {
            title: title.into(),
            actions,
            filter: String::new(),
            selected: 0,
            armed: None,
            scroll: gpui::ScrollHandle::new(),
        }
    }

    fn filtered(&self) -> Vec<(usize, &actions::ContextAction)> {
        let q = self.filter.trim().to_lowercase();
        self.actions
            .iter()
            .enumerate()
            .filter(|(_, a)| q.is_empty() || a.label.to_lowercase().contains(&q) || a.section.to_lowercase().contains(&q))
            .collect()
    }
}

struct InspectorState {
    title: SharedString,
    body: String,
    loading: bool,
    scroll: gpui::ScrollHandle,
}

struct RenameState {
    path: PathBuf,
    input: String,
    error: Option<String>,
}

struct Launcher {
    state: Entity<CommandState>,
    query: String,
    files: Vec<Entry>,
    shown: Vec<Entry>,
    groups: Vec<(SharedString, Vec<Entry>)>,
    search: Option<Task<()>>,
    /// The restart/shut down/sign out/process row waiting for its second Enter.
    armed: Option<SharedString>,
    /// The chat with the local LLM, once a `?` question has been asked.
    chat: Option<Arc<std::sync::Mutex<integrations::Chat>>>,
    chat_task: Option<Task<()>>,
    chat_scroll: gpui::ScrollHandle,
    /// The screenshots grid, while the query starts with "screenshot".
    shots: Option<Vec<PathBuf>>,
    shot_sel: usize,
    shots_scroll: gpui::ScrollHandle,
    /// Arke v0.14.0 active selection and open tabs snapshot.
    arke_state: arke::ArkeState,
    /// Contextual Action Panel overlay (`Ctrl+K` / `Alt+Enter` / right-click).
    action_panel: Option<ActionPanelState>,
    /// Inline Argus process detail inspector.
    inspector: Option<InspectorState>,
    /// Inline file/folder rename prompt.
    rename_prompt: Option<RenameState>,
    /// Restore selection after `ps` or `tor` auto-refresh.
    pending_select: Option<IndexPath>,
    /// True while waiting for the first Argus reply in `ps` mode.
    ps_loading: bool,
    /// True while waiting for the first rtbit reply in `tor` mode.
    tor_loading: bool,
    /// True while per-app WASAPI audio session watching is enabled for `vol`/`audio` mode.
    watching_audio: bool,
    /// Our keys run before the search box's own bindings (Enter, arrows), which would eat them.
    _keys: gpui::Subscription,
}

impl Launcher {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = cx.new(|cx| CommandState::new(window, cx));
        state.update(cx, |state, cx| state.focus(window, cx));
        // Close when the user clicks away, like Raycast (and stop per-app audio watch if active).
        cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                if this.watching_audio {
                    this.watching_audio = false;
                    if let Some(b) = shell_bridge(cx) {
                        b.send(smooth_shell::ShellCmd::WatchAudioSessions(false));
                    }
                }
                window.remove_window();
            }
        })
        .detach();
        let view = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            let _ = view.update(cx, |this, cx| this.on_key(&event.keystroke, window, cx));
        });
        let mut this = Self {
            state,
            query: String::new(),
            files: Vec::new(),
            shown: Vec::new(),
            groups: Vec::new(),
            search: None,
            armed: None,
            chat: None,
            chat_task: None,
            chat_scroll: gpui::ScrollHandle::new(),
            shots: None,
            shot_sel: 0,
            shots_scroll: gpui::ScrollHandle::new(),
            arke_state: arke::ArkeState::default(),
            action_panel: None,
            inspector: None,
            rename_prompt: None,
            pending_select: None,
            ps_loading: false,
            tor_loading: false,
            watching_audio: false,
            _keys: keys,
        };
        this.rebuild(cx);
        // Fetch Arke v0.14.0 state in background so active selection & open tabs appear quickly.
        cx.spawn(async move |this, cx| {
            let st = cx.background_executor().spawn(async { arke::state(true) }).await;
            let _ = this.update(cx, |this, cx| {
                this.arke_state = st;
                let q = this.query.trim_start().to_lowercase();
                if q.is_empty() || q.starts_with("arke") {
                    this.rebuild(cx);
                    cx.notify();
                }
            });
        })
        .detach();
        this
    }

    fn arke_selection_entries(&self) -> Vec<Entry> {
        self.arke_state
            .selection
            .iter()
            .take(5)
            .map(|p| {
                let label = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| p.display().to_string());
                let detail = p.parent().map(|d| d.display().to_string()).unwrap_or_default();
                let target = if p.is_dir() { Target::Folder(p.clone()) } else { Target::Open(p.clone()) };
                Entry { label: label.into(), detail: detail.into(), target }
            })
            .collect()
    }

    fn arke_tab_entries(&self) -> Vec<Entry> {
        self.arke_state
            .tabs
            .iter()
            .map(|loc| Entry {
                label: loc.label().into(),
                detail: loc.detail().into(),
                target: Target::ArkeLocation(loc.clone()),
            })
            .collect()
    }

    fn rebuild(&mut self, cx: &App) {
        let query = self.query.trim_start();
        let lower = query.to_lowercase();
        let frecency = cx.try_global::<FrecencyState>().map(|f| &f.0);
        self.shots = None;
        if let Some(rest) = lower.strip_prefix("screenshot") {
            let rest = rest.trim_start_matches('s').trim();
            self.shots = Some(
                extras::screenshots()
                    .into_iter()
                    .filter(|p| rest.is_empty() || p.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase().contains(rest)))
                    .take(120)
                    .collect(),
            );
            self.shot_sel = 0;
            self.shown.clear();
            self.groups.clear();
            return;
        }
        if query.is_empty() {
            let sel = self.arke_selection_entries();
            let modes: Vec<Entry> = cx
                .global::<Catalog>()
                .0
                .iter()
                .filter(|e| matches!(e.target, Target::Mode(_)))
                .cloned()
                .collect();
            self.shown = Vec::new();
            self.groups = Vec::new();
            if let Some(upd) = cx.try_global::<UpdateState>() {
                if let Some(info) = &upd.available {
                    let row = Entry {
                        label: format!("Update Arklight to v{}", info.version).into(),
                        detail: if upd.installing {
                            "Downloading & installing…".into()
                        } else {
                            "Enter to install · Ctrl+K for notes or skip".into()
                        },
                        target: Target::Update(info.clone()),
                    };
                    self.shown.push(row.clone());
                    self.groups.push(("Update".into(), vec![row]));
                }
            }
            if !sel.is_empty() {
                self.shown.extend(sel.iter().cloned());
                self.groups.push(("Selected in Arke".into(), sel));
            }
            if !modes.is_empty() {
                self.shown.extend(modes.iter().cloned());
                self.groups.push(("Suggestions".into(), modes));
            }
            return;
        }
        if let Some(rest) = lower.strip_prefix("arke").filter(|r| r.is_empty() || r.starts_with(' ')) {
            let rest = rest.trim();
            let sel = self.arke_selection_entries();
            let tabs = self.arke_tab_entries();
            let filter_vec = |v: Vec<Entry>| {
                if rest.is_empty() {
                    v
                } else {
                    rank(rest, &v, 30, frecency).into_iter().map(|(e, _)| e).collect()
                }
            };
            let sel = filter_vec(sel);
            let tabs = filter_vec(tabs);
            self.shown = sel.iter().chain(&tabs).cloned().collect();
            self.groups = Vec::new();
            if !sel.is_empty() {
                self.groups.push(("Selected in Arke".into(), sel));
            }
            if !tabs.is_empty() {
                self.groups.push(("Open Arke tabs".into(), tabs));
            }
            return;
        }
        let mode = if lower.starts_with("win") {
            Some("Windows")
        } else if lower.starts_with("clip") {
            Some("Clipboard & Stash")
        } else if shell_modes::shell_query(&lower).is_some() {
            Some("Arklight × Smooth Modules")
        } else if shell_modes::vol_query(&lower).is_some() {
            Some("Volume & Audio Mixer")
        } else if shell_modes::quick_query(&lower).is_some() {
            Some("Quick Settings & Brightness")
        } else if shell_modes::pick_query(&lower).is_some() {
            Some("Screen Color Picker")
        } else if shell_modes::usage_query(&lower).is_some() {
            Some("AI Limits & Muse (:11437)")
        } else if shell_modes::timer_query(&lower).is_some() {
            Some("Timers & Focus")
        } else if shell_modes::todo_query(&lower).is_some() {
            Some("To-Dos & Calendar")
        } else if shell_modes::otp_query(&lower).is_some() {
            Some("2FA / OTP Codes")
        } else if shell_modes::media_query(&lower).is_some() {
            Some("Now Playing")
        } else if query.starts_with(';') {
            Some("Snippets")
        } else if query.starts_with('?') {
            Some("Ask your local LLM")
        } else if query.starts_with(':') {
            Some("Emoji")
        } else if lower.starts_with("notify ") {
            Some("PhoneBox")
        } else if lower.starts_with("proj") {
            Some("Projects")
        } else if ps_query(&lower).is_some() {
            Some("Processes")
        } else if tor_query(&lower).is_some() {
            Some("Torrents")
        } else {
            None
        };
        self.shown = if let Some(rest) = lower.strip_prefix("win").filter(|r| r.is_empty() || r.starts_with(' ')) {
            let windows: Vec<Entry> = extras::open_windows()
                .into_iter()
                .map(|(hwnd, title)| Entry {
                    label: title.into(),
                    detail: "Window".into(),
                    target: Target::Window(hwnd, icons::window_exe(hwnd).unwrap_or_default()),
                })
                .collect();
            if rest.trim().is_empty() {
                windows
            } else {
                rank(rest.trim(), &windows, 30, frecency).into_iter().map(|(e, _)| e).collect()
            }
        } else if let Some(rest) = lower.strip_prefix("clip").filter(|r| r.is_empty() || r.starts_with(' ')) {
            let rest = rest.trim();
            let snap = shell_snapshot(cx);
            if snap.running || !snap.stash.is_empty() {
                shell_modes::stash_entries(rest, &snap)
            } else {
                cx.global::<ClipHistory>()
                    .0
                    .iter()
                    .filter(|c| rest.is_empty() || c.text.to_lowercase().contains(rest))
                    .take(50)
                    .map(|c| Entry {
                        label: one_line(&c.text).into(),
                        detail: if c.pinned { "Pinned".into() } else { "Enter pastes".into() },
                        target: Target::ClipboardItem { text: c.text.clone(), pinned: c.pinned },
                    })
                    .collect()
            }
        } else if let Some(rest) = shell_modes::shell_query(&lower) {
            shell_modes::shell_entries(rest, &shell_snapshot(cx))
        } else if let Some(rest) = shell_modes::vol_query(&lower) {
            shell_modes::vol_entries(rest, &shell_snapshot(cx))
        } else if let Some(rest) = shell_modes::quick_query(&lower) {
            shell_modes::quick_entries(rest, &shell_snapshot(cx))
        } else if shell_modes::pick_query(&lower).is_some() {
            shell_modes::pick_entries(&shell_snapshot(cx))
        } else if shell_modes::usage_query(&lower).is_some() {
            shell_modes::usage_entries(&shell_snapshot(cx))
        } else if let Some(rest) = shell_modes::timer_query(&lower) {
            shell_modes::timer_entries(&lower, rest, &shell_snapshot(cx))
        } else if let Some(rest) = shell_modes::todo_query(&lower) {
            shell_modes::todo_entries(rest, &shell_snapshot(cx))
        } else if shell_modes::otp_query(&lower).is_some() {
            shell_modes::otp_entries(&shell_snapshot(cx))
        } else if shell_modes::media_query(&lower).is_some() {
            shell_modes::media_entries(&shell_snapshot(cx))
        } else if let Some(q) = query.strip_prefix('?') {
            let q = q.trim();
            let off = integrations::game_mode_on();
            vec![Entry {
                label: if q.is_empty() {
                    "Type a question after ?".into()
                } else {
                    format!("Ask Muse: {q}").into()
                },
                detail: if off { "Game mode is on: the LLM is off".into() } else { "Enter to ask".into() },
                target: Target::Ask(q.to_string()),
            }]
        } else if ps_query(&lower).is_some() || tor_query(&lower).is_some() {
            // Filled in by set_query from Argus / rtbit, and refreshed while the mode is open.
            self.files.clone()
        } else if let Some(text) = query.strip_prefix("notify ").or_else(|| query.strip_prefix("Notify ")) {
            vec![Entry {
                label: format!("Send to phone: {}", text.trim()).into(),
                detail: "Shows as a notice on the desk panel".into(),
                target: integrations::notify_target(text.trim()),
            }]
        } else if let Some(rest) = lower.strip_prefix("proj") {
            let projects: Vec<Entry> = cx
                .global::<Catalog>()
                .0
                .iter()
                .filter(|e| matches!(e.target, Target::Project(_)))
                .cloned()
                .collect();
            if rest.trim().is_empty() {
                projects
            } else {
                rank(rest.trim(), &projects, 30, frecency).into_iter().map(|(e, _)| e).collect()
            }
        } else if let Some(rest) = lower.strip_prefix(':') {
            let (faces, emoji) = emoji_rows(rest.trim());
            self.shown = faces.iter().chain(&emoji).cloned().collect();
            self.groups = [("Textmoji", faces), ("Emoji", emoji)]
                .into_iter()
                .filter(|(_, rows)| !rows.is_empty())
                .map(|(title, rows)| (title.into(), rows))
                .collect();
            return;
        } else if let Some(rest) = query.strip_prefix(';') {
            let snippets: Vec<Entry> = extras::snippets()
                .into_iter()
                .map(|(name, text)| Entry {
                    label: format!(";{name}").into(),
                    detail: one_line(&text).into(),
                    target: Target::Snippet { name, text },
                })
                .collect();
            if rest.trim().is_empty() {
                snippets
            } else {
                rank(rest.trim(), &snippets, 20, frecency).into_iter().map(|(e, _)| e).collect()
            }
        } else {
            let mut shown = Vec::new();
            for (result, detail) in extras::calc_rows(query) {
                shown.push(Entry {
                    label: format!("= {result}").into(),
                    detail: detail.into(),
                    target: Target::Calc { expr: query.trim().to_string(), result },
                });
            }
            let mut ranked: Vec<(Entry, u8)> = rank(query, &cx.global::<Catalog>().0, 12, frecency);
            let direct = ranked.iter().filter(|(_, t)| *t > 0).count();
            let mut fuzzy = 0;
            ranked.retain(|(_, t)| *t > 0 || { fuzzy += 1; fuzzy + direct <= 3 });
            ranked.extend(self.files.iter().map(|f| (f.clone(), tier(&f.label, query))));
            ranked.sort_by_key(|(_, t)| std::cmp::Reverse(*t));
            shown.extend(ranked.into_iter().map(|(e, _)| e));
            let trimmed = query.trim().to_string();
            let url = extras::google_url(&trimmed);
            shown.push(Entry {
                label: format!("Search Google for “{trimmed}”").into(),
                detail: "Web".into(),
                target: Target::WebSearch { query: trimmed, url },
            });
            shown
        };
        if let Some(armed) = &self.armed {
            for e in &mut self.shown {
                if &e.label == armed {
                    e.detail = "Press Enter again to confirm".into();
                }
            }
        }
        self.groups = sections(self.shown.clone(), mode);
    }

    fn selected_entry(&self, cx: &App) -> Option<Entry> {
        self.state.read(cx).selected_index().and_then(|ix| self.entry_at(ix))
    }

    fn record_frecency(label: &str, cx: &mut App) {
        let f = &mut cx.global_mut::<FrecencyState>().0;
        f.record(label);
        f.save_async();
    }

    fn open_action_panel_for_current(&mut self, cx: &mut Context<Self>) {
        if self.chat.is_some() {
            self.action_panel = Some(ActionPanelState::new("Chat actions", actions::actions_for_chat()));
            cx.notify();
            return;
        }
        if let Some(path) = self.shots.as_ref().and_then(|s| s.get(self.shot_sel)).cloned() {
            let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "Screenshot".into());
            self.action_panel = Some(ActionPanelState::new(name, actions::actions_for_screenshot(&path)));
            cx.notify();
            return;
        }
        if let Some(entry) = self.selected_entry(cx) {
            let acts = actions::actions_for(&entry);
            self.action_panel = Some(ActionPanelState::new(entry.label.clone(), acts));
            cx.notify();
        }
    }

    fn open_action_panel_for_entry(&mut self, entry: Entry, cx: &mut Context<Self>) {
        let acts = actions::actions_for(&entry);
        self.action_panel = Some(ActionPanelState::new(entry.label, acts));
        cx.notify();
    }

    fn open_action_panel_for_shot(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(path) = self.shots.as_ref().and_then(|s| s.get(ix)).cloned() {
            self.shot_sel = ix;
            let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "Screenshot".into());
            self.action_panel = Some(ActionPanelState::new(name, actions::actions_for_screenshot(&path)));
            cx.notify();
        }
    }

    fn run_action(&mut self, kind: &actions::ActionKind, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let outcome = actions::execute(kind, cx);
        match outcome {
            actions::ActionOutcome::Close => true,
            actions::ActionOutcome::KeepOpen => false,
            actions::ActionOutcome::RefreshShell => {
                self.action_panel = None;
                let selected_ix = self.state.read(cx).selected_index();
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_millis(80)).await;
                    let _ = this.update(cx, |this, cx| {
                        this.rebuild(cx);
                        this.pending_select = selected_ix;
                        cx.notify();
                    });
                })
                .detach();
                false
            }
            actions::ActionOutcome::StartChat(q) => {
                self.action_panel = None;
                if !q.is_empty() {
                    self.send(q, window, cx);
                }
                false
            }
            actions::ActionOutcome::InspectProcess(pid, name) => {
                self.action_panel = None;
                self.inspector = Some(InspectorState {
                    title: format!("{name} (PID {pid})").into(),
                    body: "Loading process details from Argus…".into(),
                    loading: true,
                    scroll: gpui::ScrollHandle::new(),
                });
                cx.spawn(async move |this, cx| {
                    let details = cx
                        .background_executor()
                        .spawn(async move { integrations::process_details_text(pid, &name) })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        if let Some(insp) = &mut this.inspector {
                            insp.body = details;
                            insp.loading = false;
                            cx.notify();
                        }
                    });
                })
                .detach();
                cx.notify();
                false
            }
            actions::ActionOutcome::PromptRename(path) => {
                self.action_panel = None;
                let current = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                self.rename_prompt = Some(RenameState { path, input: current, error: None });
                cx.notify();
                false
            }
            actions::ActionOutcome::EnterMode(prefix) => {
                self.action_panel = None;
                self.state.update(cx, |state, cx| state.set_query(prefix, window, cx));
                false
            }
            actions::ActionOutcome::TogglePinClipboard(text) => {
                let clip = cx.global_mut::<ClipHistory>();
                let pinned = clip.toggle_pin(&text);
                clip.save_async();
                toast(if pinned { "Pinned" } else { "Unpinned" }, cx);
                self.action_panel = None;
                self.rebuild(cx);
                cx.notify();
                false
            }
            actions::ActionOutcome::DeleteClipboardItem(text) => {
                let clip = cx.global_mut::<ClipHistory>();
                if clip.remove(&text) {
                    clip.save_async();
                }
                toast("Deleted from history", cx);
                self.action_panel = None;
                self.rebuild(cx);
                cx.notify();
                false
            }
            actions::ActionOutcome::ClearClipboardHistory => {
                let clip = cx.global_mut::<ClipHistory>();
                if clip.clear_unpinned() {
                    clip.save_async();
                }
                toast("Cleared unpinned history", cx);
                self.action_panel = None;
                self.rebuild(cx);
                cx.notify();
                false
            }
            actions::ActionOutcome::CopyLastChatAnswer => {
                if let Some(chat) = &self.chat {
                    let answer = chat
                        .lock()
                        .unwrap()
                        .turns
                        .last()
                        .map(|t| t.answer.clone())
                        .unwrap_or_default();
                    if !answer.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(answer));
                        toast("Copied answer", cx);
                    }
                }
                self.action_panel = None;
                cx.notify();
                false
            }
            actions::ActionOutcome::CopyFullChat => {
                if let Some(chat) = &self.chat {
                    let md = chat
                        .lock()
                        .unwrap()
                        .turns
                        .iter()
                        .map(|t| format!("**You:** {}\n\n{}", t.question, t.answer))
                        .collect::<Vec<_>>()
                        .join("\n\n---\n\n");
                    if !md.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(md));
                        toast("Copied full chat", cx);
                    }
                }
                self.action_panel = None;
                cx.notify();
                false
            }
            actions::ActionOutcome::ClearChat => {
                self.chat = None;
                self.chat_task = None;
                self.action_panel = None;
                self.rebuild(cx);
                cx.notify();
                false
            }
            actions::ActionOutcome::InstallUpdate(info) => {
                if cx.global::<UpdateState>().installing {
                    return false;
                }
                cx.global_mut::<UpdateState>().installing = true;
                self.action_panel = None;
                self.rebuild(cx);
                cx.notify();
                toast(format!("Downloading v{}…", info.version), cx);
                cx.spawn(async move |this, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move { updater::install_update(&info) })
                        .await;
                    let _ = cx.update(|cx| match res {
                        Ok(()) => {
                            if let Some(b) = shell_bridge(cx) {
                                b.shutdown();
                                std::thread::sleep(Duration::from_millis(120));
                            }
                            cx.quit();
                        }
                        Err(e) => {
                            cx.global_mut::<UpdateState>().installing = false;
                            toast(format!("Update failed: {e}"), cx);
                            let _ = this.update(cx, |this, cx| {
                                this.rebuild(cx);
                                cx.notify();
                            });
                        }
                    });
                })
                .detach();
                false
            }
            actions::ActionOutcome::ShowInspector { title, body } => {
                self.action_panel = None;
                self.inspector = Some(InspectorState {
                    title,
                    body,
                    loading: false,
                    scroll: gpui::ScrollHandle::new(),
                });
                cx.notify();
                false
            }
            actions::ActionOutcome::SkipUpdate(version) => {
                updater::skip_version(&version);
                cx.global_mut::<UpdateState>().available = None;
                self.action_panel = None;
                self.rebuild(cx);
                cx.notify();
                toast(format!("Skipped v{version}"), cx);
                false
            }
            actions::ActionOutcome::CheckForUpdates => {
                self.action_panel = None;
                toast("Checking for updates…", cx);
                cx.spawn(async move |this, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async { updater::check_latest(true) })
                        .await;
                    let _ = cx.update(|cx| match res {
                        Ok(Some(info)) => {
                            let ver = info.version.clone();
                            cx.global_mut::<UpdateState>().available = Some(info);
                            toast(format!("Update v{ver} available"), cx);
                            let _ = this.update(cx, |this, cx| {
                                this.rebuild(cx);
                                cx.notify();
                            });
                        }
                        Ok(None) => toast(format!("Arklight v{} is up to date", updater::CURRENT_VERSION), cx),
                        Err(e) => toast(format!("Update check failed: {e}"), cx),
                    });
                })
                .detach();
                false
            }
            actions::ActionOutcome::ReloadExtensions => {
                self.action_panel = None;
                cx.spawn(async move |this, cx| {
                    let exts = cx
                        .background_executor()
                        .spawn(async { extensions::load_entries() })
                        .await;
                    let count = exts.len();
                    let _ = cx.update(|cx| {
                        let catalog = &mut cx.global_mut::<Catalog>().0;
                        catalog.retain(|e| !matches!(e.target, Target::Extension(_)));
                        catalog.extend(exts);
                        toast(
                            if count == 1 {
                                "Reloaded 1 extension".into()
                            } else {
                                format!("Reloaded {count} extensions")
                            },
                            cx,
                        );
                        let _ = this.update(cx, |this, cx| {
                            this.rebuild(cx);
                            cx.notify();
                        });
                    });
                })
                .detach();
                false
            }
        }
    }

    /// Send `question` to the local LLM as the next chat turn, and clear the input for a follow-up.
    fn send(&mut self, question: String, window: &mut Window, cx: &mut Context<Self>) {
        let chat = self.chat.get_or_insert_with(Default::default).clone();
        if chat.lock().unwrap().busy() {
            return;
        }
        let worker = chat.clone();
        std::thread::spawn(move || integrations::ask(question, worker));
        self.state.update(cx, |state, cx| state.set_query("", window, cx));
        self.query.clear();
        let scroll = self.chat_scroll.clone();
        self.chat_task = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(80)).await;
            let busy = chat.lock().unwrap().busy();
            scroll.scroll_to_bottom();
            if this.update(cx, |_, cx| cx.notify()).is_err() || !busy {
                break;
            }
        }));
        cx.notify();
    }

    /// Copy the picked screenshot and close; the copy finishes in the background.
    fn copy_shot(&self, ix: usize, window: &mut Window, cx: &mut App) {
        if let Some(path) = self.shots.as_ref().and_then(|s| s.get(ix)).cloned() {
            std::thread::spawn(move || extras::copy_image(&path));
            window.remove_window();
            toast("Screenshot copied", cx);
        }
    }

    /// All keyboard shortcuts handled before `CommandState` consumes keys.
    fn on_key(&mut self, k: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        // 1. Inline rename prompt
        if self.rename_prompt.is_some() {
            cx.stop_propagation();
            match k.key.as_str() {
                "escape" => {
                    self.rename_prompt = None;
                    cx.notify();
                }
                "enter" => {
                    let (path, input) = {
                        let r = self.rename_prompt.as_ref().unwrap();
                        (r.path.clone(), r.input.clone())
                    };
                    match extras::rename_path(&path, &input) {
                        Ok(dest) => {
                            let name = dest.file_name().unwrap_or_default().to_string_lossy().to_string();
                            toast(format!("Renamed to {name}"), cx);
                            self.rename_prompt = None;
                            window.remove_window();
                        }
                        Err(e) => {
                            if let Some(r) = &mut self.rename_prompt {
                                r.error = Some(e);
                            }
                            cx.notify();
                        }
                    }
                }
                "backspace" => {
                    if let Some(r) = &mut self.rename_prompt {
                        if k.modifiers.control {
                            r.input.clear();
                        } else {
                            r.input.pop();
                        }
                        r.error = None;
                        cx.notify();
                    }
                }
                _ if !k.modifiers.control && !k.modifiers.alt => {
                    if let Some(ch) = k.key_char.as_deref().filter(|s| !s.is_empty()) {
                        if let Some(r) = &mut self.rename_prompt {
                            r.input.push_str(ch);
                            r.error = None;
                            cx.notify();
                        }
                    }
                }
                _ => {}
            }
            return;
        }

        // 2. Inline Argus process inspector
        if self.inspector.is_some() {
            cx.stop_propagation();
            if k.key == "escape" {
                self.inspector = None;
                cx.notify();
            } else if k.key == "c" && k.modifiers.control {
                if let Some(insp) = &self.inspector {
                    cx.write_to_clipboard(ClipboardItem::new_string(insp.body.clone()));
                    toast("Copied details", cx);
                }
            }
            return;
        }

        // 3. Contextual Action Panel
        if self.action_panel.is_some() {
            cx.stop_propagation();
            match k.key.as_str() {
                "escape" => {
                    self.action_panel = None;
                    cx.notify();
                }
                "up" => {
                    if let Some(p) = &mut self.action_panel {
                        p.selected = p.selected.saturating_sub(1);
                        p.armed = None;
                        p.scroll.scroll_to_item(p.selected);
                    }
                    cx.notify();
                }
                "down" => {
                    if let Some(p) = &mut self.action_panel {
                        let count = p.filtered().len();
                        if count > 0 {
                            p.selected = (p.selected + 1).min(count - 1);
                            p.armed = None;
                            p.scroll.scroll_to_item(p.selected);
                        }
                    }
                    cx.notify();
                }
                "enter" => {
                    let chosen = self.action_panel.as_ref().and_then(|p| {
                        let list = p.filtered();
                        list.get(p.selected).map(|(orig_ix, a)| (*orig_ix, a.destructive, a.kind.clone()))
                    });
                    if let Some((orig_ix, destructive, kind)) = chosen {
                        if destructive && self.action_panel.as_ref().and_then(|p| p.armed) != Some(orig_ix) {
                            if let Some(p) = &mut self.action_panel {
                                p.armed = Some(orig_ix);
                            }
                            cx.notify();
                            return;
                        }
                        if self.run_action(&kind, window, cx) {
                            window.remove_window();
                        }
                    }
                }
                "backspace" => {
                    if let Some(p) = &mut self.action_panel {
                        if k.modifiers.control {
                            p.filter.clear();
                        } else {
                            p.filter.pop();
                        }
                        p.selected = 0;
                        p.armed = None;
                    }
                    cx.notify();
                }
                _ if !k.modifiers.control && !k.modifiers.alt => {
                    if let Some(ch) = k.key_char.as_deref().filter(|s| !s.is_empty()) {
                        if let Some(p) = &mut self.action_panel {
                            p.filter.push_str(ch);
                            p.selected = 0;
                            p.armed = None;
                        }
                        cx.notify();
                    }
                }
                _ => {}
            }
            return;
        }

        // 4. Open Action Panel (`Ctrl+K` or `Alt+Enter`)
        if (k.key == "k" && k.modifiers.control) || (k.key == "enter" && k.modifiers.alt) {
            cx.stop_propagation();
            self.open_action_panel_for_current(cx);
            return;
        }

        // 5. Layered `Esc` dismissal
        if k.key == "escape" {
            if self.armed.is_some() {
                self.armed = None;
                self.rebuild(cx);
                cx.notify();
                cx.stop_propagation();
                return;
            }
            if self.chat.is_some() {
                self.chat = None;
                self.chat_task = None;
                self.rebuild(cx);
                cx.notify();
                cx.stop_propagation();
                return;
            }
        }

        // 6. Screenshots grid
        if let Some(count) = self.shots.as_ref().map(|s| s.len()).filter(|n| *n > 0) {
            const COLS: usize = 4;
            let sel = self.shot_sel;
            if k.key == "enter" && k.modifiers.control {
                cx.stop_propagation();
                if let Some(path) = self.shots.as_ref().and_then(|s| s.get(sel)).cloned() {
                    let acts = actions::actions_for_screenshot(&path);
                    if let Some(second) = acts.get(1) {
                        if self.run_action(&second.kind, window, cx) {
                            window.remove_window();
                        }
                    }
                }
                return;
            }
            let next = match k.key.as_str() {
                "left" => sel.saturating_sub(1),
                "right" => (sel + 1).min(count - 1),
                "up" => sel.saturating_sub(COLS),
                "down" => (sel + COLS).min(count - 1),
                "enter" => {
                    cx.stop_propagation();
                    self.copy_shot(sel, window, cx);
                    return;
                }
                _ => return,
            };
            self.shot_sel = next;
            self.shots_scroll.scroll_to_item(next);
            cx.stop_propagation();
            cx.notify();
        } else if self.chat.is_some() && k.key == "enter" {
            // 7. Chat mode submit
            let question = self.query.trim().to_string();
            if !question.is_empty() {
                self.send(question, window, cx);
            }
            cx.stop_propagation();
        } else if k.key == "enter" && k.modifiers.control {
            // 8. List mode quick secondary action (`Ctrl+Enter` = 2nd contextual action)
            if let Some(entry) = self.selected_entry(cx) {
                let acts = actions::actions_for(&entry);
                let chosen = acts.get(1).or_else(|| acts.first());
                if let Some(act) = chosen {
                    Self::record_frecency(entry.label.as_ref(), cx);
                    if self.run_action(&act.kind, window, cx) {
                        window.remove_window();
                    }
                }
            }
            cx.stop_propagation();
        }
    }

    fn entry_at(&self, ix: IndexPath) -> Option<Entry> {
        self.groups.get(ix.section)?.1.get(ix.row).cloned()
    }

    fn find_process_index(&self, pid: u32) -> Option<IndexPath> {
        for (si, (_, rows)) in self.groups.iter().enumerate() {
            for (ri, e) in rows.iter().enumerate() {
                if let Target::Process(p) = &e.target {
                    if p.pid == pid {
                        return Some(IndexPath::default().section(si).row(ri));
                    }
                }
            }
        }
        None
    }

    fn find_torrent_index(&self, id: &str) -> Option<IndexPath> {
        for (si, (_, rows)) in self.groups.iter().enumerate() {
            for (ri, e) in rows.iter().enumerate() {
                if let Target::Torrent(t) = &e.target {
                    if t.id == id {
                        return Some(IndexPath::default().section(si).row(ri));
                    }
                }
            }
        }
        None
    }

    /// Enter on a row. Returns whether the window should close.
    fn confirm(&mut self, ix: IndexPath, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.action_panel.is_some() || self.inspector.is_some() || self.rename_prompt.is_some() {
            return false;
        }
        let Some(entry) = self.entry_at(ix) else { return false };
        match &entry.target {
            Target::Ask(question) if !question.is_empty() => {
                self.send(question.clone(), window, cx);
                return false;
            }
            Target::Ask(_) => return false,
            Target::Mode(prefix) => {
                self.state.update(cx, |state, cx| state.set_query(*prefix, window, cx));
                return false;
            }
            Target::System(c) if c.needs_confirm() && self.armed.as_ref() != Some(&entry.label) => {
                self.armed = Some(entry.label.clone());
                self.rebuild(cx);
                cx.notify();
                return false;
            }
            Target::Process(_) if self.armed.as_ref() != Some(&entry.label) => {
                self.armed = Some(entry.label.clone());
                self.rebuild(cx);
                cx.notify();
                return false;
            }
            _ => {}
        }
        let acts = actions::actions_for(&entry);
        if let Some(first) = acts.first() {
            Self::record_frecency(entry.label.as_ref(), cx);
            return self.run_action(&first.kind, window, cx);
        }
        true
    }

    fn set_query(&mut self, query: &str, cx: &mut Context<Self>) {
        self.query = query.to_string();
        // In a chat the input is just the next message: no searching.
        if self.chat.is_some() {
            return;
        }
        self.armed = None;
        self.files.clear();
        let lower = query.trim_start().to_lowercase();
        let want_audio = shell_modes::vol_query(&lower).is_some();
        if want_audio != self.watching_audio {
            self.watching_audio = want_audio;
            if let Some(b) = shell_bridge(cx) {
                b.send(smooth_shell::ShellCmd::WatchAudioSessions(want_audio));
            }
        }
        if shell_modes::quick_query(&lower).is_some() {
            if let Some(b) = shell_bridge(cx) {
                b.send(smooth_shell::ShellCmd::RefreshScreens);
            }
        }
        self.ps_loading = ps_query(&lower).is_some();
        self.tor_loading = tor_query(&lower).is_some();
        self.rebuild(cx);
        cx.notify();
        self.search = None;
        if want_audio
            || shell_modes::usage_query(&lower).is_some()
            || shell_modes::timer_query(&lower).is_some()
            || shell_modes::media_query(&lower).is_some()
            || shell_modes::quick_query(&lower).is_some()
        {
            let query = query.to_string();
            self.search = Some(cx.spawn(async move |this, cx| loop {
                cx.background_executor().timer(Duration::from_millis(900)).await;
                let still_here = this.update(cx, |this, cx| {
                    if this.query != query {
                        return false;
                    }
                    if this.action_panel.is_none() && this.inspector.is_none() && this.rename_prompt.is_none() {
                        let sel = this.state.read(cx).selected_index();
                        this.rebuild(cx);
                        this.pending_select = sel;
                        cx.notify();
                    }
                    true
                });
                if !matches!(still_here, Ok(true)) {
                    break;
                }
            }));
            return;
        }
        if let Some(rest) = ps_query(&lower) {
            let (rest, query) = (rest.to_string(), query.to_string());
            self.search = Some(cx.spawn(async move |this, cx| loop {
                let q = rest.clone();
                let procs = cx.background_executor().spawn(async move { integrations::process_entries(&q) }).await;
                let still_here = this.update(cx, |this, cx| {
                    let same = this.query == query;
                    if !same {
                        return false;
                    }
                    this.ps_loading = false;
                    // Pause auto-refresh while an overlay or confirmation is active.
                    if this.action_panel.is_some()
                        || this.inspector.is_some()
                        || this.rename_prompt.is_some()
                        || this.armed.is_some()
                    {
                        return true;
                    }
                    let selected_pid = this.selected_entry(cx).and_then(|e| match e.target {
                        Target::Process(p) if p.pid != 0 => Some(p.pid),
                        _ => None,
                    });
                    this.files = procs;
                    this.rebuild(cx);
                    if let Some(pid) = selected_pid {
                        this.pending_select = this.find_process_index(pid);
                    }
                    cx.notify();
                    true
                });
                if !matches!(still_here, Ok(true)) {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(2)).await;
            }));
            return;
        }
        if let Some(rest) = tor_query(&lower) {
            let (rest, query) = (rest.to_string(), query.to_string());
            self.search = Some(cx.spawn(async move |this, cx| loop {
                let q = rest.clone();
                let torrents = cx
                    .background_executor()
                    .spawn(async move { integrations::torrent_entries(&q) })
                    .await;
                let still_here = this.update(cx, |this, cx| {
                    let same = this.query == query;
                    if !same {
                        return false;
                    }
                    this.tor_loading = false;
                    if this.action_panel.is_some()
                        || this.inspector.is_some()
                        || this.rename_prompt.is_some()
                        || this.armed.is_some()
                    {
                        return true;
                    }
                    let selected_id = this.selected_entry(cx).and_then(|e| match e.target {
                        Target::Torrent(t) => Some(t.id),
                        _ => None,
                    });
                    this.files = torrents;
                    this.rebuild(cx);
                    if let Some(id) = selected_id {
                        this.pending_select = this.find_torrent_index(&id);
                    }
                    cx.notify();
                    true
                });
                if !matches!(still_here, Ok(true)) {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(2)).await;
            }));
            return;
        }
        let is_mode = lower.starts_with(';')
            || lower.starts_with(':')
            || lower.starts_with("screenshot")
            || lower.starts_with("win ")
            || lower == "win"
            || lower.starts_with("clip")
            || lower.starts_with("arke")
            || lower.starts_with('?')
            || lower.starts_with("notify ")
            || lower.starts_with("proj")
            || shell_modes::is_shell_mode(&lower);
        if query.trim().chars().count() < 2 || is_mode || extras::calc(query).is_some() {
            return;
        }
        let query = query.to_string();
        self.search = Some(cx.spawn(async move |this, cx| {
            // Wait for a pause in typing: each Arke query starts a process.
            cx.background_executor().timer(Duration::from_millis(120)).await;
            let q = query.clone();
            let files = cx.background_executor().spawn(async move { arke::search(&q) }).await;
            let _ = this.update(cx, |this, cx| {
                if this.query == query {
                    this.files = files;
                    this.rebuild(cx);
                    cx.notify();
                }
            });
        }));
    }

    fn render_action_panel(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let panel = self.action_panel.as_ref()?;
        let (fg, muted, primary) = (cx.theme().foreground, cx.theme().muted_foreground, cx.theme().primary);
        let filtered = panel.filtered();
        let selected = panel.selected;
        let armed = panel.armed;
        let title = panel.title.clone();
        let filter_display: SharedString = if panel.filter.is_empty() {
            "Filter actions…".into()
        } else {
            panel.filter.clone().into()
        };
        let filter_is_empty = panel.filter.is_empty();
        let scroll = panel.scroll.clone();
        let view = cx.weak_entity();

        let mut list_items: Vec<gpui::AnyElement> = Vec::new();
        let mut last_section: Option<&'static str> = None;
        for (pos, (orig_ix, act)) in filtered.iter().enumerate() {
            if last_section != Some(act.section) {
                last_section = Some(act.section);
                list_items.push(
                    div()
                        .px_2p5()
                        .pt_2()
                        .pb_1()
                        .text_xs()
                        .text_color(muted)
                        .child(act.section)
                        .into_any_element(),
                );
            }
            let is_sel = pos == selected;
            let is_armed = armed == Some(*orig_ix);
            let danger_color = hsla(0.02, 0.85, 0.65, 1.);
            let icon_color = if act.destructive { danger_color } else { fg };
            let text_color = if act.destructive { danger_color } else { fg };
            let label = if is_armed {
                SharedString::from("Press Enter again to confirm")
            } else {
                act.label.clone()
            };
            let kind = act.kind.clone();
            let destructive = act.destructive;
            let orig_ix = *orig_ix;
            let view = view.clone();
            list_items.push(
                div()
                    .id(("act", pos))
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .px_2p5()
                    .py_1p5()
                    .mx_1()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .when(is_sel, |d| d.bg(hsla(0., 0., 1., 0.1)))
                    .hover(|s| s.bg(hsla(0., 0., 1., 0.08)))
                    .on_click(move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| {
                            if destructive && this.action_panel.as_ref().and_then(|p| p.armed) != Some(orig_ix) {
                                if let Some(p) = &mut this.action_panel {
                                    p.selected = pos;
                                    p.armed = Some(orig_ix);
                                }
                                cx.notify();
                                return;
                            }
                            if this.run_action(&kind, window, cx) {
                                window.remove_window();
                            }
                        });
                    })
                    .child(div().flex_none().text_color(icon_color).child(act.icon.clone()))
                    .child(div().flex_1().min_w_0().truncate().text_sm().text_color(text_color).child(label))
                    .children(act.detail.clone().map(|d| div().flex_none().text_xs().text_color(muted).child(d)))
                    .children(act.shortcut.map(|s| div().flex_none().text_xs().child(kbd(s, cx))))
                    .into_any_element(),
            );
        }

        if list_items.is_empty() {
            list_items.push(
                div()
                    .p_4()
                    .text_xs()
                    .text_color(muted)
                    .child("No matching actions")
                    .into_any_element(),
            );
        }

        Some(
            div()
                .absolute()
                .right_3()
                .bottom(px(46.))
                .w(px(330.))
                .max_h(px(340.))
                .flex()
                .flex_col()
                .rounded(px(10.))
                .border_1()
                .border_color(hsla(0., 0., 1., 0.12))
                .bg(hsla(235. / 360., 0.14, 0.10, 0.96))
                .overflow_hidden()
                .child(
                    div()
                        .px_3()
                        .py_2()
                        .border_b_1()
                        .border_color(hsla(0., 0., 1., 0.08))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(div().text_xs().font_medium().truncate().text_color(fg).child(title))
                        .child(div().size(px(6.)).rounded_full().bg(primary)),
                )
                .child(
                    div()
                        .id("action-panel-list")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&scroll)
                        .py_1()
                        .flex()
                        .flex_col()
                        .children(list_items),
                )
                .child(
                    div()
                        .px_3()
                        .py_2()
                        .border_t_1()
                        .border_color(hsla(0., 0., 1., 0.08))
                        .text_xs()
                        .text_color(if filter_is_empty { muted } else { fg })
                        .child(filter_display),
                ),
        )
    }

    fn render_inspector(&self, cx: &App) -> Option<gpui::Div> {
        let insp = self.inspector.as_ref()?;
        let (fg, muted, primary) = (cx.theme().foreground, cx.theme().muted_foreground, cx.theme().primary);
        let scroll = insp.scroll.clone();
        Some(
            div()
                .absolute()
                .inset_4()
                .bottom(px(52.))
                .flex()
                .flex_col()
                .rounded(px(10.))
                .border_1()
                .border_color(hsla(0., 0., 1., 0.12))
                .bg(hsla(235. / 360., 0.14, 0.10, 0.97))
                .overflow_hidden()
                .child(
                    div()
                        .px_4()
                        .py_2p5()
                        .border_b_1()
                        .border_color(hsla(0., 0., 1., 0.08))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(div().text_color(primary).child(IconName::Info))
                                .child(div().text_sm().font_medium().text_color(fg).child(insp.title.clone())),
                        )
                        .child(div().text_xs().text_color(muted).child("Ctrl+C copy · Esc back")),
                )
                .child(
                    div()
                        .id("inspector-body")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&scroll)
                        .p_4()
                        .text_sm()
                        .text_color(if insp.loading { muted } else { fg })
                        .child(insp.body.clone()),
                ),
        )
    }

    fn render_rename_prompt(&self, cx: &App) -> Option<gpui::Div> {
        let rename = self.rename_prompt.as_ref()?;
        let (fg, muted) = (cx.theme().foreground, cx.theme().muted_foreground);
        let parent = rename.path.parent().map(|p| p.display().to_string()).unwrap_or_default();
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(px(120.))
                .flex()
                .justify_center()
                .child(
                    div()
                        .w(px(460.))
                        .p_4()
                        .rounded(px(10.))
                        .border_1()
                        .border_color(hsla(0., 0., 1., 0.14))
                        .bg(hsla(235. / 360., 0.14, 0.10, 0.98))
                        .flex()
                        .flex_col()
                        .gap_2p5()
                        .child(div().text_sm().font_medium().text_color(fg).child("Rename"))
                        .child(div().text_xs().truncate().text_color(muted).child(parent))
                        .child(
                            div()
                                .px_3()
                                .py_2()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(cx.theme().primary)
                                .bg(hsla(0., 0., 1., 0.05))
                                .text_sm()
                                .text_color(fg)
                                .child(rename.input.clone()),
                        )
                        .children(rename.error.clone().map(|e| {
                            div().text_xs().text_color(hsla(0.02, 0.85, 0.65, 1.)).child(e)
                        }))
                        .child(div().text_xs().text_color(muted).child("Enter to rename · Esc to cancel")),
                ),
        )
    }
}

impl Render for Launcher {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Restore selection after `ps` auto-refresh.
        if let Some(ix) = self.pending_select.take() {
            self.state.update(cx, |s, cx| s.set_selected_index(Some(ix), window, cx));
        }

        let (muted, fg) = (cx.theme().muted_foreground, cx.theme().foreground);
        let cache = cx.global::<IconCache>();
        let missing: Vec<String> = self
            .groups
            .iter()
            .flat_map(|(_, g)| g.iter().filter_map(|e| icon_key(&e.target)))
            .filter(|k| !cache.tried.contains(k))
            .collect();
        let icon_of = |e: &Entry| icon_key(&e.target).and_then(|k| cache.loaded.get(&k).cloned());
        let rows: Vec<Vec<(Entry, Option<Arc<RenderImage>>)>> = self
            .groups
            .iter()
            .map(|(_, g)| g.iter().map(|e| (e.clone(), icon_of(e))).collect())
            .collect();
        load_icons(missing, cx.weak_entity(), cx);

        let view_for_rc = cx.weak_entity();
        let row = move |(e, real): &(Entry, Option<Arc<RenderImage>>)| {
            let real = real.clone();
            let entry_rc = e.clone();
            let view_rc = view_for_rc.clone();
            let art = match &e.target {
                Target::Game(g) => g.icon.as_ref().filter(|p| p.extension().is_some_and(|x| x == "jpg")).cloned(),
                _ => None,
            };
            let swatch_color = match &e.target {
                Target::StashItem(item) => item.color().map(|c| {
                    gpui::Rgba { r: c.r, g: c.g, b: c.b, a: 1.0 }
                }),
                _ => None,
            };
            let (tag, icon, tint) = kind(e);
            let (label, mut detail) = (e.label.clone(), e.detail.clone());
            if ["Application", "Arke command", "System", "Web", "Window", "Copy", "Arklight", "Extension"].contains(&detail.as_ref()) {
                detail = SharedString::default();
            }
            let armed = detail.as_ref() == "Press Enter again to confirm";
            CommandItem::new().label(e.label.clone()).child(move |_, _| {
                let entry_rc = entry_rc.clone();
                let view_rc = view_rc.clone();
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .w_full()
                    .min_w_0()
                    .py_0p5()
                    .on_mouse_down(MouseButton::Right, move |_, _, cx| {
                        let entry = entry_rc.clone();
                        let _ = view_rc.update(cx, |this, cx| this.open_action_panel_for_entry(entry, cx));
                    })
                    .child(match (swatch_color, real.clone(), art.clone()) {
                        (Some(rgba), _, _) => div()
                            .flex_none()
                            .size(px(26.))
                            .rounded(px(7.))
                            .bg(rgba)
                            .border_1()
                            .border_color(hsla(0., 0., 1., 0.25)),
                        (None, _, Some(path)) => div()
                            .flex_none()
                            .size(px(26.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(img(path).size(px(24.)).rounded(px(5.))),
                        (None, real, None) => match real {
                            Some(image) => div()
                                .flex_none()
                                .size(px(26.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(img(ImageSource::Render(image)).size(px(24.))),
                            None => div()
                                .flex_none()
                                .size(px(26.))
                                .rounded(px(7.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(Hsla { a: 0.16, ..tint })
                                .text_color(tint)
                                .child(icon.clone()),
                        },
                    })
                    .child(div().flex_none().text_color(fg).font_medium().child(label.clone()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .truncate()
                            .text_color(if armed { hsla(0.03, 0.85, 0.65, 1.) } else { muted })
                            .child(detail.clone()),
                    )
                    .child(div().flex_none().text_xs().text_color(muted).child(tag))
            })
        };

        let (on_query, on_confirm, on_select) = (cx.weak_entity(), cx.weak_entity(), cx.weak_entity());
        let empty_text: SharedString = if self.ps_loading {
            "Loading processes from Argus…".into()
        } else if self.tor_loading {
            "Loading torrents from rustTorrent…".into()
        } else {
            "No results".into()
        };
        let mut palette = Command::new(&self.state)
            .filterable(false)
            .bordered(false)
            .large()
            .max_h(px(372.))
            .placeholder(if self.chat.is_some() {
                "Ask a follow-up…"
            } else {
                "Search apps, files and commands…"
            })
            .empty(move |_, _, cx| div().p_6().text_sm().text_color(cx.theme().muted_foreground).child(empty_text.clone()))
            .on_query(move |q, _, cx| {
                let _ = on_query.update(cx, |this, cx| this.set_query(q, cx));
            })
            .on_select(move |_, _, cx| {
                let _ = on_select.update(cx, |_, cx| cx.notify());
            })
            .on_confirm(move |ix, window, cx| {
                let close = on_confirm.update(cx, |this, cx| this.confirm(ix, window, cx));
                if matches!(close, Ok(true)) {
                    window.remove_window();
                }
            })
            .on_cancel(|window, _| window.remove_window());

        // Dynamic footer hints from the currently selected item/mode
        let chatting = self.chat.is_some();
        let has_overlay = self.action_panel.is_some() || self.inspector.is_some() || self.rename_prompt.is_some();
        let selected_hints: Vec<gpui::Div> = if chatting {
            vec![hint("Send", "↵", cx)]
        } else if self.shots.is_some() {
            vec![hint("Copy", "↵", cx), hint("Paste", "Ctrl ↵", cx)]
        } else if let Some(entry) = self.selected_entry(cx) {
            let acts = actions::actions_for(&entry);
            let mut h = Vec::new();
            if let Some(first) = acts.first() {
                h.push(hint(short_hint_label(first.label.as_ref()), "↵", cx));
            }
            if let Some(second) = acts.get(1) {
                h.push(hint(short_hint_label(second.label.as_ref()), "Ctrl ↵", cx));
            }
            h
        } else {
            vec![hint("Open", "↵", cx)]
        };

        let view_for_actions_btn = cx.weak_entity();
        let actions_pill = div()
            .id("footer-actions-btn")
            .flex()
            .items_center()
            .gap_1p5()
            .px_1p5()
            .py_0p5()
            .rounded(px(5.))
            .cursor_pointer()
            .hover(|s| s.bg(hsla(0., 0., 1., 0.08)))
            .on_click(move |_, _, cx| {
                let _ = view_for_actions_btn.update(cx, |this, cx| {
                    if this.action_panel.is_some() {
                        this.action_panel = None;
                        cx.notify();
                    } else {
                        this.open_action_panel_for_current(cx);
                    }
                });
            })
            .child("Actions")
            .child(kbd("Ctrl K", cx));

        let esc_label = if has_overlay || chatting || self.armed.is_some() { "Back" } else { "Close" };

        let update_pill = cx.try_global::<UpdateState>().and_then(|u| u.available.clone()).filter(|_| !has_overlay).map(|info| {
            let view_upd = cx.weak_entity();
            let ver = info.version.clone();
            let entry = Entry {
                label: format!("Update Arklight to v{ver}").into(),
                detail: String::new().into(),
                target: Target::Update(info),
            };
            div()
                .id("footer-update-btn")
                .flex()
                .items_center()
                .gap_1()
                .px_1p5()
                .py_0p5()
                .rounded(px(5.))
                .cursor_pointer()
                .bg(Hsla { a: 0.16, ..cx.theme().primary })
                .text_color(cx.theme().primary)
                .hover(|s| s.bg(hsla(232. / 360., 0.9, 0.72, 0.24)))
                .on_click(move |_, _, cx| {
                    let e = entry.clone();
                    let _ = view_upd.update(cx, |this, cx| this.open_action_panel_for_entry(e, cx));
                })
                .child(format!("v{ver} available"))
        });

        let footer = div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(40.))
            .px_4()
            .border_t_1()
            .border_color(cx.theme().border)
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().size(px(8.)).rounded_full().bg(cx.theme().primary))
                    .child("Arklight")
                    .children(update_pill),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .children(selected_hints)
                    .child(actions_pill)
                    .child(hint(esc_label, "Esc", cx)),
            );

        if let Some(chat) = &self.chat {
            let turns = chat.lock().unwrap().turns.clone();
            let scroll = self.chat_scroll.clone();
            palette = palette.empty(move |_, _, cx| {
                let (muted, accent) = (cx.theme().muted_foreground, cx.theme().primary);
                div()
                    .id("chat")
                    .max_h(px(372.))
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .px_5()
                    .py_3()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .text_sm()
                    .children(turns.iter().enumerate().map(|(i, t)| {
                        let status = match (&t.status, t.done, t.answer.is_empty()) {
                            (Some(s), _, _) => Some(s.clone()),
                            (None, false, true) => {
                                Some("Thinking… (the first answer after a while loads the model, up to a minute)".into())
                            }
                            _ => None,
                        };
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div().flex().justify_end().child(
                                    div()
                                        .max_w(px(520.))
                                        .px_3()
                                        .py_2()
                                        .rounded(px(10.))
                                        .bg(Hsla { a: 0.22, ..accent })
                                        .child(t.question.clone()),
                                ),
                            )
                            .children(status.map(|s| div().text_xs().italic().text_color(muted).child(s)))
                            .when(!t.answer.is_empty(), |d| {
                                d.child(TextView::markdown(("answer", i), t.answer.clone()).selectable(true))
                            })
                    }))
            });
        }
        if let Some(shots) = &self.shots {
            let keys: Vec<String> = shots.iter().map(|p| format!("thumb:{}", p.display())).collect();
            let cache = cx.global::<IconCache>();
            let missing: Vec<String> = keys.iter().filter(|k| !cache.tried.contains(*k)).cloned().collect();
            let thumbs: Vec<Option<Arc<RenderImage>>> = keys.iter().map(|k| cache.loaded.get(k).cloned()).collect();
            load_icons(missing, cx.weak_entity(), cx);
            let (sel, scroll, view) = (self.shot_sel, self.shots_scroll.clone(), cx.weak_entity());
            let names: Vec<SharedString> = shots
                .iter()
                .map(|p| p.file_stem().unwrap_or_default().to_string_lossy().to_string().into())
                .collect();
            palette = palette.empty(move |_, _, cx| {
                let (muted, accent) = (cx.theme().muted_foreground, cx.theme().primary);
                if names.is_empty() {
                    return div().p_6().text_sm().text_color(muted).child("No screenshots found");
                }
                div().child(
                    div()
                        .id("shots")
                        .max_h(px(372.))
                        .overflow_y_scroll()
                        .track_scroll(&scroll)
                        .p_3()
                        .flex()
                        .flex_wrap()
                        .gap_3()
                        .children(thumbs.iter().zip(&names).enumerate().map(|(i, (thumb, name))| {
                            let view_l = view.clone();
                            let view_r = view.clone();
                            div()
                                .id(("shot", i))
                                .w(px(162.))
                                .flex()
                                .flex_col()
                                .gap_1()
                                .cursor_pointer()
                                .on_click(move |_, window, cx| {
                                    let _ = view_l.update(cx, |this, cx| this.copy_shot(i, window, cx));
                                })
                                .on_mouse_down(MouseButton::Right, move |_, _, cx| {
                                    let _ = view_r.update(cx, |this, cx| this.open_action_panel_for_shot(i, cx));
                                })
                                .child(
                                    div()
                                        .h(px(100.))
                                        .rounded(px(8.))
                                        .overflow_hidden()
                                        .border_2()
                                        .border_color(if i == sel { accent } else { hsla(0., 0., 1., 0.06) })
                                        .bg(hsla(0., 0., 1., 0.04))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .children(thumb.clone().map(|t| {
                                            gpui::StyledImage::object_fit(
                                                img(ImageSource::Render(t)).size_full(),
                                                gpui::ObjectFit::Contain,
                                            )
                                        })),
                                )
                                .child(div().text_xs().truncate().text_color(if i == sel { fg } else { muted }).child(name.clone()))
                        })),
                )
            });
        }
        let groups_to_show = if self.chat.is_some() { 0 } else { self.groups.len() };
        for ((title, _), entries) in self.groups.iter().zip(&rows).take(groups_to_show) {
            palette = palette.group(CommandGroup::new().label(title.clone()).items(entries.iter().map(row.clone())));
        }

        let action_panel_el = self.render_action_panel(cx);
        let inspector_el = self.render_inspector(cx);
        let rename_el = self.render_rename_prompt(cx);
        let backdrop = has_overlay.then(|| {
            let view_bg = cx.weak_entity();
            div()
                .id("overlay-backdrop")
                .absolute()
                .inset_0()
                .on_click(move |_, _, cx| {
                    let _ = view_bg.update(cx, |this, cx| {
                        this.action_panel = None;
                        this.inspector = None;
                        this.rename_prompt = None;
                        cx.notify();
                    });
                })
        });

        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(hsla(235. / 360., 0.12, 0.085, 0.78))
            .overflow_hidden()
            .text_color(fg)
            .child(div().flex_1().min_h_0().child(palette))
            .child(footer)
            .children(backdrop)
            .children(inspector_el)
            .children(rename_el)
            .children(action_panel_el)
    }
}

/// A small "Copied" note near the bottom of the screen that fades after a second.
struct Toast(SharedString);

impl Render for Toast {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .gap_2()
            .bg(hsla(235. / 360., 0.12, 0.085, 0.9))
            .text_sm()
            .text_color(cx.theme().foreground)
            .child(div().text_color(cx.theme().primary).child(IconName::Check))
            .child(self.0.clone())
    }
}

fn toast(text: impl Into<SharedString>, cx: &mut App) {
    let text: SharedString = text.into();
    let Some(display) = cx.primary_display() else { return };
    let screen = display.bounds();
    let size = size(px((90. + 7.5 * text.chars().count() as f32).clamp(210., 620.)), px(44.));
    let origin = gpui::point(screen.center().x - size.width / 2., screen.bottom() - px(150.));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin, size })),
        titlebar: None,
        kind: WindowKind::PopUp,
        // Shown without taking focus, so the app behind keeps it for pasting.
        focus: false,
        show: true,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Blurred,
        ..Default::default()
    };
    let handle = cx.open_window(options, move |_, cx| cx.new(|_| Toast(text)));
    cx.spawn(async move |cx| {
        let Ok(handle) = handle.await else { return };
        let _ = cx.update(|_| extras::round_corners());
        cx.background_executor().timer(Duration::from_millis(1100)).await;
        let _ = cx.update(|cx| handle.update(cx, |_, window, _| window.remove_window()));
    })
    .detach();
}

fn toggle(cx: &mut App) {
    if let Some(handle) = cx.global::<OpenWindow>().0 {
        if handle.update(cx, |_, window, _| window.remove_window()).is_ok() {
            cx.global_mut::<OpenWindow>().0 = None;
            return;
        }
    }
    if let Some(b) = shell_bridge(cx) {
        b.close_panels();
    }
    let bounds = Bounds::centered(None, size(px(720.), px(476.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        kind: WindowKind::PopUp,
        focus: true,
        show: true,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Blurred,
        ..Default::default()
    };
    let handle = cx.open_window(options, |window, cx| {
        let view = cx.new(|cx| Launcher::new(window, cx));
        cx.new(|cx| Root::new(view, window, cx))
    });
    cx.spawn(async move |cx| {
        if let Ok(handle) = handle.await {
            let _ = cx.update(|cx| {
                let _ = handle.update(cx, |_, window, _| window.activate_window());
                extras::round_corners();
                cx.global_mut::<OpenWindow>().0 = Some(handle.into());
            });
        }
    })
    .detach();
}

fn main() {
    // Match Smooth's DPI awareness before any window or helper runs.
    unsafe {
        let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
    }
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    // Dispatch Smooth's spawned helper subcommands (--guard, --watch, --strip, --restore, --claude-statusline)
    // BEFORE acquiring Arklight's single-instance mutex or initializing GPUI!
    if let Some(code) = smooth_shell::dispatch_cli(&raw_args) {
        std::process::exit(code);
    }

    let after_update = raw_args.iter().any(|a| a == "--after-update");
    let trial = raw_args.iter().any(|a| a == "--try");
    // Already running: that copy opens the launcher instead (wait briefly after a self-update relaunch).
    // --background (logon) starts without opening the launcher.
    let background = raw_args.iter().any(|a| a == "--background");
    let Some(show_signal) = extras::single_instance(after_update, background) else { return };
    std::thread::spawn(updater::cleanup_old_binary);
    let catalog = system_entries();

    // Start Smooth's embedded DirectComposition shell on its dedicated STA thread.
    // Its unified WH_KEYBOARD_LL hook handles Win, Win+V, Win+A, Win+1-9, Alt+Tab, Volume, & Snip.
    let launcher_wakeup = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let wakeup_cb = launcher_wakeup.clone();
    let shell_bridge_init = smooth_shell::start_shell(
        trial,
        Arc::new(move || {
            wakeup_cb.store(true, std::sync::atomic::Ordering::SeqCst);
        }),
    )
    .ok();

    // Alt+Space like Raycast; Ctrl+Alt+Space if another launcher already holds it.
    let hotkeys = GlobalHotKeyManager::new().expect("hotkey manager");
    let _ = hotkeys
        .register(HotKey::new(Some(Modifiers::ALT), Code::Space))
        .or_else(|_| hotkeys.register(HotKey::new(Some(Modifiers::ALT | Modifiers::CONTROL), Code::Space)));

    gpui_platform::application()
        .with_assets(gpui_kit_assets::Assets)
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx| {
            gpui_component::init(cx);
            apply_theme(cx);
            let legacy_clips = ClipHistory::load();
            if let Some(b) = &shell_bridge_init {
                if !legacy_clips.0.is_empty() {
                    let migrate: Vec<(String, bool)> = legacy_clips
                        .0
                        .iter()
                        .map(|c| (c.text.clone(), c.pinned))
                        .collect();
                    let b_mig = b.clone();
                    // Allow the shell thread a brief moment to attach its Link, then migrate once.
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(600));
                        b_mig.send(smooth_shell::ShellCmd::ImportLegacyClips(migrate));
                    });
                }
            }
            cx.set_global(Catalog(catalog));
            cx.set_global(OpenWindow::default());
            cx.set_global(legacy_clips);
            cx.set_global(ShellState(shell_bridge_init));
            cx.set_global(FrecencyState(extras::Frecency::load()));
            cx.set_global(UpdateState::default());
            cx.set_global(IconCache::default());
            if after_update {
                toast(format!("Updated to Arklight v{}", updater::CURRENT_VERSION), cx);
            }
            // Background update check on startup (after 5 s) and once every 24 hours.
            cx.spawn(async move |cx| {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                loop {
                    let found = cx
                        .background_executor()
                        .spawn(async { updater::check_latest(false) })
                        .await;
                    if let Ok(Some(info)) = found {
                        let _ = cx.update(|cx| {
                            cx.global_mut::<UpdateState>().available = Some(info);
                        });
                    }
                    cx.background_executor().timer(Duration::from_secs(86_400)).await;
                }
            })
            .detach();
            // Exchange rates: the source updates once a day; retry sooner while offline.
            cx.spawn(async move |cx| loop {
                let ok = cx.background_executor().spawn(async { extras::refresh_rates() }).await;
                cx.background_executor().timer(Duration::from_secs(if ok { 43_200 } else { 600 })).await;
            })
            .detach();
            cx.spawn(async move |cx| {
                let _keep = hotkeys;
                loop {
                    cx.background_executor().timer(Duration::from_millis(30)).await;
                    if extras::show_requested(show_signal) {
                        // Open, never close: launching the app should always bring it up.
                        let _ = cx.update(|cx| {
                            let open = cx.global::<OpenWindow>().0.is_some_and(|h| h.update(cx, |_, _, _| ()).is_ok());
                            if !open {
                                toggle(cx);
                            }
                        });
                    }
                    if launcher_wakeup.swap(false, std::sync::atomic::Ordering::SeqCst) {
                        let _ = cx.update(toggle);
                    }
                    while let Ok(event) = GlobalHotKeyEvent::receiver().try_recv() {
                        if event.state == HotKeyState::Pressed {
                            extras::close_stray_window_menu();
                            let _ = cx.update(toggle);
                        }
                    }
                }
            })
            .detach();
            // Games, projects, PhoneBox, LLM switches and Tier 3 extensions load in the background too.
            cx.spawn(async move |cx| {
                let extra = cx
                    .background_executor()
                    .spawn(async {
                        let mut v = integrations::steam_games();
                        v.extend(integrations::epic_games());
                        v.extend(integrations::projects());
                        v.extend(integrations::phonebox_entries());
                        v.extend(integrations::llm_entries());
                        v.extend(extensions::load_entries());
                        v
                    })
                    .await;
                let _ = cx.update(|cx| {
                    let keys: Vec<String> = extra.iter().filter_map(|e| icon_key(&e.target)).collect();
                    cx.global_mut::<Catalog>().0.extend(extra);
                    let nobody = cx.new(|_| ()).downgrade();
                    load_icons(keys, nobody, cx);
                });
            })
            .detach();
            // At logon Arklight can be up before Arke, which file search and these commands need: start it and retry.
            cx.spawn(async move |cx| {
                for attempt in 0..60 {
                    let commands = cx.background_executor().spawn(async { arke::commands() }).await;
                    if !commands.is_empty() {
                        let _ = cx.update(|cx| cx.global_mut::<Catalog>().0.extend(commands));
                        return;
                    }
                    let Some(exe) = arke::arke_exe() else { return };
                    if attempt == 0 {
                        let _ = std::process::Command::new(exe).arg("--background").spawn();
                    }
                    cx.background_executor().timer(Duration::from_secs(5)).await;
                }
            })
            .detach();
            // Apps load in the background so the window shows at once.
            cx.spawn(async move |cx| {
                let apps = cx.background_executor().spawn(async { installed_apps() }).await;
                let _ = cx.update(|cx| {
                    let keys: Vec<String> = apps.iter().filter_map(|a| icon_key(&a.target)).collect();
                    let catalog = &mut cx.global_mut::<Catalog>().0;
                    catalog.splice(0..0, apps);
                    let games: std::collections::HashSet<String> = catalog
                        .iter()
                        .filter(|e| matches!(e.target, Target::Game(..)))
                        .map(|e| e.label.to_lowercase())
                        .collect();
                    catalog.retain(|e| !(matches!(e.target, Target::App(_)) && games.contains(&e.label.to_lowercase())));
                    // Preload every app icon so they show instantly; files load as they appear.
                    let nobody = cx.new(|_| ()).downgrade();
                    load_icons(keys, nobody, cx);
                });
            })
            .detach();
            if !background {
                toggle(cx);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn finds_installed_store_apps() {
        assert!(installed_apps().iter().any(|a| a.label.as_ref() == "Spotify"));
    }
}
