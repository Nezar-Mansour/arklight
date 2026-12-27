//! The launcher window: what it remembers while it is open. Finding things, reacting to keys and drawing
//! are in the modules below.

mod input;
mod search;
mod view;

use std::{path::PathBuf, sync::Arc};

use gpui::{
    AnyWindowHandle, App, AppContext, Bounds, Context, Entity, Global, SharedString, Task, Window,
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
        // Close when the user clicks away, like Raycast (and stop per-app audio watch if active).
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                // It is on screen, where it belongs. From here on only the user moves it.
                this.suppress_pos_save = false;
            } else {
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
            shots_scroll: gpui::ScrollHandle::new(),
            arke_state: arke::ArkeState::default(),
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
