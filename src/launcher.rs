//! The launcher window: what it remembers while it is open. Finding things, reacting to keys and drawing
//! are in the modules below.

mod input;
mod search;
mod view;

use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{
    AnyWindowHandle, App, AppContext, Bounds, Context, Entity, Global, Point, SharedString, Task, Window,
    WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, px, size,
};
use gpui_component::{
    IndexPath, Root,
    command::CommandState,
    input::{InputEvent, InputState},
};

use crate::{
    Entry, PrefsState, actions, arke, extras, integrations, launcher_prefs, shell_bridge, shell_snapshot,
    theme::apply_theme_from_palette,
};

/// The open launcher window, if any.
#[derive(Default)]
pub(crate) struct OpenWindow(Option<AnyWindowHandle>);
impl Global for OpenWindow {}

/// Remembers the last active browsing/utility mode for 60 seconds so reopening Arklight
/// right after copying or dragging a screenshot, clip, emoji, or snippet returns straight there.
#[derive(Default)]
pub(crate) struct LastLauncherMode(Option<ModeMemory>);
impl Global for LastLauncherMode {}

struct ModeMemory {
    query: String,
    at: Instant,
    /// Asked for by a shortcut (`note ` by `Win+Shift+N`), so what is typed next belongs after it. A mode
    /// that merely comes back from last time is selected instead, and typing replaces it.
    asked_for: bool,
}

const MODE_MEMORY_TTL: Duration = Duration::from_secs(60);

/// Returns true when `query` is a sticky browsing or utility mode worth restoring on reopen.
pub(crate) fn is_sticky_mode(query: &str) -> bool {
    let q = query.trim_start();
    if q.is_empty() {
        return false;
    }
    let lower = q.to_lowercase();
    if lower.starts_with(':') || lower.starts_with(';') {
        return true;
    }
    if is_shots_query(&lower).is_some() {
        return true;
    }
    const PREFIXES: &[&str] = &[
        "clip", "arke", "shell", "bar", "modules", "module", "suite", "bundle", "companions", "rust-suite",
        "note", "notes", "scratch", "scratchpad", "layout", "layouts", "workspace", "workspaces",
        "shelf", "dropshelf", "drop", "ocr", "chat", "aichat",
        "vol", "volume", "audio", "sound", "mixer", "quick",
        "bright", "brightness", "qs", "pick", "color", "colour", "usage", "ai", "muse", "limits", "timer", "focus",
        "pomodoro", "todo", "todos", "agenda", "task", "otp", "2fa", "code", "codes", "media", "now", "music",
        "playing", "glass", "fade", "opacity", "transparent", "ps", "kill", "tor", "torrent", "proj", "win",
    ];
    PREFIXES.iter().any(|p| lower == *p || lower.starts_with(&format!("{p} ")))
}

