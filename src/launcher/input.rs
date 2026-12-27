//! Keys, clicks, and what they do.

use std::time::Duration;

use gpui::{App, ClipboardItem, Context, Window};
use gpui_component::IndexPath;

use super::{ActionPanelState, InspectorState, Launcher, RenameState};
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

    /// Copy the picked screenshot and close; the copy finishes in the background.
    pub(super) fn copy_shot(&self, ix: usize, window: &mut Window, cx: &mut App) {
        if let Some(path) = self.shots.as_ref().and_then(|s| s.get(ix)).cloned() {
            std::thread::spawn(move || extras::copy_image(&path));
            window.remove_window();
            toast("Screenshot copied", cx);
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

        // 4. Open Action Panel (`Ctrl+K` or `Alt+Enter`)
        if (k.key == "k" && k.modifiers.control) || (k.key == "enter" && k.modifiers.alt) {
            cx.stop_propagation();
            self.open_action_panel_for_current(cx);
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
        } else if k.key == "up" && !k.modifiers.control && !k.modifiers.alt {
            self.move_selection(-1, window, cx);
            cx.stop_propagation();
        } else if k.key == "down" && !k.modifiers.control && !k.modifiers.alt {
            self.move_selection(1, window, cx);
            cx.stop_propagation();
        } else if k.key == "enter" && !k.modifiers.control && !k.modifiers.alt {
            if let Some(ix) = self.state.read(cx).selected_index()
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
                self.set_query_text(prefix, window, cx);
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
}
