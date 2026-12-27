//! Keys, clicks, and what they do.

use std::time::Duration;

use gpui::{App, ClipboardItem, Context, Window};
use gpui_component::IndexPath;

use super::{
    ActionPanelState, DragPayload, InspectorState, Launcher, PendingDrag, RenameState, batch_payload,
    entry_drag_payload, entry_file_paths, entry_is_pickable, entry_key, entry_text_payload, is_shots_query,
};
use crate::{
    Catalog, Entry, FrecencyState, PrefsState, Target, UpdateState, actions, extensions, extras, integrations, shell_bridge,
    toast::{toast, warn},
    updater,
};

impl Launcher {
    pub(super) fn selected_entry(&self, cx: &App) -> Option<Entry> {
        self.state.read(cx).selected_index().and_then(|ix| self.entry_at(ix))
    }

    pub(super) fn record_frecency(label: &str, cx: &mut App) {
        let f = &mut cx.global_mut::<FrecencyState>().0;
        f.record(label);
        f.save_async();
    }

    pub(super) fn open_action_panel_for_current(&mut self, cx: &mut Context<Self>) {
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

    pub(super) fn open_action_panel_for_entry(&mut self, entry: Entry, cx: &mut Context<Self>) {
        let acts = actions::actions_for(&entry);
        self.action_panel = Some(ActionPanelState::new(entry.label, acts));
        cx.notify();
    }

    pub(super) fn open_action_panel_for_shot(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(path) = self.shots.as_ref().and_then(|s| s.get(ix)).cloned() {
            self.shot_sel = ix;
            let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "Screenshot".into());
            self.action_panel = Some(ActionPanelState::new(name, actions::actions_for_screenshot(&path)));
            cx.notify();
        }
    }

