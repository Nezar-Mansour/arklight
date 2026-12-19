// Arklight: a Raycast-style launcher that uses Arke's index for file search.
#![windows_subsystem = "windows"]

mod extras;
mod icons;
mod integrations;

use std::{
    io::Write,
    sync::Arc,
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Command as Process, Stdio},
    time::Duration,
};

use global_hotkey::{
    GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState,
    hotkey::{Code, HotKey, Modifiers},
};
use gpui::{
    AnyWindowHandle, App, prelude::FluentBuilder, AppContext, Bounds, ClipboardItem, Context, Entity, Global,
    InteractiveElement, IntoElement, StatefulInteractiveElement, ParentElement, QuitMode, Render, SharedString,
    Styled, Task, Window, WindowBounds, WindowKind, WindowOptions, Hsla, ImageSource, RenderImage, img, WindowBackgroundAppearance, div, hsla, px, size,
};
use gpui_component::{
    text::TextView,
    ActiveTheme, IconName, IndexPath, Root, Sizable, StyledExt, Theme, ThemeMode,
    command::{Command, CommandGroup, CommandItem, CommandState},
};
use nucleo_matcher::{
    Config, Matcher,
    pattern::{CaseMatching, Normalization, Pattern},
};
use serde_json::{Value, json};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Debug, PartialEq)]
enum Target {
    /// A Start menu app id, launched through shell:AppsFolder.
    App(String),
    Open(PathBuf),
    Folder(PathBuf),
    ArkeCommand(String),
    /// Put text on the clipboard (calculator results, snippets, clipboard history).
    Copy(String),
    /// Copy text and paste it into the app behind Arklight (emoji, textmoji).
    Paste(String),
    Url(String),
    /// A top-level window and the program behind it (for its icon).
    Window(isize, String),
    System(extras::System),
    /// Switch the launcher to a mode by typing its prefix, e.g. "win ".
    Mode(&'static str),
    /// Run a program with arguments, no console window.
    Run(String, Vec<String>),
    /// POST a text body to a local URL (PhoneBox).
    Post(String, String),
    /// A game: its launch URL and an icon (Steam's cached .jpg or the game's exe).
    Game(String, Option<PathBuf>),
    /// A git folder: Enter opens it in Arke, Ctrl+Enter opens a terminal there.
    Project(PathBuf),
    /// Ask the local LLM.
    Ask(String),
    /// A running process (pid, exe name), listed by Argus: Enter twice ends it.
    Kill(u32, String),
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

/// Text copied while Arklight runs, newest first. Memory only: never written to disk.
/// shortcut: it also keeps text password managers copy, upgrade to honour
/// ExcludeClipboardContentFromMonitorProcessing if that matters.
#[derive(Default)]
struct ClipHistory(Vec<String>);
impl Global for ClipHistory {}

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
        Target::Window(_, exe) if !exe.is_empty() => Some(exe.clone()),
        Target::Game(_, Some(icon)) if icon.extension().is_some_and(|e| e == "exe") => Some(icon.display().to_string()),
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

fn arke_exe() -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(r"Programs\Arke\arke.exe");
    p.exists().then_some(p)
}

/// One request to Arke's integration API (`arke.exe --api -`). Blocking: call off the UI thread.
fn arke_api(request: Value) -> Option<Value> {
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

fn arke_search(query: &str) -> Vec<Entry> {
    let reply = arke_api(json!({"v": 1, "cmd": "search", "query": query, "limit": 80, "scope": "computer"}));
    let Some(hits) = reply.as_ref().and_then(|r| r["hits"].as_array()) else {
        return Vec::new();
    };
    hits.iter()
        .filter(|h| !h["path"].as_str().is_some_and(extras::is_noise))
        .take(8)
        .filter_map(|h| {
            let path = PathBuf::from(h["path"].as_str()?);
            let label = path.file_name()?.to_string_lossy().to_string();
            let detail = path.parent().map(|p| p.display().to_string()).unwrap_or_default();
            let target = if h["is_dir"].as_bool() == Some(true) {
                Target::Folder(path)
            } else {
                Target::Open(path)
            };
            Some(Entry { label: label.into(), detail: detail.into(), target })
        })
        .collect()
}

fn arke_commands() -> Vec<Entry> {
    let reply = arke_api(json!({"v": 1, "cmd": "commands"}));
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

/// Every app in the Start menu, Store apps included, from Windows' own list (`Get-StartApps`).
/// Blocking (about a second): call off the UI thread.
fn installed_apps() -> Vec<Entry> {
    let out = Process::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command",
            "[Console]::OutputEncoding=[Text.Encoding]::UTF8; Get-StartApps | ConvertTo-Json -Compress"])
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

/// Best matches of `query` in `entries` with their tier: direct matches first, then fuzzy score.
fn rank(query: &str, entries: &[Entry], limit: usize) -> Vec<(Entry, u8)> {
    let pattern = Pattern::parse(query, CaseMatching::Ignore, Normalization::Smart);
    let mut matcher = Matcher::new(Config::DEFAULT);
    let mut hits: Vec<(Entry, u8, u32)> = pattern
        .match_list(entries.iter(), &mut matcher)
        .into_iter()
        .map(|(e, score)| (e.clone(), tier(&e.label, query), score))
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
    if integrations::argus_exe().is_some() {
        entries.push(mode("Processes", "Type ps, ps mem or ps chrome", "ps "));
    }
    if let Some(path) = extras::snippets_path() {
        entries.push(Entry { label: "Edit snippets".into(), detail: path.display().to_string().into(), target: Target::Open(path) });
    }
    entries.push(Entry { label: "Quit Arklight".into(), detail: "Arklight".into(), target: Target::Quit });
    entries
}

fn launch(target: &Target, cx: &mut App) {
    match target.clone() {
        Target::Open(path) => cx.open_with_system(&path),
        Target::App(id) => {
            let _ = Process::new("explorer.exe").arg(format!("shell:AppsFolder\\{id}")).spawn();
        }
        Target::Folder(path) => {
            let fallback = path.clone();
            cx.background_executor()
                .spawn(async move {
                    let ok = arke_api(json!({"v": 1, "cmd": "open", "path": path}))
                        .is_some_and(|r| r["ok"] == true);
                    // No Arke: open the folder with the system's file manager instead.
                    if !ok {
                        let _ = Process::new("explorer.exe").arg(fallback).spawn();
                    }
                })
                .detach();
        }
        Target::ArkeCommand(id) => {
            cx.background_executor()
                .spawn(async move { arke_api(json!({"v": 1, "cmd": "run", "id": id})) })
                .detach();
        }
        Target::Copy(text) => {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            toast("Copied", cx);
        }
        Target::Paste(text) => {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            extras::paste();
        }
        Target::Url(url) => cx.open_url(&url),
        Target::Window(hwnd, _) => extras::focus_window(hwnd),
        Target::System(cmd) => cmd.run(),
        Target::Mode(_) | Target::Ask(_) => {}
        Target::Kill(pid, name) => match integrations::kill(pid, &name) {
            Ok(()) => toast(format!("Ended {name}"), cx),
            Err(e) => toast(format!("Couldn't end {name}: {e}"), cx),
        },
        Target::Run(program, args) => {
            let _ = Process::new(program).args(args).creation_flags(CREATE_NO_WINDOW).spawn();
        }
        Target::Post(url, body) => {
            cx.background_executor().spawn(async move { integrations::post(&url, &body) }).detach();
        }
        Target::Game(url, _) => cx.open_url(&url),
        Target::Project(path) => launch(&Target::Folder(path), cx),
        Target::Quit => cx.quit(),
    }
}

/// Ctrl+Enter: show a file or folder in Arke instead of opening it.
fn reveal(target: &Target, cx: &mut App) {
    if let Target::Project(path) = target {
        let _ = Process::new("wt.exe").arg("-d").arg(path).spawn();
    } else if let Target::Kill(pid, _) = target {
        // Show the program's file in Arke.
        if let Some(path) = integrations::process_path(*pid) {
            launch(&Target::Folder(path), cx);
        }
    } else if let Target::Paste(text) = target {
        launch(&Target::Copy(text.clone()), cx);
    } else if let Target::Open(path) | Target::Folder(path) = target {
        launch(&Target::Folder(path.clone()), cx);
    } else {
        launch(target, cx);
    }
}

/// How a row looks: its tag on the right, its icon and the tint of its icon chip.
fn kind(e: &Entry) -> (&'static str, IconName, Hsla) {
    let tint = |h: f32| hsla(h / 360., 0.75, 0.62, 1.);
    match &e.target {
        Target::App(_) => ("Application", IconName::SquareTerminal, tint(222.)),
        Target::Folder(_) => ("Folder", IconName::Folder, tint(40.)),
        Target::Open(_) => ("File", IconName::File, tint(32.)),
        Target::ArkeCommand(_) => ("Arke", IconName::Search, tint(265.)),
        Target::Copy(_) => ("Copy", IconName::Copy, tint(150.)),
        Target::Paste(_) => ("Emoji", IconName::Star, tint(48.)),
        Target::Url(_) => ("Web", IconName::Globe, tint(190.)),
        Target::Window(..) => ("Window", IconName::PanelLeft, tint(330.)),
        Target::System(_) | Target::Quit => ("System", IconName::Settings, hsla(0., 0., 0.7, 1.)),
        Target::Mode(_) => ("Mode", IconName::ChevronRight, tint(265.)),
        Target::Run(..) => ("LLM", IconName::Cpu, tint(280.)),
        Target::Post(..) => ("PhoneBox", IconName::Bell, tint(160.)),
        Target::Game(..) => ("Game", IconName::SquareTerminal, tint(10.)),
        Target::Project(_) => ("Project", IconName::Folder, tint(200.)),
        Target::Ask(_) => ("Ask", IconName::Bot, tint(280.)),
        Target::Kill(..) => ("Process", IconName::Cpu, tint(0.)),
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
    const ORDER: [(&str, &str); 13] = [
        ("Ask", "Ask"), ("Copy", "Calculator"), ("Application", "Applications"), ("Game", "Games"),
        ("LLM", "Commands"), ("Arke", "Commands"), ("System", "Commands"), ("Mode", "Commands"),
        ("PhoneBox", "PhoneBox"), ("Project", "Projects"), ("Folder", "Files"), ("File", "Files"), ("Web", "Web"),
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

fn kbd(key: &'static str, cx: &App) -> gpui::Div {
    div().px_1p5().rounded(px(4.)).bg(hsla(0., 0., 1., 0.08)).text_color(cx.theme().foreground).child(key)
}

fn hint(label: &'static str, key: &'static str, cx: &App) -> gpui::Div {
    div().flex().items_center().gap_1p5().child(label).child(kbd(key, cx))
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
            let score = if q.is_empty() { 1 } else { word_score(name, q).max(code.iter().map(|c| word_score(c, q)).max().unwrap_or(0)) };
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
    ["ps", "kill"].iter().find_map(|p| lower.strip_prefix(p).filter(|r| r.is_empty() || r.starts_with(' ')))
}

/// One line for a clipboard or snippet row.
fn one_line(text: &str) -> String {
    let line: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() > 90 { format!("{}…", line.chars().take(90).collect::<String>()) } else { line }
}

struct Launcher {
    state: Entity<CommandState>,
    query: String,
    files: Vec<Entry>,
    shown: Vec<Entry>,
    groups: Vec<(SharedString, Vec<Entry>)>,
    search: Option<Task<()>>,
    /// The restart/shut down/sign out row waiting for its second Enter.
    armed: Option<SharedString>,
    /// The chat with the local LLM, once a `?` question has been asked.
    chat: Option<Arc<std::sync::Mutex<integrations::Chat>>>,
    chat_task: Option<Task<()>>,
    chat_scroll: gpui::ScrollHandle,
    /// The screenshots grid, while the query starts with "screenshot".
    shots: Option<Vec<PathBuf>>,
    shot_sel: usize,
    shots_scroll: gpui::ScrollHandle,
    /// Our keys run before the search box's own bindings (Enter, arrows), which would eat them.
    _keys: gpui::Subscription,
}

impl Launcher {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = cx.new(|cx| CommandState::new(window, cx));
        state.update(cx, |state, cx| state.focus(window, cx));
        // Close when the user clicks away, like Raycast.
        cx.observe_window_activation(window, |_, window, _| {
            if !window.is_window_active() {
                window.remove_window();
            }
        })
        .detach();
        let view = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            let _ = view.update(cx, |this, cx| this.on_key(&event.keystroke, window, cx));
        });
        let mut this = Self { state, query: String::new(), files: Vec::new(), shown: Vec::new(), groups: Vec::new(), search: None, armed: None, chat: None, chat_task: None, chat_scroll: gpui::ScrollHandle::new(), shots: None, shot_sel: 0, shots_scroll: gpui::ScrollHandle::new(), _keys: keys };
        this.rebuild(cx);
        this
    }

    fn rebuild(&mut self, cx: &App) {
        let query = self.query.trim_start();
        let lower = query.to_lowercase();
        self.shots = None;
        if let Some(rest) = lower.strip_prefix("screenshot") {
            let rest = rest.trim_start_matches('s').trim();
            // shortcut: newest 120 only (thumbnails stay in memory), page or virtualize if people need older ones.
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
        let mode = if query.is_empty() {
            Some("Suggestions")
        } else if lower.starts_with("win") {
            Some("Windows")
        } else if lower.starts_with("clip") {
            Some("Clipboard history")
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
        } else {
            None
        };
        self.shown = if query.is_empty() {
            // Nothing typed yet: offer the modes so they're discoverable.
            cx.global::<Catalog>().0.iter().filter(|e| matches!(e.target, Target::Mode(_))).cloned().collect()
        } else if let Some(rest) = lower.strip_prefix("win").filter(|r| r.is_empty() || r.starts_with(' ')) {
            let windows: Vec<Entry> = extras::open_windows()
                .into_iter()
                .map(|(hwnd, title)| Entry {
                    label: title.into(),
                    detail: "Window".into(),
                    target: Target::Window(hwnd, icons::window_exe(hwnd).unwrap_or_default()),
                })
                .collect();
            if rest.trim().is_empty() { windows } else { rank(rest.trim(), &windows, 30).into_iter().map(|(e, _)| e).collect() }
        } else if let Some(rest) = lower.strip_prefix("clip").filter(|r| r.is_empty() || r.starts_with(' ')) {
            let rest = rest.trim();
            cx.global::<ClipHistory>()
                .0
                .iter()
                .filter(|t| rest.is_empty() || t.to_lowercase().contains(rest))
                .take(50)
                .map(|t| Entry { label: one_line(t).into(), detail: "Copy".into(), target: Target::Copy(t.clone()) })
                .collect()
        } else if let Some(q) = query.strip_prefix('?') {
            let q = q.trim();
            let off = integrations::game_mode_on();
            vec![Entry {
                label: if q.is_empty() { "Type a question after ?".into() } else { format!("Ask Qwen: {q}").into() },
                detail: if off { "Game mode is on: the LLM is off".into() } else { "Enter to ask".into() },
                target: Target::Ask(q.to_string()),
            }]
        } else if ps_query(&lower).is_some() {
            // Filled in by set_query from Argus, and refreshed while the mode is open.
            self.files.clone()
        } else if let Some(text) = query.strip_prefix("notify ").or_else(|| query.strip_prefix("Notify ")) {
            vec![Entry {
                label: format!("Send to phone: {}", text.trim()).into(),
                detail: "Shows as a notice on the desk panel".into(),
                target: integrations::notify_target(text.trim()),
            }]
        } else if let Some(rest) = lower.strip_prefix("proj") {
            let projects: Vec<Entry> =
                cx.global::<Catalog>().0.iter().filter(|e| matches!(e.target, Target::Project(_))).cloned().collect();
            if rest.trim().is_empty() { projects } else { rank(rest.trim(), &projects, 30).into_iter().map(|(e, _)| e).collect() }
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
                .map(|(name, text)| Entry { label: format!(";{name}").into(), detail: one_line(&text).into(), target: Target::Copy(text) })
                .collect();
            if rest.trim().is_empty() { snippets } else { rank(rest.trim(), &snippets, 20).into_iter().map(|(e, _)| e).collect() }
        } else {
            let mut shown = Vec::new();
            if let Some(result) = extras::calc(query) {
                shown.push(Entry { label: format!("= {result}").into(), detail: "Enter copies the result".into(), target: Target::Copy(result) });
            }
            // Apps and commands, then files; a stable sort by tier lifts exact and prefix matches
            // of either kind above weaker ones, keeping apps first within a tier.
            let mut ranked: Vec<(Entry, u8)> = rank(query, &cx.global::<Catalog>().0, 12);
            let direct = ranked.iter().filter(|(_, t)| *t > 0).count();
            let mut fuzzy = 0;
            ranked.retain(|(_, t)| *t > 0 || { fuzzy += 1; fuzzy + direct <= 3 });
            ranked.extend(self.files.iter().map(|f| (f.clone(), tier(&f.label, query))));
            ranked.sort_by_key(|(_, t)| std::cmp::Reverse(*t));
            shown.extend(ranked.into_iter().map(|(e, _)| e));
            shown.push(Entry {
                label: format!("Search Google for “{}”", query.trim()).into(),
                detail: "Web".into(),
                target: Target::Url(extras::google_url(query)),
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
        // Redraw a few times a second while tokens arrive, keeping the newest text in view.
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

    /// Enter and arrows for the screenshots grid and the chat, Ctrl+Enter for rows.
    fn on_key(&mut self, k: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(count) = self.shots.as_ref().map(|s| s.len()).filter(|n| *n > 0) {
            const COLS: usize = 4;
            let sel = self.shot_sel;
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
            let question = self.query.trim().to_string();
            if !question.is_empty() {
                self.send(question, window, cx);
            }
            cx.stop_propagation();
        } else if k.key == "enter" && k.modifiers.control {
            if let Some(entry) = self.state.read(cx).selected_index().and_then(|ix| self.entry_at(ix)) {
                reveal(&entry.target, cx);
                window.remove_window();
            }
            cx.stop_propagation();
        }
    }

    fn entry_at(&self, ix: IndexPath) -> Option<Entry> {
        self.groups.get(ix.section)?.1.get(ix.row).cloned()
    }

    /// Enter on a row. Returns whether the window should close.
    fn confirm(&mut self, ix: IndexPath, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(entry) = self.entry_at(ix) else { return false };
        match entry.target {
            Target::Ask(question) if !question.is_empty() => {
                self.send(question, window, cx);
                false
            }
            Target::Ask(_) => false,
            Target::Mode(prefix) => {
                self.state.update(cx, |state, cx| state.set_query(prefix, window, cx));
                false
            }
            Target::System(_) | Target::Kill(..)
                if (matches!(entry.target, Target::Kill(..)) || matches!(&entry.target, Target::System(c) if c.needs_confirm()))
                    && self.armed.as_ref() != Some(&entry.label) =>
            {
                self.armed = Some(entry.label.clone());
                self.rebuild(cx);
                cx.notify();
                false
            }
            target => {
                launch(&target, cx);
                true
            }
        }
    }

    fn set_query(&mut self, query: &str, cx: &mut Context<Self>) {
        self.query = query.to_string();
        // In a chat the input is just the next message: no searching.
        if self.chat.is_some() {
            return;
        }
        self.armed = None;
        self.files.clear();
        self.rebuild(cx);
        cx.notify();
        self.search = None;
        let lower = query.trim_start().to_lowercase();
        if let Some(rest) = ps_query(&lower) {
            let (rest, query) = (rest.to_string(), query.to_string());
            self.search = Some(cx.spawn(async move |this, cx| loop {
                let q = rest.clone();
                let procs = cx.background_executor().spawn(async move { integrations::process_entries(&q) }).await;
                let still_here = this.update(cx, |this, cx| {
                    let same = this.query == query;
                    if same {
                        this.files = procs;
                        this.rebuild(cx);
                        cx.notify();
                    }
                    same
                });
                if !matches!(still_here, Ok(true)) {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(2)).await;
            }));
            return;
        }
        let is_mode = lower.starts_with(';') || lower.starts_with(':') || lower.starts_with("screenshot") || lower.starts_with("win ") || lower == "win" || lower.starts_with("clip")
            || lower.starts_with('?') || lower.starts_with("notify ") || lower.starts_with("proj");
        if query.trim().chars().count() < 2 || is_mode || extras::calc(query).is_some() {
            return;
        }
        let query = query.to_string();
        self.search = Some(cx.spawn(async move |this, cx| {
            // Wait for a pause in typing: each Arke query starts a process.
            cx.background_executor().timer(Duration::from_millis(120)).await;
            let q = query.clone();
            let files = cx.background_executor().spawn(async move { arke_search(&q) }).await;
            let _ = this.update(cx, |this, cx| {
                if this.query == query {
                    this.files = files;
                    this.rebuild(cx);
                    cx.notify();
                }
            });
        }));
    }
}

impl Render for Launcher {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, fg) = (cx.theme().muted_foreground, cx.theme().foreground);
        let cache = cx.global::<IconCache>();
        let missing: Vec<String> = self
            .groups
            .iter()
            .flat_map(|(_, g)| g.iter().filter_map(|e| icon_key(&e.target)))
            .filter(|k| !cache.tried.contains(k))
            .collect();
        let icon_of = |e: &Entry| icon_key(&e.target).and_then(|k| cache.loaded.get(&k).cloned());
        let rows: Vec<Vec<(Entry, Option<Arc<RenderImage>>)>> =
            self.groups.iter().map(|(_, g)| g.iter().map(|e| (e.clone(), icon_of(e))).collect()).collect();
        load_icons(missing, cx.weak_entity(), cx);
        let row = move |(e, real): &(Entry, Option<Arc<RenderImage>>)| {
            let real = real.clone();
            let art = match &e.target {
                Target::Game(_, Some(p)) if p.extension().is_some_and(|x| x == "jpg") => Some(p.clone()),
                _ => None,
            };
            let (tag, icon, tint) = kind(e);
            let (label, mut detail) = (e.label.clone(), e.detail.clone());
            if ["Application", "Arke command", "System", "Web", "Window", "Copy", "Arklight"].contains(&detail.as_ref()) {
                detail = SharedString::default();
            }
            let armed = detail.as_ref() == "Press Enter again to confirm";
            CommandItem::new().label(e.label.clone()).child(move |_, _| {
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .w_full()
                    .min_w_0()
                    .py_0p5()
                    .child(match (real.clone(), art.clone()) {
                        (_, Some(path)) => div()
                            .flex_none()
                            .size(px(26.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(img(path).size(px(24.)).rounded(px(5.))),
                        (real, None) => match real {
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
        let (on_query, on_confirm) = (cx.weak_entity(), cx.weak_entity());
        let mut palette = Command::new(&self.state)
            .filterable(false)
            .bordered(false)
            .large()
            .max_h(px(372.))
            .placeholder(if self.chat.is_some() { "Ask a follow-up…" } else { "Search apps, files and commands…" })
            .empty(|_, _, cx| div().p_6().text_sm().text_color(cx.theme().muted_foreground).child("No results"))
            .on_query(move |q, _, cx| {
                let _ = on_query.update(cx, |this, cx| this.set_query(q, cx));
            })
            .on_confirm(move |ix, window, cx| {
                // Launch before closing, so a window switch still comes from the foreground app.
                let close = on_confirm.update(cx, |this, cx| this.confirm(ix, window, cx));
                if matches!(close, Ok(true)) {
                    window.remove_window();
                }
            })
            .on_cancel(|window, _| window.remove_window());
        let chatting = self.chat.is_some();
        let footer = {
                div()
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
                            .child("Arklight"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_4()
                            .children(if chatting {
                                vec![hint("Send", "↵", cx), hint("New chat", "reopen", cx)]
                            } else if self.shots.is_some() {
                                vec![hint("Move", "← → ↑ ↓", cx), hint("Copy", "↵", cx)]
                            } else {
                                vec![hint("Open", "↵", cx), hint("Show in Arke", "Ctrl ↵", cx)]
                            })
                            .child(hint("Close", "Esc", cx)),
                    )
            };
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
                            (None, false, true) => Some("Thinking… (the first answer after a while loads the model, up to a minute)".into()),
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
            let names: Vec<SharedString> =
                shots.iter().map(|p| p.file_stem().unwrap_or_default().to_string_lossy().to_string().into()).collect();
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
                            let view = view.clone();
                            div()
                                .id(("shot", i))
                                .w(px(162.))
                                .flex()
                                .flex_col()
                                .gap_1()
                                .cursor_pointer()
                                .on_click(move |_, window, cx| {
                                    let _ = view.update(cx, |this, cx| this.copy_shot(i, window, cx));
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
                                            gpui::StyledImage::object_fit(img(ImageSource::Render(t)).size_full(), gpui::ObjectFit::Contain)
                                        })),
                                )
                                .child(div().text_xs().truncate().text_color(if i == sel { fg } else { muted }).child(name.clone()))
                        })),
                )
            });
        }
        let groups_to_show = if self.chat.is_some() { 0 } else { self.groups.len() };
        for ((title, _), entries) in self.groups.iter().zip(&rows).take(groups_to_show) {
            palette = palette.group(CommandGroup::new().label(title.clone()).items(entries.iter().map(row)));
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(hsla(235. / 360., 0.12, 0.085, 0.78))
            .overflow_hidden()
            .text_color(fg)
            .child(div().flex_1().min_h_0().child(palette))
            .child(footer)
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
    // Already running: that copy opens the launcher instead.
    let Some(show_signal) = extras::single_instance() else { return };
    // The desktop shortcut passes --show; the logon shortcut starts quietly.
    let show_now = std::env::args().any(|a| a == "--show");
    let mut catalog = arke_commands();
    catalog.extend(system_entries());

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
            cx.set_global(Catalog(catalog));
            cx.set_global(OpenWindow::default());
            cx.set_global(ClipHistory::default());
            cx.set_global(IconCache::default());
            // Clipboard history: check for new text a few times a second.
            cx.spawn(async move |cx| loop {
                cx.background_executor().timer(Duration::from_millis(700)).await;
                let _ = cx.update(|cx| {
                    let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else { return };
                    let history = &mut cx.global_mut::<ClipHistory>().0;
                    if text.trim().is_empty() || history.first() == Some(&text) {
                        return;
                    }
                    history.retain(|t| t != &text);
                    history.insert(0, text);
                    history.truncate(200);
                });
            })
            .detach();
            cx.spawn(async move |cx| {
                let _keep = hotkeys;
                if show_now {
                    let _ = cx.update(toggle);
                }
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
                    while let Ok(event) = GlobalHotKeyEvent::receiver().try_recv() {
                        if event.state == HotKeyState::Pressed {
                            extras::close_stray_window_menu();
                            let _ = cx.update(toggle);
                        }
                    }
                }
            })
            .detach();
            // Games, projects, PhoneBox and LLM switches load in the background too.
            cx.spawn(async move |cx| {
                let extra = cx
                    .background_executor()
                    .spawn(async {
                        let mut v = integrations::steam_games();
                        v.extend(integrations::epic_games());
                        v.extend(integrations::projects());
                        v.extend(integrations::phonebox_entries());
                        v.extend(integrations::llm_entries());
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
            toggle(cx); // show it on first launch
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
        let top = rank("vscode", &apps, 3);
        assert_eq!(top[0].0.label.as_ref(), "Visual Studio Code");
        assert!(rank("zzzz", &apps, 3).is_empty());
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
        let top = rank("ark", &apps, 3);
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