/// Returns the optional search filter after `screenshot`, `screenshots`, or `ss`.
pub(crate) fn is_shots_query(lower: &str) -> Option<&str> {
    if let Some(rest) = lower.strip_prefix("screenshot") {
        let rest = rest.strip_prefix('s').unwrap_or(rest);
        if rest.is_empty() || rest.starts_with(' ') {
            return Some(rest.trim());
        }
    }
    if let Some(rest) = lower.strip_prefix("ss")
        && (rest.is_empty() || rest.starts_with(' ')) {
            return Some(rest.trim());
        }
    None
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum DragPayload {
    Files(Vec<String>),
    Text(String),
}

#[derive(Clone, Debug)]
pub(super) struct PendingDrag {
    pub origin: Point<gpui::Pixels>,
    pub payload: DragPayload,
    pub count: usize,
}

pub(super) fn entry_key(entry: &Entry) -> String {
    match &entry.target {
        crate::Target::Open(p) => format!("open:{}", p.display()),
        crate::Target::Folder(p) => format!("dir:{}", p.display()),
        crate::Target::Project(p) => format!("proj:{}", p.display()),
        crate::Target::ArkeLocation(loc) => format!("arke:{:?}", loc),
        crate::Target::StashItem(i) => format!("stash:{}", i.id),
        crate::Target::Paste(t) => format!("paste:{t}"),
        crate::Target::Snippet { name, .. } => format!("snip:{name}"),
        crate::Target::Calc { expr, result } => format!("calc:{expr}={result}"),
        crate::Target::OpenUrl(u) | crate::Target::WebSearch { url: u, .. } => format!("url:{u}"),
        _ => format!("lbl:{}:{}", entry.label, entry.detail),
    }
}

pub(super) fn entry_file_paths(entry: &Entry) -> Vec<String> {
    match &entry.target {
        crate::Target::Open(p) | crate::Target::Folder(p) | crate::Target::Project(p) => {
            vec![p.display().to_string()]
        }
        crate::Target::ArkeLocation(arke::ArkeLocation::Folder(p)) => vec![p.display().to_string()],
        crate::Target::ArkeLocation(arke::ArkeLocation::Archive { path, .. }) => vec![path.display().to_string()],
        crate::Target::StashItem(item) => match &item.kind {
            smooth_shell::StashKind::Image(p) => vec![p.clone()],
            smooth_shell::StashKind::Files(v) => v.clone(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

pub(super) fn entry_text_payload(entry: &Entry) -> Option<String> {
    match &entry.target {
        crate::Target::Paste(t) => Some(t.clone()),
        crate::Target::Snippet { text, .. } => Some(text.clone()),
        crate::Target::Calc { result, .. } => Some(result.clone()),
        crate::Target::OpenUrl(u) | crate::Target::WebSearch { url: u, .. } => Some(u.clone()),
        crate::Target::StashItem(item) => match &item.kind {
            smooth_shell::StashKind::Text(t) | smooth_shell::StashKind::Code { code: t, .. } => Some(t.clone()),
            _ => None,
        },
        _ => None,
    }
}

pub(super) fn entry_is_pickable(entry: &Entry) -> bool {
    !entry_file_paths(entry).is_empty() || entry_text_payload(entry).is_some()
}

pub(super) fn entry_drag_payload(entry: &Entry) -> Option<DragPayload> {
    let files = entry_file_paths(entry);
    if !files.is_empty() {
        return Some(DragPayload::Files(files));
    }
    entry_text_payload(entry).map(DragPayload::Text)
}

pub(super) fn batch_payload(entries: &[Entry]) -> Option<DragPayload> {
    if entries.is_empty() {
        return None;
    }
    let all_files = entries.iter().all(|e| !entry_file_paths(e).is_empty());
    if all_files {
        let mut paths = Vec::new();
        for e in entries {
            for p in entry_file_paths(e) {
                if !paths.contains(&p) {
                    paths.push(p);
                }
            }
        }
        return (!paths.is_empty()).then_some(DragPayload::Files(paths));
    }
    let all_emoji = entries.iter().all(|e| matches!(e.target, crate::Target::Paste(_)));
    let texts: Vec<String> = entries
        .iter()
        .filter_map(|e| {
            entry_text_payload(e).or_else(|| {
                let f = entry_file_paths(e);
                (!f.is_empty()).then(|| f.join("\n"))
            })
        })
        .collect();
    if texts.is_empty() {
        return None;
    }
    let sep = if all_emoji && texts.iter().all(|t| t.chars().count() <= 4) { "" } else { "\n" };
    Some(DragPayload::Text(texts.join(sep)))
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

pub(crate) struct Launcher {
    input: Entity<InputState>,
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
    /// The screenshots grid, while the query starts with "screenshot" or "ss".
    shots: Option<Vec<PathBuf>>,
    shot_sel: usize,
    /// Multi-selected screenshots (in pick order) for batch copy (`CF_HDROP`) or multi-file drag-out.
    shot_picked: Vec<PathBuf>,
    /// Anchor index for `Shift+Click` range selection in Screenshots.
    shot_anchor: Option<usize>,
    shots_scroll: gpui::ScrollHandle,
    /// Multi-selected pickable rows (Files, Arke, Clipboard/Stash, Emoji, Snippets, Calc).
    picked_entries: Vec<Entry>,
    /// Keep the launcher floating open across focus changes and copy actions (`Ctrl+P`).
    pinned_open: bool,
    /// Pending mouse drag waiting for > 6 px pointer travel before starting OLE `DoDragDrop`.
    pending_drag: Option<PendingDrag>,
    /// Suppresses the trailing `on_click` when a pointer press turned into an OLE drag-out.
    just_dragged: bool,
    /// Live drag count shown while an OLE drag-out is currently in flight.
    dragging_count: Option<usize>,
    /// Arke v0.14.0 active selection and open tabs snapshot.
    arke_state: arke::ArkeState,
    /// Core Trio Rust companions not yet detected on this PC (checked once when opening).
    suite_missing: Vec<&'static str>,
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
    /// Last recorded window origin to distinguish real user drags from initial placement.
    last_origin: (f32, f32),
    /// Do not save the position while the window is being placed by us: when it opens and when it is recentred.
    suppress_pos_save: bool,
    /// Our keys run before the search box's own bindings (Enter, arrows), which would eat them.
    _keys: gpui::Subscription,
    _input_sub: gpui::Subscription,
    _bounds_sub: gpui::Subscription,
}

impl Launcher {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search apps, files, shell controls and commands…"));
        input.update(cx, |s, cx| s.focus(window, cx));
        let state = cx.new(|cx| CommandState::new(window, cx));
        let _input_sub = cx.subscribe_in(&input, window, |this, input, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                let q = input.read(cx).value().to_string();
                if q != this.query {
                    this.set_query(&q, cx);
                }
            }
        });
        let init_origin = window.bounds().origin;
        let last_origin = (f32::from(init_origin.x), f32::from(init_origin.y));
        let _bounds_sub = cx.observe_window_bounds(window, |this, window, cx| {
            let o = window.bounds().origin;
            let (ox, oy) = (f32::from(o.x), f32::from(o.y));
            if this.suppress_pos_save {
                this.last_origin = (ox, oy);
                return;
            }
            if (ox - this.last_origin.0).abs() > 2.0 || (oy - this.last_origin.1).abs() > 2.0 {
                this.last_origin = (ox, oy);
                let prefs = &mut cx.global_mut::<PrefsState>().0;
                prefs.pos = Some((ox, oy));
                prefs.save_async();
                cx.notify();
            }
        });
        // Close when the user clicks away, unless pinned open (`Ctrl+P`) or mid OLE drag-out!
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                // It is on screen, where it belongs. From here on only the user moves it.
                this.suppress_pos_save = false;
            } else {
                if this.pinned_open || smooth_shell::drag_active() {
                    return;
                }
                this.remember_mode(cx);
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
            input,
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
            shot_picked: Vec::new(),
            shot_anchor: None,
            shots_scroll: gpui::ScrollHandle::new(),
            picked_entries: Vec::new(),
            pinned_open: false,
            pending_drag: None,
            just_dragged: false,
            dragging_count: None,
            arke_state: arke::ArkeState::default(),
            suite_missing: smooth_shell::suite_status_all()
                .into_iter()
                .filter(|s| !s.installed)
                .map(|s| s.id)
                .collect(),
            action_panel: None,
            inspector: None,
            rename_prompt: None,
            pending_select: None,
            ps_loading: false,
            tor_loading: false,
            watching_audio: false,
            last_origin,
            suppress_pos_save: true,
            _keys: keys,
            _input_sub,
            _bounds_sub,
        };
        let restored = cx
            .try_global::<LastLauncherMode>()
            .and_then(|m| m.0.as_ref())
            .filter(|m| m.at.elapsed() < MODE_MEMORY_TTL && is_sticky_mode(&m.query))
            .map(|m| (m.query.clone(), m.asked_for));
        if let Some((query, asked_for)) = restored {
            this.set_query_text(&query, window, cx);
            if !asked_for {
                this.input.update(cx, |s, cx| s.select_all(window, cx));
            }
        } else {
            this.rebuild(cx);
        }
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

    pub(super) fn remember_mode(&self, cx: &mut App) {
        if cx.has_global::<LastLauncherMode>() {
            let slot = cx.global_mut::<LastLauncherMode>();
            if is_sticky_mode(&self.query) {
                slot.0 = Some(ModeMemory { query: self.query.clone(), at: Instant::now(), asked_for: false });
            } else {
                slot.0 = None;
            }
        }
    }

    fn set_query_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = if self.chat.is_some() {
            "Ask a follow-up…"
        } else {
            "Search apps, files, shell controls and commands…"
        };
        self.input.update(cx, |s, cx| {
            s.set_placeholder(placeholder, window, cx);
            s.set_value(text.to_string(), window, cx);
            s.focus(window, cx);
        });
        self.set_query(text, cx);
    }

    fn move_selection(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let flat: Vec<IndexPath> = self
            .groups
            .iter()
            .enumerate()
            .flat_map(|(si, (_, rows))| (0..rows.len()).map(move |ri| IndexPath::default().section(si).row(ri)))
            .collect();
        if flat.is_empty() {
            return;
        }
        let cur = self.state.read(cx).selected_index().and_then(|ix| flat.iter().position(|p| *p == ix));
        let next = match cur {
            Some(i) => (i as isize + delta).rem_euclid(flat.len() as isize) as usize,
            None => if delta >= 0 { 0 } else { flat.len() - 1 },
        };
        let target = flat[next];
        self.state.update(cx, |s, cx| s.set_selected_index(Some(target), window, cx));
        cx.notify();
    }
}

fn clamp_saved_bounds(pos: (f32, f32), win_size: gpui::Size<gpui::Pixels>, cx: &App) -> Option<Bounds<gpui::Pixels>> {
    let w = f32::from(win_size.width);
    let h = f32::from(win_size.height);
    let (x, y) = pos;
    let visible = cx.displays().into_iter().any(|d| {
        let b = d.bounds();
        let (left, top) = (f32::from(b.origin.x), f32::from(b.origin.y));
        let (right, bottom) = (left + f32::from(b.size.width), top + f32::from(b.size.height));
        let overlap_x = (x + w).min(right) - x.max(left);
        let overlap_y = (y + h).min(bottom) - y.max(top);
        overlap_x >= 160.0 && overlap_y >= 80.0
    });
    visible.then(|| Bounds { origin: gpui::point(px(x), px(y)), size: win_size })
}

/// Opens the launcher, or leaves it open.
pub(crate) fn show(cx: &mut App) {
    let open = cx.global::<OpenWindow>().0.is_some_and(|h| h.update(cx, |_, _, _| ()).is_ok());
    if !open {
        toggle(cx);
    }
}

/// Opens (or focuses) the launcher directly into a specific mode query (e.g. `"note "` from `Win+Shift+N`).
pub(crate) fn open_with_query(cx: &mut App, query: &str) {
    if cx.has_global::<LastLauncherMode>() {
        cx.global_mut::<LastLauncherMode>().0 =
            Some(ModeMemory { query: query.to_string(), at: Instant::now(), asked_for: true });
    }
    if let Some(handle) = cx.global::<OpenWindow>().0
        && handle.update(cx, |_, window, _| window.remove_window()).is_ok()
    {
        cx.global_mut::<OpenWindow>().0 = None;
    }
    toggle(cx);
}

pub(crate) fn toggle(cx: &mut App) {
    if let Some(handle) = cx.global::<OpenWindow>().0
        && handle.update(cx, |_, window, _| window.remove_window()).is_ok() {
            cx.global_mut::<OpenWindow>().0 = None;
            return;
        }
    if let Some(b) = shell_bridge(cx) {
        b.close_panels();
    }
    // Sync GPUI theme with Smooth's live wallpaper-derived palette & dark/light glass before opening.
    let pal = shell_snapshot(cx).palette;
    apply_theme_from_palette(&pal, cx);
    let win_size = size(px(820.), px(528.));
    let bounds = launcher_prefs(cx)
        .pos
        .and_then(|p| clamp_saved_bounds(p, win_size, cx))
        .unwrap_or_else(|| Bounds::centered(None, win_size, cx));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        kind: WindowKind::PopUp,
        focus: true,
        // Hidden until it is drawn: `activate_window` below shows it, and drawing comes first then.
        show: false,
        is_movable: true,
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
            cx.update(|cx| {
                extras::round_corners();
                let _ = handle.update(cx, |_, window, _| window.activate_window());
                cx.global_mut::<OpenWindow>().0 = Some(handle.into());
            });
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Target;

    #[test]
    fn sticky_mode_matches_browsing_modes_only() {
        assert!(is_sticky_mode("screenshots "));
        assert!(is_sticky_mode("ss"));
        assert!(is_sticky_mode("ss 2026"));
        assert!(is_sticky_mode("clip "));
        assert!(is_sticky_mode(":fire"));
        assert!(is_sticky_mode(";sig"));
        assert!(is_sticky_mode("arke "));
        assert!(is_sticky_mode("vol 50"));
        assert!(is_sticky_mode("ps chrome"));
        assert!(!is_sticky_mode(""));
        assert!(!is_sticky_mode("spotify"));
        assert!(!is_sticky_mode("2+2"));
        assert!(!is_sticky_mode("?what is rust"));
    }

    #[test]
    fn shots_query_handles_ss_and_screenshots() {
        assert_eq!(is_shots_query("ss"), Some(""));
        assert_eq!(is_shots_query("ss discord"), Some("discord"));
        assert_eq!(is_shots_query("screenshot"), Some(""));
        assert_eq!(is_shots_query("screenshots 2026"), Some("2026"));
        assert_eq!(is_shots_query("ssh"), None);
    }

    #[test]
    fn batch_payload_groups_files_and_joins_emojis() {
        let files = vec![
            Entry { label: "a.png".into(), detail: "".into(), target: Target::Open(PathBuf::from(r"C:\a.png")) },
            Entry { label: "b.png".into(), detail: "".into(), target: Target::Open(PathBuf::from(r"C:\b.png")) },
        ];
        assert_eq!(
            batch_payload(&files),
            Some(DragPayload::Files(vec![r"C:\a.png".into(), r"C:\b.png".into()]))
        );

        let emojis = vec![
            Entry { label: "🔥".into(), detail: "".into(), target: Target::Paste("🔥".into()) },
            Entry { label: "🚀".into(), detail: "".into(), target: Target::Paste("🚀".into()) },
        ];
        assert_eq!(batch_payload(&emojis), Some(DragPayload::Text("🔥🚀".into())));
    }
}
