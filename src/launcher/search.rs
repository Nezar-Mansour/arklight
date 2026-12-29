//! From what was typed to the rows on show.

use std::time::Duration;

use gpui::{App, Context};
use gpui_component::IndexPath;

use super::{Launcher, is_shots_query};
use crate::{
    Catalog, Entry, FrecencyState, Target, UpdateState, arke,
    catalog::{emoji_rows, one_line, ps_query, rank, sections, tier, tor_query},
    extras, icons, integrations, launcher_prefs, layouts, scratchpad, shell_bridge, shell_modes, shell_snapshot,
    theme::{glass_entries, glass_query},
};

impl Launcher {
    pub(super) fn arke_selection_entries(&self) -> Vec<Entry> {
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

    pub(super) fn arke_tab_entries(&self) -> Vec<Entry> {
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

    pub(super) fn rebuild(&mut self, cx: &App) {
        let query = self.query.trim_start();
        let lower = query.to_lowercase();
        let frecency = cx.try_global::<FrecencyState>().map(|f| &f.0);
        let was_shots = self.shots.is_some();
        self.shots = None;
        if let Some(rest) = is_shots_query(&lower) {
            self.shots = Some(
                extras::screenshots()
                    .into_iter()
                    .filter(|p| rest.is_empty() || p.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase().contains(rest)))
                    .take(120)
                    .collect(),
            );
            if !was_shots {
                self.shot_sel = 0;
            } else if let Some(len) = self.shots.as_ref().map(Vec::len) {
                self.shot_sel = self.shot_sel.min(len.saturating_sub(1));
            }
            self.shown.clear();
            self.groups.clear();
            return;
        }
        if was_shots {
            self.shot_picked.clear();
            self.shot_anchor = None;
        }
        if query.is_empty() {
            let sel = self.arke_selection_entries();
            let catalog = &cx.global::<Catalog>().0;
            // Lead with your real most-used apps/projects (colorful real icons!) instead of a wall of generic rows.
            let mut frequent: Vec<(u32, Entry)> = catalog
                .iter()
                .filter(|e| !matches!(e.target, Target::Mode(_) | Target::Quit | Target::CheckUpdate | Target::System(_)))
                .filter_map(|e| {
                    let b = frecency.map(|f| f.bonus(e.label.as_ref())).unwrap_or(0);
                    (b > 0).then(|| (b, e.clone()))
                })
                .collect();
            frequent.sort_by_key(|f| std::cmp::Reverse(f.0));
            let mut top_apps: Vec<Entry> = frequent.into_iter().take(5).map(|(_, e)| e).collect();
            if top_apps.is_empty() {
                top_apps = catalog
                    .iter()
                    .filter(|e| matches!(e.target, Target::App(_)))
                    .take(5)
                    .cloned()
                    .collect();
            }
            let modes: Vec<Entry> = catalog
                .iter()
                .filter(|e| matches!(e.target, Target::Mode(_)))
                .cloned()
                .collect();
            self.shown = Vec::new();
            self.groups = Vec::new();
            if let Some(upd) = cx.try_global::<UpdateState>()
                && let Some(info) = &upd.available {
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
            if !sel.is_empty() {
                self.shown.extend(sel.iter().cloned());
                self.groups.push(("Selected in Arke".into(), sel));
            }
            if !top_apps.is_empty() {
                self.shown.extend(top_apps.iter().cloned());
                self.groups.push(("Frequent".into(), top_apps));
            }
            // Below the apps: the first row is what Enter opens.
            if !launcher_prefs(cx).dismissed_suite_tip && !self.suite_missing.is_empty() {
                let n = self.suite_missing.len();
                let names: Vec<&str> = self
                    .suite_missing
                    .iter()
                    .filter_map(|id| smooth_shell::SuiteCompanion::by_id(id).map(|c| c.name))
                    .collect();
                let row = Entry {
                    label: format!("Complete your Rust Suite ({n} missing)").into(),
                    detail: format!("Missing {} · Enter to see them · Ctrl+K dismiss", names.join(", ")).into(),
                    target: Target::SuitePrompt,
                };
                self.shown.push(row.clone());
                self.groups.push(("Rust Suite".into(), vec![row]));
            }
            if !modes.is_empty() {
                self.shown.extend(modes.iter().cloned());
                self.groups.push(("Commands & Modes".into(), modes));
            }
            return;
        }
        if let Some(rest) = lower.strip_prefix("arke").filter(|r| r.is_empty() || r.starts_with(' ')) {
            if arke::arke_exe().is_none() {
                self.shown = vec![Entry {
                    label: "Install Arke — Ultra-Fast Rust File Manager".into(),
                    detail: "Unlocks instant PC-wide search, open tabs & zero-Explorer screenshot saves · Enter installs".into(),
                    target: Target::SuiteApp { id: "arke".into(), installed: false, exe: None },
                }];
                self.mark_armed();
                self.groups = vec![("Rust Suite".into(), self.shown.clone())];
                return;
            }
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
        } else if shell_modes::suite_query(&lower).is_some() {
            Some("Rust Companion Suite")
        } else if shell_modes::shelf_query(&lower).is_some() {
            Some("Floating Drop Shelf")
        } else if shell_modes::ocr_query(&lower).is_some() {
            Some("Offline Screen OCR")
        } else if shell_modes::chat_query(&lower).is_some() {
            Some("AI Quick Chat (AGY · Claude · Codex)")
        } else if shell_modes::pad_query(&lower).is_some() {
            Some("Floating Clipboard Text Pad")
        } else if shell_modes::rec_query(&lower).is_some() {
            Some("Region Screen Recorder (MP4 / GIF)")
        } else if shell_modes::widgets_query(&lower).is_some() {
            Some("Liquid Glass Desktop Widgets")
        } else if scratchpad::query(&lower).is_some() {
            Some("Persistent Scratchpad")
        } else if layouts::query(&lower).is_some() {
            Some("Window Layouts")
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
        } else if glass_query(&lower).is_some() {
            Some("Glass & Transparency")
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
            shell_modes::stash_entries(rest, &shell_snapshot(cx))
        } else if let Some(rest) = shell_modes::shell_query(&lower) {
            shell_modes::shell_entries(rest, &shell_snapshot(cx))
        } else if let Some(rest) = shell_modes::suite_query(&lower) {
            shell_modes::suite_entries(rest)
        } else if shell_modes::shelf_query(&lower).is_some() {
            shell_modes::shelf_entries(&shell_snapshot(cx))
        } else if shell_modes::ocr_query(&lower).is_some() {
            shell_modes::ocr_entries()
        } else if let Some(rest) = shell_modes::typed_after(query, shell_modes::chat_query) {
            shell_modes::chat_entries(rest, &shell_snapshot(cx))
        } else if let Some(rest) = shell_modes::typed_after(query, shell_modes::pad_query) {
            shell_modes::pad_entries(rest, &shell_snapshot(cx))
        } else if shell_modes::rec_query(&lower).is_some() {
            shell_modes::rec_entries(&shell_snapshot(cx))
        } else if let Some(rest) = shell_modes::widgets_query(&lower) {
            shell_modes::widgets_entries(rest, &shell_snapshot(cx))
        } else if let Some(rest) = shell_modes::typed_after(query, scratchpad::query) {
            scratchpad::entries(rest)
        } else if let Some(rest) = shell_modes::typed_after(query, layouts::query) {
            layouts::entries(rest)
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
        } else if let Some(rest) = shell_modes::typed_after(query, shell_modes::todo_query) {
            shell_modes::todo_entries(rest, &shell_snapshot(cx))
        } else if shell_modes::otp_query(&lower).is_some() {
            shell_modes::otp_entries(&shell_snapshot(cx))
        } else if shell_modes::media_query(&lower).is_some() {
            shell_modes::media_entries(&shell_snapshot(cx))
        } else if let Some(rest) = glass_query(&lower) {
            glass_entries(rest, &launcher_prefs(cx), &shell_snapshot(cx))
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
        } else if ps_query(&lower).is_some() {
            if integrations::argus_exe().is_none() {
                vec![Entry {
                    label: "Install Argus — Native Rust Task Manager".into(),
                    detail: "Unlocks live process monitoring, tree kill & priority controls in ps mode · Enter installs".into(),
                    target: Target::SuiteApp { id: "argus".into(), installed: false, exe: None },
                }]
            } else {
                self.files.clone()
            }
        } else if tor_query(&lower).is_some() {
            // Filled in by set_query from rtbit, and refreshed while the mode is open.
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
        self.mark_armed();
        self.groups = sections(self.shown.clone(), mode);
    }

    fn mark_armed(&mut self) {
        if let Some(armed) = &self.armed {
            for e in &mut self.shown {
                if &e.label == armed {
                    e.detail = "Press Enter again to confirm".into();
                }
            }
        }
    }

    pub(super) fn set_query(&mut self, query: &str, cx: &mut Context<Self>) {
        self.query = query.to_string();
        if self.query.trim().is_empty() {
            self.picked_entries.clear();
            self.shot_picked.clear();
            self.shot_anchor = None;
        }
        self.remember_mode(cx);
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
        if shell_modes::quick_query(&lower).is_some()
            && let Some(b) = shell_bridge(cx) {
                b.send(smooth_shell::ShellCmd::RefreshScreens);
            }
        self.ps_loading = ps_query(&lower).is_some();
        self.tor_loading = tor_query(&lower).is_some();
        self.rebuild(cx);
        self.pending_select = (!self.groups.is_empty()).then_some(IndexPath::default().section(0).row(0));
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
            if integrations::argus_exe().is_none() {
                self.ps_loading = false;
                return;
            }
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
            || is_shots_query(&lower).is_some()
            || lower.starts_with("win ")
            || lower == "win"
            || lower.starts_with("clip")
            || lower.starts_with("arke")
            || lower.starts_with('?')
            || lower.starts_with("notify ")
            || lower.starts_with("proj")
            || scratchpad::query(&lower).is_some()
            || layouts::query(&lower).is_some()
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
}