    pub(super) fn run_action(&mut self, kind: &actions::ActionKind, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.remember_mode(cx);
        // When pinned open (`Ctrl+P`), copy/paste actions copy to clipboard and stay open
        // instead of closing Arklight or pasting Ctrl+V into our own search box.
        if self.pinned_open {
            match kind {
                actions::ActionKind::PasteText(t) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(t.clone()));
                    toast("Copied (pinned)", cx);
                    self.action_panel = None;
                    cx.notify();
                    return false;
                }
                actions::ActionKind::StashPaste(id) => {
                    if let Some(b) = shell_bridge(cx) {
                        b.send(smooth_shell::ShellCmd::StashCopy(*id));
                    }
                    toast("Copied (pinned)", cx);
                    self.action_panel = None;
                    cx.notify();
                    return false;
                }
                actions::ActionKind::CopyAndPasteImage(path) => {
                    let path = path.clone();
                    std::thread::spawn(move || extras::copy_image(&path));
                    toast("Image copied (pinned)", cx);
                    self.action_panel = None;
                    cx.notify();
                    return false;
                }
                actions::ActionKind::CopyImageToClipboard(_)
                | actions::ActionKind::CopyFileToClipboard(_)
                | actions::ActionKind::CopyText(_)
                | actions::ActionKind::CopyFileContents(_)
                | actions::ActionKind::StashCopy(_) => {
                    let _ = actions::execute(kind, cx);
                    self.action_panel = None;
                    cx.notify();
                    return false;
                }
                _ => {}
            }
        }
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
            actions::ActionOutcome::RefreshList => {
                self.action_panel = None;
                let selected_ix = self.state.read(cx).selected_index();
                self.rebuild(cx);
                self.pending_select = selected_ix;
                cx.notify();
                false
            }
            actions::ActionOutcome::ResetQueryTo(prefix) => {
                self.action_panel = None;
                self.set_query_text(prefix, window, cx);
                cx.notify();
                false
            }
            actions::ActionOutcome::DismissSuiteTip => {
                self.action_panel = None;
                let prefs = &mut cx.global_mut::<PrefsState>().0;
                prefs.dismissed_suite_tip = true;
                prefs.save_async();
                self.rebuild(cx);
                cx.notify();
                toast("Hidden Rust Suite tip (type 'suite' anytime)", cx);
                false
            }
            actions::ActionOutcome::SetLauncherOpacity(op) => {
                self.action_panel = None;
                let selected_ix = self.state.read(cx).selected_index();
                let prefs = &mut cx.global_mut::<PrefsState>().0;
                prefs.opacity = op;
                prefs.save_async();
                self.rebuild(cx);
                self.pending_select = selected_ix;
                cx.notify();
                false
            }
            actions::ActionOutcome::ResetLauncherPosition => {
                self.action_panel = None;
                self.recenter(cx);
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
                self.set_query_text(prefix, window, cx);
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
                    cx.update(|cx| match res {
                        Ok(()) => {
                            if let Some(b) = shell_bridge(cx) {
                                b.shutdown();
                                std::thread::sleep(Duration::from_millis(120));
                            }
                            cx.quit();
                        }
                        Err(e) => {
                            cx.global_mut::<UpdateState>().installing = false;
                            warn(format!("Update failed: {e}"), cx);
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
                    cx.update(|cx| match res {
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
                        Err(e) => warn(format!("Update check failed: {e}"), cx),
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
                    cx.update(|cx| {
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
    pub(super) fn send(&mut self, question: String, window: &mut Window, cx: &mut Context<Self>) {
        let chat = self.chat.get_or_insert_with(Default::default).clone();
        if chat.lock().unwrap().busy() {
            return;
        }
        let worker = chat.clone();
        std::thread::spawn(move || integrations::ask(question, worker));
        self.set_query_text("", window, cx);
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

    pub(super) fn toggle_pin_open(&mut self, cx: &mut Context<Self>) {
        self.pinned_open = !self.pinned_open;
        toast(
            if self.pinned_open {
                "Pinned open — click away won't close"
            } else {
                "Unpinned"
            },
            cx,
        );
        cx.notify();
    }

    pub(super) fn trigger_snip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.remember_mode(cx);
        window.remove_window();
        if let Some(b) = shell_bridge(cx) {
            b.send(smooth_shell::ShellCmd::StartSnip);
        }
    }

    pub(super) fn shot_pick_order(&self, path: &std::path::Path) -> Option<usize> {
        self.shot_picked.iter().position(|p| p == path).map(|i| i + 1)
    }

    pub(super) fn toggle_shot_pick(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(path) = self.shots.as_ref().and_then(|s| s.get(ix)).cloned() else { return };
        if let Some(pos) = self.shot_picked.iter().position(|p| p == &path) {
            self.shot_picked.remove(pos);
        } else {
            self.shot_picked.push(path);
        }
        self.shot_sel = ix;
        self.shot_anchor = Some(ix);
        self.remember_mode(cx);
        cx.notify();
    }

    pub(super) fn range_pick_shot(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(shots) = self.shots.as_ref() else { return };
        if ix >= shots.len() {
            return;
        }
        let anchor = self.shot_anchor.unwrap_or(self.shot_sel).min(shots.len() - 1);
        let (lo, hi) = (anchor.min(ix), anchor.max(ix));
        for p in &shots[lo..=hi] {
            if !self.shot_picked.contains(p) {
                self.shot_picked.push(p.clone());
            }
        }
        self.shot_sel = ix;
        self.remember_mode(cx);
        cx.notify();
    }

    pub(super) fn select_all_shots(&mut self, cx: &mut Context<Self>) {
        let Some(shots) = self.shots.as_ref() else { return };
        let all_picked = !shots.is_empty() && shots.iter().all(|p| self.shot_picked.contains(p));
        if all_picked {
            self.shot_picked.clear();
            self.shot_anchor = None;
        } else {
            for p in shots {
                if !self.shot_picked.contains(p) {
                    self.shot_picked.push(p.clone());
                }
            }
        }
        self.remember_mode(cx);
        cx.notify();
    }

    pub(super) fn clear_shot_picks(&mut self, cx: &mut Context<Self>) {
        self.shot_picked.clear();
        self.shot_anchor = None;
        cx.notify();
    }

    pub(super) fn shot_click(
        &mut self,
        ix: usize,
        mods: gpui::Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if std::mem::take(&mut self.just_dragged) {
            return;
        }
        if mods.shift {
            self.range_pick_shot(ix, cx);
        } else if mods.control || !self.shot_picked.is_empty() {
            self.toggle_shot_pick(ix, cx);
        } else {
            self.copy_shot(ix, false, window, cx);
        }
    }

    /// Copy one screenshot; keeps Arklight open when pinned or `keep_open` is set.
    pub(super) fn copy_shot(&mut self, ix: usize, keep_open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.shots.as_ref().and_then(|s| s.get(ix)).cloned() {
            self.remember_mode(cx);
            std::thread::spawn(move || extras::copy_image(&path));
            if self.pinned_open || keep_open {
                toast("Screenshot copied", cx);
                cx.notify();
            } else {
                window.remove_window();
                toast("Screenshot copied", cx);
            }
        }
    }

    /// Copy all multi-selected screenshots (PNG+DIB for 1, Explorer `CF_HDROP` batch for 2+).
    pub(super) fn copy_picked_shots(&mut self, keep_open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.shot_picked.is_empty() {
            return;
        }
        self.remember_mode(cx);
        let paths = self.shot_picked.clone();
        let count = paths.len();
        if count == 1 {
            let p = paths[0].clone();
            std::thread::spawn(move || extras::copy_image(&p));
        } else {
            std::thread::spawn(move || {
                extras::copy_files_to_clipboard(&paths);
            });
        }
        let msg = if count == 1 {
            "Screenshot copied".to_string()
        } else {
            format!("Copied {count} screenshot files")
        };
        if self.pinned_open || keep_open {
            toast(msg, cx);
            cx.notify();
        } else {
            window.remove_window();
            toast(msg, cx);
        }
    }

    pub(super) fn shot_drag_for_tile(&self, ix: usize) -> Option<(DragPayload, usize)> {
        let path = self.shots.as_ref()?.get(ix)?;
        if self.shot_picked.contains(path) && self.shot_picked.len() > 1 {
            let files = self.shot_picked.iter().map(|p| p.display().to_string()).collect();
            Some((DragPayload::Files(files), self.shot_picked.len()))
        } else {
            Some((DragPayload::Files(vec![path.display().to_string()]), 1))
        }
    }

    pub(super) fn shot_batch_drag(&self) -> Option<(DragPayload, usize)> {
        if self.shot_picked.is_empty() {
            return None;
        }
        let files = self.shot_picked.iter().map(|p| p.display().to_string()).collect();
        Some((DragPayload::Files(files), self.shot_picked.len()))
    }

    pub(super) fn entry_pick_order(&self, entry: &Entry) -> Option<usize> {
        let k = entry_key(entry);
        self.picked_entries.iter().position(|e| entry_key(e) == k).map(|i| i + 1)
    }

    pub(super) fn toggle_entry_pick(&mut self, entry: Entry, cx: &mut Context<Self>) {
        if !entry_is_pickable(&entry) {
            return;
        }
        let k = entry_key(&entry);
        if let Some(pos) = self.picked_entries.iter().position(|e| entry_key(e) == k) {
            self.picked_entries.remove(pos);
        } else {
            self.picked_entries.push(entry);
        }
        self.remember_mode(cx);
        cx.notify();
    }

    pub(super) fn clear_picked_entries(&mut self, cx: &mut Context<Self>) {
        self.picked_entries.clear();
        cx.notify();
    }

    pub(super) fn entry_drag_for_row(&self, entry: &Entry) -> Option<(DragPayload, usize)> {
        if self.entry_pick_order(entry).is_some() && self.picked_entries.len() > 1 {
            batch_payload(&self.picked_entries).map(|p| (p, self.picked_entries.len()))
        } else {
            entry_drag_payload(entry).map(|p| (p, 1))
        }
    }

    pub(super) fn copy_picked_entries(&mut self, keep_open: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(payload) = batch_payload(&self.picked_entries) else { return };
        self.remember_mode(cx);
        let n = self.picked_entries.len();
        let msg = match payload {
            DragPayload::Files(paths) => {
                let bufs: Vec<std::path::PathBuf> = paths.into_iter().map(std::path::PathBuf::from).collect();
                let c = bufs.len();
                std::thread::spawn(move || {
                    extras::copy_files_to_clipboard(&bufs);
                });
                if c == 1 { "Copied 1 file".to_string() } else { format!("Copied {c} files") }
            }
            DragPayload::Text(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                if n == 1 { "Copied 1 item".to_string() } else { format!("Copied {n} items") }
            }
        };
        if self.pinned_open || keep_open {
            toast(msg, cx);
            cx.notify();
        } else {
            window.remove_window();
            toast(msg, cx);
        }
    }

    pub(super) fn copy_entry_stay_open(&mut self, entry: &Entry, cx: &mut Context<Self>) -> bool {
        let files = entry_file_paths(entry);
        if !files.is_empty() {
            self.remember_mode(cx);
            if files.len() == 1 && extras::is_image(std::path::Path::new(&files[0])) {
                let p = std::path::PathBuf::from(&files[0]);
                std::thread::spawn(move || extras::copy_image(&p));
                toast("Image copied — staying open", cx);
            } else {
                let bufs: Vec<std::path::PathBuf> = files.into_iter().map(std::path::PathBuf::from).collect();
                let c = bufs.len();
                std::thread::spawn(move || {
                    extras::copy_files_to_clipboard(&bufs);
                });
                toast(
                    if c == 1 {
                        "File copied — staying open".into()
                    } else {
                        format!("Copied {c} files — staying open")
                    },
                    cx,
                );
            }
            return true;
        }
        if let Some(text) = entry_text_payload(entry) {
            self.remember_mode(cx);
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            toast("Copied — staying open", cx);
            return true;
        }
        false
    }

    pub(super) fn arm_drag(&mut self, origin: gpui::Point<gpui::Pixels>, payload: DragPayload, count: usize) {
        self.pending_drag = Some(PendingDrag { origin, payload, count });
    }

    pub(super) fn cancel_pending_drag(&mut self) {
        self.pending_drag = None;
    }

    pub(super) fn maybe_start_drag(
        &mut self,
        pos: gpui::Point<gpui::Pixels>,
        pressed_left: bool,
        cx: &mut Context<Self>,
    ) {
        if !pressed_left {
            self.pending_drag = None;
            return;
        }
        let Some(p) = &self.pending_drag else { return };
        let dx = f32::from(pos.x) - f32::from(p.origin.x);
        let dy = f32::from(pos.y) - f32::from(p.origin.y);
        if dx.hypot(dy) < 6.0 {
            return;
        }
        let pending = self.pending_drag.take().unwrap();
        self.just_dragged = true;
        self.remember_mode(cx);

        // Release GPUI mouse capture before launching Windows OLE DoDragDrop so the system
        // drag loop tracks cleanly across every external browser tab / app window.
        unsafe {
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
        }
        let ui_thread = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
        let (done_tx, done_rx) = async_channel::bounded::<bool>(1);
        let count = pending.count;
        let started = match pending.payload {
            DragPayload::Files(paths) => smooth_shell::start_file_drag(paths, ui_thread, move |ok| {
                let _ = done_tx.try_send(ok);
            }),
            DragPayload::Text(text) => smooth_shell::start_text_drag(text, ui_thread, move |ok| {
                let _ = done_tx.try_send(ok);
            }),
        };
        if started {
            self.dragging_count = Some(count);
            cx.notify();
            cx.spawn(async move |this, cx| {
                let dropped = done_rx.recv().await.unwrap_or(false);
                let _ = this.update(cx, |this, cx| {
                    this.dragging_count = None;
                    this.just_dragged = false;
                    this.remember_mode(cx);
                    if dropped {
                        toast(
                            if count == 1 {
                                "Dropped 1 item".into()
                            } else {
                                format!("Dropped {count} items")
                            },
                            cx,
                        );
                    }
                    cx.notify();
                });
            })
            .detach();
        } else {
            self.just_dragged = false;
        }
    }

    /// All keyboard shortcuts handled before `CommandState` consumes keys.
    pub(super) fn on_key(&mut self, k: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) {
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
                    if let Some(ch) = k.key_char.as_deref().filter(|s| !s.is_empty())
                        && let Some(r) = &mut self.rename_prompt {
                            r.input.push_str(ch);
                            r.error = None;
                            cx.notify();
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
            } else if k.key == "c" && k.modifiers.control
                && let Some(insp) = &self.inspector {
                    cx.write_to_clipboard(ClipboardItem::new_string(insp.body.clone()));
                    toast("Copied details", cx);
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

        // 4. Open Action Panel (`Ctrl+K` or `Alt+Enter`) & Pin Open (`Ctrl+P`)
        if (k.key == "k" && k.modifiers.control) || (k.key == "enter" && k.modifiers.alt) {
            cx.stop_propagation();
            self.open_action_panel_for_current(cx);
            return;
        }
        if k.key == "p" && k.modifiers.control && !k.modifiers.alt {
            cx.stop_propagation();
            self.toggle_pin_open(cx);
            return;
        }

        // 5. Layered `Esc` dismissal
        if k.key == "escape" {
            cx.stop_propagation();
            if self.armed.is_some() {
                self.armed = None;
                self.rebuild(cx);
                cx.notify();
                return;
            }
            if !self.shot_picked.is_empty() {
                self.clear_shot_picks(cx);
                return;
            }
            if !self.picked_entries.is_empty() {
                self.clear_picked_entries(cx);
                return;
            }
            if self.chat.is_some() {
                self.chat = None;
                self.chat_task = None;
                self.set_query_text("", window, cx);
                cx.notify();
                return;
            }
            if !self.query.is_empty() {
                self.set_query_text("", window, cx);
                cx.notify();
                return;
            }
            window.remove_window();
            return;
        }

        // 6. Screenshots grid
        if let Some(count) = self.shots.as_ref().map(|s| s.len()).filter(|n| *n > 0) {
            const COLS: usize = 4;
            let sel = self.shot_sel;
            if k.key == "space" && k.modifiers.control {
                cx.stop_propagation();
                self.toggle_shot_pick(sel, cx);
                return;
            }
            if k.key == "a" && k.modifiers.control {
                let lower = self.query.trim_start().to_lowercase();
                if is_shots_query(&lower).is_some_and(str::is_empty) {
                    cx.stop_propagation();
                    self.select_all_shots(cx);
                    return;
                }
            }
            if k.key == "c" && k.modifiers.control && !k.modifiers.alt {
                cx.stop_propagation();
                if !self.shot_picked.is_empty() {
                    self.copy_picked_shots(true, window, cx);
                } else {
                    self.copy_shot(sel, true, window, cx);
                }
                return;
            }
            if k.key == "enter" && k.modifiers.control {
                cx.stop_propagation();
                if let Some(path) = self.shots.as_ref().and_then(|s| s.get(sel)).cloned() {
                    let acts = actions::actions_for_screenshot(&path);
                    if let Some(second) = acts.get(1)
                        && self.run_action(&second.kind, window, cx) {
                            window.remove_window();
                        }
                }
                return;
            }
            if k.key == "enter" && k.modifiers.shift {
                cx.stop_propagation();
                if !self.shot_picked.is_empty() {
                    self.copy_picked_shots(true, window, cx);
                } else {
                    self.copy_shot(sel, true, window, cx);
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
                    if !self.shot_picked.is_empty() {
                        self.copy_picked_shots(false, window, cx);
                    } else {
                        self.copy_shot(sel, false, window, cx);
                    }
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
        } else if k.key == "space" && k.modifiers.control {
            if let Some(entry) = self.selected_entry(cx)
                && entry_is_pickable(&entry) {
                    cx.stop_propagation();
                    self.toggle_entry_pick(entry, cx);
                }
        } else if k.key == "enter" && k.modifiers.shift && !k.modifiers.control && !k.modifiers.alt {
            cx.stop_propagation();
            if !self.picked_entries.is_empty() {
                self.copy_picked_entries(true, window, cx);
            } else if let Some(entry) = self.selected_entry(cx)
                && !self.copy_entry_stay_open(&entry, cx)
                && let Some(ix) = self.state.read(cx).selected_index()
                && self.confirm(ix, window, cx)
            {
                window.remove_window();
            }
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
        } else if k.key == "up" && !k.modifiers.control && !k.modifiers.alt {
            self.move_selection(-1, window, cx);
            cx.stop_propagation();
        } else if k.key == "down" && !k.modifiers.control && !k.modifiers.alt {
            self.move_selection(1, window, cx);
            cx.stop_propagation();
        } else if k.key == "enter" && !k.modifiers.control && !k.modifiers.alt {
            if !self.picked_entries.is_empty() {
                self.copy_picked_entries(false, window, cx);
            } else if let Some(ix) = self.state.read(cx).selected_index()
                && self.confirm(ix, window, cx) {
                    window.remove_window();
                }
            cx.stop_propagation();
        }
    }

    pub(super) fn recenter(&mut self, cx: &mut Context<Self>) {
        self.suppress_pos_save = true;
        let prefs = &mut cx.global_mut::<PrefsState>().0;
        prefs.pos = None;
        prefs.save_async();
        extras::center_active_launcher_window();
        self.rebuild(cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(160)).await;
            let _ = this.update(cx, |this, _| this.suppress_pos_save = false);
        })
        .detach();
    }

    pub(super) fn entry_at(&self, ix: IndexPath) -> Option<Entry> {
        self.groups.get(ix.section)?.1.get(ix.row).cloned()
    }

    pub(super) fn find_process_index(&self, pid: u32) -> Option<IndexPath> {
        for (si, (_, rows)) in self.groups.iter().enumerate() {
            for (ri, e) in rows.iter().enumerate() {
                if let Target::Process(p) = &e.target
                    && p.pid == pid {
                        return Some(IndexPath::default().section(si).row(ri));
                    }
            }
        }
        None
    }

    pub(super) fn find_torrent_index(&self, id: &str) -> Option<IndexPath> {
        for (si, (_, rows)) in self.groups.iter().enumerate() {
            for (ri, e) in rows.iter().enumerate() {
                if let Target::Torrent(t) = &e.target
                    && t.id == id {
                        return Some(IndexPath::default().section(si).row(ri));
                    }
            }
        }
        None
    }

    /// Enter on a row. Returns whether the window should close.
    pub(super) fn confirm(&mut self, ix: IndexPath, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if std::mem::take(&mut self.just_dragged) {
            return false;
        }
        if self.action_panel.is_some() || self.inspector.is_some() || self.rename_prompt.is_some() {
            return false;
        }
        let Some(entry) = self.entry_at(ix) else { return false };
        if !self.picked_entries.is_empty() && entry_is_pickable(&entry) {
            self.toggle_entry_pick(entry, cx);
            return false;
        }
        match &entry.target {
            Target::Ask(question) if !question.is_empty() => {
                self.send(question.clone(), window, cx);
                return false;
            }
            Target::Ask(_) => return false,
            Target::Mode(prefix) => {
                self.set_query_text(prefix, window, cx);
                return false;
            }
            Target::System(c) if c.needs_confirm() && self.armed.as_ref() != Some(&entry.label) => {
                self.armed = Some(entry.label.clone());
                self.rebuild(cx);
                cx.notify();
                return false;
            }
            // Installers of other projects only start when asked twice, like everything else that can't be undone here.
            Target::Process(_) | Target::SuiteInstallAll | Target::SuiteApp { installed: false, .. }
                if self.armed.as_ref() != Some(&entry.label) =>
            {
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
}
