//! How the launcher looks.

use std::sync::Arc;

use gpui::{
    Context, Div, Hsla, ImageSource, InteractiveElement, IntoElement, MouseButton, ParentElement, Render, RenderImage,
    Rgba, SharedString, Stateful, StatefulInteractiveElement, Styled, WeakEntity, Window, WindowControlArea, div, img,
    linear_color_stop, linear_gradient, prelude::FluentBuilder, px,
};
use gpui_component::{
    ActiveTheme, Icon, IconName, Sizable, StyledExt,
    command::{Command, CommandGroup, CommandItem},
    input::Input,
    text::TextView,
};
use smooth_shell::{ShellPalette, ShellSnapshot};

use super::{DragPayload, Launcher, batch_payload, entry_is_pickable};
use crate::{
    Entry, Target, UpdateState, actions,
    catalog::kind,
    extras::LauncherPrefs,
    icons::{IconCache, icon_key, load_icons},
    launcher_prefs, shell_snapshot,
    theme::{glass_stops, hint, kbd, overlay_glass_bg, row_tag, shell_alpha, shell_hsla},
};

/// Details that only repeat what the tag of a row says.
const PLAIN: [&str; 8] = ["Application", "Arke command", "System", "Web", "Window", "Copy", "Arklight", "Extension"];

impl Render for Launcher {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Restore selection after `ps` auto-refresh.
        if let Some(ix) = self.pending_select.take() {
            self.state.update(cx, |s, cx| s.set_selected_index(Some(ix), window, cx));
        }

        let snap = shell_snapshot(cx);
        let pal = snap.palette;
        let prefs = launcher_prefs(cx);
        let (glass_top, glass_bot) = glass_stops(&pal, prefs.opacity);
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

        let (on_confirm, on_select) = (cx.weak_entity(), cx.weak_entity());
        let empty_text: SharedString = if self.ps_loading {
            "Loading processes from Argus…".into()
        } else if self.tor_loading {
            "Loading torrents from rustTorrent…".into()
        } else {
            "No results".into()
        };
        let chatting = self.chat.is_some();
        let has_overlay = self.has_overlay();

        let mut list = Command::new(&self.state)
            .searchable(false)
            .filterable(false)
            .bordered(false)
            .large()
            .max_h(px(396.))
            .empty(move |_, _, cx| div().p_6().text_sm().text_color(cx.theme().muted_foreground).child(empty_text.clone()))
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
        if let Some(chat) = &self.chat {
            list = self.with_chat(list, chat, &pal);
        }
        if let Some(shots) = &self.shots {
            list = self.with_shots(list, shots, &pal, cx);
        }
        let view = cx.weak_entity();
        let groups_to_show = if chatting { 0 } else { self.groups.len() };
        for ((title, _), entries) in self.groups.iter().zip(&rows).take(groups_to_show) {
            let items = entries.iter().map(|(e, icon)| {
                let pick_num = self.entry_pick_order(e);
                result_row(e, icon.clone(), pick_num, view.clone(), pal)
            });
            list = list.group(CommandGroup::new().label(title.clone()).items(items));
        }

        let selected = self.selected_entry(cx);
        let preview = (!chatting && self.shots.is_none()).then(|| self.render_preview(selected.as_ref(), &pal, cx));
        let batch_bar = (!chatting && self.shots.is_none() && !self.picked_entries.is_empty())
            .then(|| self.render_list_batch_bar(&pal, cx));
        let footer = self.render_footer(&snap, selected.as_ref(), cx);
        let view_move = cx.weak_entity();
        let view_up = cx.weak_entity();

        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .rounded(px(8.))
            .border_1()
            .border_color(shell_hsla(pal.rim))
            .bg(linear_gradient(180., linear_color_stop(glass_top, 0.), linear_color_stop(glass_bot, 1.)))
            .overflow_hidden()
            .text_color(shell_hsla(pal.text))
            .on_mouse_move(move |ev, _, cx| {
                let pressed_left = ev.pressed_button == Some(MouseButton::Left);
                let pos = ev.position;
                let _ = view_move.update(cx, |this, cx| this.maybe_start_drag(pos, pressed_left, cx));
            })
            .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                let _ = view_up.update(cx, |this, _| this.cancel_pending_drag());
            })
            .child(self.render_top_bar(&prefs, &pal, cx))
            .child(self.render_search_box(&pal, cx))
            .children(batch_bar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .px_4()
                    .pb_3()
                    .flex()
                    .gap_3()
                    .child(div().flex_1().min_w_0().min_h_0().child(list))
                    .children(preview),
            )
            .child(footer)
            .children(has_overlay.then(|| self.render_backdrop(cx)))
            .children(self.render_inspector(&pal))
            .children(self.render_rename_prompt(&pal))
            .children(self.render_action_panel(&pal, cx))
    }
}

/// One row of the list. `real` is its icon, if Windows has one and it is loaded.
fn result_row(
    e: &Entry,
    real: Option<Arc<RenderImage>>,
    pick_num: Option<usize>,
    view: WeakEntity<Launcher>,
    pal: ShellPalette,
) -> CommandItem {
    let (entry, art, swatch) = (e.clone(), cover(e), swatch(e).map(|(rgba, _)| rgba));
    let pickable = entry_is_pickable(e);
    let (tag, icon, tint) = kind(e);
    let (label, mut detail) = (e.label.clone(), e.detail.clone());
    if PLAIN.contains(&detail.as_ref()) {
        detail = SharedString::default();
    }
    let armed = detail.as_ref() == "Press Enter again to confirm";
    let (fg, muted, warn_col, primary, on_accent) = (
        shell_hsla(pal.text),
        shell_hsla(pal.dim),
        shell_hsla(pal.bad),
        shell_hsla(pal.accent),
        shell_hsla(pal.on_accent),
    );
    let swatch_rim = shell_hsla(pal.rim);
    let glyph_alpha = if pal.dark { 0.14 } else { 0.12 };
    CommandItem::new().label(e.label.clone()).child(move |_, _| {
        let entry_r = entry.clone();
        let entry_l = entry.clone();
        let view_r = view.clone();
        let view_l = view.clone();
        let has_detail = !detail.is_empty();
        div()
            .flex()
            .items_center()
            .gap_3()
            .w_full()
            .min_w_0()
            .pr_3()
            .py_0p5()
            .on_mouse_down(MouseButton::Left, move |ev, _, cx| {
                if !pickable {
                    return;
                }
                let entry_l = entry_l.clone();
                if ev.modifiers.control {
                    cx.stop_propagation();
                    let _ = view_l.update(cx, |this, cx| this.toggle_entry_pick(entry_l, cx));
                    return;
                }
                let pos = ev.position;
                let _ = view_l.update(cx, |this, _| {
                    if let Some((payload, count)) = this.entry_drag_for_row(&entry_l) {
                        this.arm_drag(pos, payload, count);
                    }
                });
            })
            .on_mouse_down(MouseButton::Right, move |_, _, cx| {
                let entry_r = entry_r.clone();
                let _ = view_r.update(cx, |this, cx| this.open_action_panel_for_entry(entry_r, cx));
            })
            .when_some(pick_num, |d, num| {
                d.child(
                    div()
                        .flex_none()
                        .size(px(18.))
                        .rounded_full()
                        .bg(primary)
                        .text_color(on_accent)
                        .text_xs()
                        .font_semibold()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(num.to_string()),
                )
            })
            .child(match (swatch, real.clone(), art.clone()) {
                (Some(rgba), _, _) => div()
                    .flex_none()
                    .size(px(28.))
                    .rounded(px(7.))
                    .bg(rgba)
                    .border_1()
                    .border_color(swatch_rim),
                (None, _, Some(path)) => div()
                    .flex_none()
                    .size(px(28.))
                    .rounded(px(7.))
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(img(path).size(px(28.)).rounded(px(7.))),
                (None, real, None) => match real {
                    Some(image) => div()
                        .flex_none()
                        .size(px(28.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(img(ImageSource::Render(image)).size(px(26.))),
                    None => div()
                        .flex_none()
                        .size(px(28.))
                        .rounded(px(8.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(Hsla { a: glyph_alpha, ..tint })
                        .text_color(tint)
                        .child(Icon::new(icon.clone()).size_4()),
                },
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().text_sm().font_medium().truncate().text_color(fg).child(label.clone()))
                    .when(has_detail, |d| {
                        d.child(
                            div()
                                .text_xs()
                                .truncate()
                                .text_color(if armed { warn_col } else { muted })
                                .child(detail.clone()),
                        )
                    }),
            )
            .child(row_tag(tag, &pal))
    })
}

/// The picture of a game, if it has one.
fn cover(e: &Entry) -> Option<std::path::PathBuf> {
    match &e.target {
        Target::Game(g) => g.icon.as_ref().filter(|p| p.extension().is_some_and(|x| x == "jpg")).cloned(),
        _ => None,
    }
}

/// The colour that was copied, and how it is written.
fn swatch(e: &Entry) -> Option<(Rgba, String)> {
    match &e.target {
        Target::StashItem(item) => item.color().map(|c| (Rgba { r: c.r, g: c.g, b: c.b, a: 1.0 }, c.hex())),
        _ => None,
    }
}

fn fmt_timer_short(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m:02}:{s:02}") }
}

fn short_hint_label(label: &str) -> SharedString {
    if label.chars().count() > 18 {
        format!("{}…", label.chars().take(17).collect::<String>()).into()
    } else {
        label.to_string().into()
    }
}

impl Launcher {
    fn has_overlay(&self) -> bool {
        self.action_panel.is_some() || self.inspector.is_some() || self.rename_prompt.is_some()
    }

    /// The handle along the top edge: grab it anywhere to move the window, or pin it open (`Ctrl+P`).
    fn render_top_bar(&self, prefs: &LauncherPrefs, pal: &ShellPalette, cx: &mut Context<Self>) -> Div {
        let (fg, primary, subtle_hover) = (shell_hsla(pal.text), shell_hsla(pal.accent), shell_hsla(pal.glow));
        let view_center = cx.weak_entity();
        let view_pin = cx.weak_entity();
        let pinned = self.pinned_open;
        let dragging = self.dragging_count;
        div()
            .flex_none()
            .h(px(24.))
            .w_full()
            .px_4()
            .flex()
            .items_center()
            .gap_2()
            .when_some(dragging, |d, n| {
                d.child(
                    div()
                        .flex_none()
                        .px_2()
                        .py(px(1.))
                        .rounded_full()
                        .bg(shell_alpha(pal.accent, 0.22))
                        .text_xs()
                        .font_medium()
                        .text_color(primary)
                        .child(if n == 1 { "Dragging 1 item…".to_string() } else { format!("Dragging {n} items…") }),
                )
            })
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .window_control_area(WindowControlArea::Drag)
                    .cursor_grab()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(div().w(px(38.)).h(px(3.5)).rounded_full().bg(shell_hsla(pal.track))),
            )
            .when(prefs.pos.is_some(), |d| {
                d.child(
                    div()
                        .id("recenter-btn")
                        .flex_none()
                        .px_1p5()
                        .py(px(1.))
                        .rounded(px(5.))
                        .text_xs()
                        .text_color(shell_hsla(pal.faint))
                        .cursor_pointer()
                        .hover(move |s| s.bg(subtle_hover).text_color(fg))
                        .on_click(move |_, _, cx| {
                            let _ = view_center.update(cx, |this, cx| this.recenter(cx));
                        })
                        .child("Center"),
                )
            })
            .child(
                div()
                    .id("pin-open-btn")
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py(px(1.))
                    .rounded_full()
                    .text_xs()
                    .cursor_pointer()
                    .bg(if pinned { shell_alpha(pal.accent, 0.22) } else { Hsla::transparent_black() })
                    .text_color(if pinned { primary } else { shell_hsla(pal.faint) })
                    .hover(move |s| s.bg(if pinned { shell_alpha(pal.accent, 0.30) } else { subtle_hover }).text_color(if pinned { primary } else { fg }))
                    .on_click(move |_, _, cx| {
                        let _ = view_pin.update(cx, |this, cx| this.toggle_pin_open(cx));
                    })
                    .when(pinned, |d| d.child(div().size(px(5.5)).rounded_full().bg(primary)))
                    .child(if pinned { "Pinned" } else { "Pin" }),
            )
    }

    /// Floating selection toolbar shown above results when 1+ files, clips, emojis, or snippets are multi-selected.
    fn render_list_batch_bar(&self, pal: &ShellPalette, cx: &mut Context<Self>) -> Div {
        let (fg, muted, primary, on_accent) = (
            shell_hsla(pal.text),
            shell_hsla(pal.dim),
            shell_hsla(pal.accent),
            shell_hsla(pal.on_accent),
        );
        let subtle_hover = shell_hsla(pal.glow);
        let count = self.picked_entries.len();
        let payload = batch_payload(&self.picked_entries);
        let is_files = matches!(payload, Some(DragPayload::Files(_)));
        let copy_label = if is_files {
            if count == 1 { "Copy 1 file".to_string() } else { format!("Copy {count} files") }
        } else if count == 1 {
            "Copy 1 item".to_string()
        } else {
            format!("Copy {count} joined")
        };
        let drag_label = if count == 1 { "Drag 1".to_string() } else { format!("Drag {count}") };
        let view_copy = cx.weak_entity();
        let view_drag = cx.weak_entity();
        let view_clear = cx.weak_entity();
        let accent_hover = shell_hsla(pal.accent.mix(smooth_shell::ShellColor::WHITE, 0.14));

        div()
            .flex_none()
            .px_4()
            .pb_2()
            .child(
                div()
                    .px_3()
                    .py_1p5()
                    .rounded(px(10.))
                    .bg(shell_alpha(pal.accent, 0.12))
                    .border_1()
                    .border_color(shell_alpha(pal.accent, 0.30))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().size(px(7.)).rounded_full().bg(primary))
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(fg)
                                    .child(format!("{count} selected")),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child("Ctrl+Click to add · drag any selected item out"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .when_some(payload.clone(), |d, p| {
                                d.child(
                                    div()
                                        .id("batch-drag-pill")
                                        .px_2p5()
                                        .py(px(3.))
                                        .rounded_full()
                                        .bg(shell_hsla(pal.card))
                                        .border_1()
                                        .border_color(shell_hsla(pal.line))
                                        .text_xs()
                                        .font_medium()
                                        .text_color(fg)
                                        .cursor_grab()
                                        .hover(move |s| s.bg(subtle_hover))
                                        .on_mouse_down(MouseButton::Left, move |ev, _, cx| {
                                            let p = p.clone();
                                            let pos = ev.position;
                                            let _ = view_drag.update(cx, |this, _| this.arm_drag(pos, p, count));
                                        })
                                        .child(drag_label),
                                )
                            })
                            .child(
                                div()
                                    .id("batch-copy-btn")
                                    .px_2p5()
                                    .py(px(3.))
                                    .rounded_full()
                                    .bg(primary)
                                    .text_color(on_accent)
                                    .text_xs()
                                    .font_semibold()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(accent_hover))
                                    .on_click(move |_, window, cx| {
                                        let _ = view_copy.update(cx, |this, cx| this.copy_picked_entries(false, window, cx));
                                    })
                                    .child(copy_label),
                            )
                            .child(
                                div()
                                    .id("batch-clear-btn")
                                    .px_2()
                                    .py(px(3.))
                                    .rounded_full()
                                    .text_xs()
                                    .text_color(muted)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(subtle_hover).text_color(fg))
                                    .on_click(move |_, _, cx| {
                                        let _ = view_clear.update(cx, |this, cx| this.clear_picked_entries(cx));
                                    })
                                    .child("Clear"),
                            ),
                    ),
            )
    }

    fn render_search_box(&self, pal: &ShellPalette, cx: &mut Context<Self>) -> Div {
        let (fg, muted, line) = (shell_hsla(pal.text), shell_hsla(pal.dim), shell_hsla(pal.line));
        let subtle_hover = shell_hsla(pal.glow);
        let view_clear = cx.weak_entity();
        div()
            .flex_none()
            .px_4()
            .pt_0p5()
            .pb_2p5()
            .child(
                div()
                    .h(px(46.))
                    .px_3p5()
                    .rounded(px(12.))
                    .bg(shell_hsla(pal.well))
                    .border_1()
                    .border_color(line)
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .child(div().flex_none().text_color(muted).child(Icon::new(IconName::Search).size_4()))
                    .child(div().flex_1().min_w_0().child(Input::new(&self.input).large().appearance(false).p_0()))
                    .when(!self.query.is_empty(), |d| {
                        d.child(
                            div()
                                .id("clear-query-btn")
                                .flex_none()
                                .size(px(22.))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_color(muted)
                                .cursor_pointer()
                                .hover(move |s| s.bg(subtle_hover).text_color(fg))
                                .on_click(move |_, window, cx| {
                                    let _ = view_clear.update(cx, |this, cx| this.set_query_text("", window, cx));
                                })
                                .child(Icon::new(IconName::Close).size_3()),
                        )
                    }),
            )
    }

    /// The conversation with the local AI, in place of the results.
    fn with_chat(&self, list: Command, chat: &std::sync::Mutex<crate::integrations::Chat>, pal: &ShellPalette) -> Command {
        let (fg, muted, asked) = (shell_hsla(pal.text), shell_hsla(pal.dim), shell_alpha(pal.accent, 0.20));
        let (card, line) = (shell_hsla(pal.card), shell_hsla(pal.line));
        let turns = chat.lock().unwrap().turns.clone();
        let scroll = self.chat_scroll.clone();
        list.empty(move |_, _, _| {
            div()
                .id("chat")
                .max_h(px(396.))
                .overflow_y_scroll()
                .track_scroll(&scroll)
                .px_2()
                .py_2()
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
                                    .max_w(px(560.))
                                    .px_3p5()
                                    .py_2()
                                    .rounded(px(12.))
                                    .bg(asked)
                                    .text_color(fg)
                                    .child(t.question.clone()),
                            ),
                        )
                        .children(status.map(|s| div().text_xs().italic().text_color(muted).child(s)))
                        .when(!t.answer.is_empty(), |d| {
                            d.child(
                                div()
                                    .p_3p5()
                                    .rounded(px(12.))
                                    .bg(card)
                                    .border_1()
                                    .border_color(line)
                                    .child(TextView::markdown(("answer", i), t.answer.clone()).selectable(true)),
                            )
                        })
                }))
        })
    }

    /// The grid of screenshots, in place of the results, with multi-select, batch copy, and native drag-out.
    fn with_shots(&self, list: Command, shots: &[std::path::PathBuf], pal: &ShellPalette, cx: &mut Context<Self>) -> Command {
        let (fg, muted, primary, on_accent) = (
            shell_hsla(pal.text),
            shell_hsla(pal.dim),
            shell_hsla(pal.accent),
            shell_hsla(pal.on_accent),
        );
        let (card, line, rim, subtle_hover) =
            (shell_hsla(pal.card), shell_hsla(pal.line), shell_hsla(pal.rim), shell_hsla(pal.glow));
        let accent_hover = shell_hsla(pal.accent.mix(smooth_shell::ShellColor::WHITE, 0.14));
        let accent_bg = shell_alpha(pal.accent, 0.16);
        let keys: Vec<String> = shots.iter().map(|p| format!("thumb:{}", p.display())).collect();
        let cache = cx.global::<IconCache>();
        let missing: Vec<String> = keys.iter().filter(|k| !cache.tried.contains(*k)).cloned().collect();
        let thumbs: Vec<Option<Arc<RenderImage>>> = keys.iter().map(|k| cache.loaded.get(k).cloned()).collect();
        load_icons(missing, cx.weak_entity(), cx);
        let (sel, scroll, view) = (self.shot_sel, self.shots_scroll.clone(), cx.weak_entity());
        let picked_count = self.shot_picked.len();
        let pinned = self.pinned_open;
        let batch_drag = self.shot_batch_drag();
        let pick_orders: Vec<Option<usize>> = shots.iter().map(|p| self.shot_pick_order(p)).collect();
        let names: Vec<SharedString> = shots
            .iter()
            .map(|p| p.file_stem().unwrap_or_default().to_string_lossy().to_string().into())
            .collect();
        let total = names.len();
        list.empty(move |_, _, _| {
            let view_snip = view.clone();
            let view_pin = view.clone();
            let view_copy = view.clone();
            let view_drag = view.clone();
            let view_all = view.clone();
            let view_clr = view.clone();

            let toolbar = div()
                .flex_none()
                .pb_2()
                .px_1()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(if picked_count > 0 {
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .px_2()
                                .py(px(3.))
                                .rounded_full()
                                .bg(accent_bg)
                                .text_xs()
                                .font_semibold()
                                .text_color(primary)
                                .child(format!("{picked_count} selected")),
                        )
                        .child(
                            div()
                                .id("shots-copy-picked")
                                .px_2p5()
                                .py(px(3.))
                                .rounded_full()
                                .bg(primary)
                                .text_color(on_accent)
                                .text_xs()
                                .font_semibold()
                                .cursor_pointer()
                                .hover(move |s| s.bg(accent_hover))
                                .on_click(move |_, window, cx| {
                                    let _ = view_copy.update(cx, |this, cx| this.copy_picked_shots(false, window, cx));
                                })
                                .child(if picked_count == 1 {
                                    "Copy 1 image".to_string()
                                } else {
                                    format!("Copy {picked_count} files")
                                }),
                        )
                        .when_some(batch_drag.clone(), |d, (payload, cnt)| {
                            d.child(
                                div()
                                    .id("shots-drag-picked")
                                    .px_2p5()
                                    .py(px(3.))
                                    .rounded_full()
                                    .bg(card)
                                    .border_1()
                                    .border_color(line)
                                    .text_xs()
                                    .font_medium()
                                    .text_color(fg)
                                    .cursor_grab()
                                    .hover(move |s| s.bg(subtle_hover))
                                    .on_mouse_down(MouseButton::Left, move |ev, _, cx| {
                                        let payload = payload.clone();
                                        let pos = ev.position;
                                        let _ = view_drag.update(cx, |this, _| this.arm_drag(pos, payload, cnt));
                                    })
                                    .child(format!("Drag {cnt}")),
                            )
                        })
                        .child(
                            div()
                                .id("shots-select-all")
                                .px_2()
                                .py(px(3.))
                                .rounded_full()
                                .text_xs()
                                .text_color(muted)
                                .cursor_pointer()
                                .hover(move |s| s.bg(subtle_hover).text_color(fg))
                                .on_click(move |_, _, cx| {
                                    let _ = view_all.update(cx, |this, cx| this.select_all_shots(cx));
                                })
                                .child("All"),
                        )
                        .child(
                            div()
                                .id("shots-clear-picked")
                                .px_2()
                                .py(px(3.))
                                .rounded_full()
                                .text_xs()
                                .text_color(muted)
                                .cursor_pointer()
                                .hover(move |s| s.bg(subtle_hover).text_color(fg))
                                .on_click(move |_, _, cx| {
                                    let _ = view_clr.update(cx, |this, cx| this.clear_shot_picks(cx));
                                })
                                .child("Clear"),
                        )
                } else {
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().text_xs().font_medium().text_color(fg).child(format!("{total} screenshots")))
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child("Drag out to any tab · Ctrl+Click or check boxes to select multiple"),
                        )
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .id("shots-stay-open")
                                .px_2()
                                .py(px(3.))
                                .rounded_full()
                                .bg(if pinned { accent_bg } else { card })
                                .border_1()
                                .border_color(if pinned { primary } else { line })
                                .text_xs()
                                .text_color(if pinned { primary } else { muted })
                                .cursor_pointer()
                                .hover(move |s| s.bg(subtle_hover).text_color(fg))
                                .on_click(move |_, _, cx| {
                                    let _ = view_pin.update(cx, |this, cx| this.toggle_pin_open(cx));
                                })
                                .child(if pinned { "Stay Open: ON" } else { "Stay Open" }),
                        )
                        .child(
                            div()
                                .id("shots-new-snip")
                                .px_2p5()
                                .py(px(3.))
                                .rounded_full()
                                .bg(card)
                                .border_1()
                                .border_color(line)
                                .text_xs()
                                .font_medium()
                                .text_color(fg)
                                .cursor_pointer()
                                .hover(move |s| s.bg(subtle_hover))
                                .on_click(move |_, window, cx| {
                                    let _ = view_snip.update(cx, |this, cx| this.trigger_snip(window, cx));
                                })
                                .child("New Snip"),
                        ),
                );

            if names.is_empty() {
                return div()
                    .flex()
                    .flex_col()
                    .child(toolbar)
                    .child(div().p_6().text_sm().text_color(muted).child("No screenshots found"));
            }
            div().flex().flex_col().child(toolbar).child(
                div()
                    .id("shots")
                    .max_h(px(356.))
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .p_1()
                    .flex()
                    .flex_wrap()
                    .gap_3()
                    .children(thumbs.iter().zip(&names).zip(&pick_orders).enumerate().map(
                        |(i, ((thumb, name), &pick_num))| {
                            let view_l = view.clone();
                            let view_d = view.clone();
                            let view_r = view.clone();
                            let view_chk = view.clone();
                            let is_picked = pick_num.is_some();
                            let border_col = if is_picked || i == sel { primary } else { line };
                            div()
                                .id(("shot", i))
                                .w(px(184.))
                                .flex()
                                .flex_col()
                                .gap_1()
                                .cursor_pointer()
                                .on_mouse_down(MouseButton::Left, move |ev, _, cx| {
                                    if ev.modifiers.control || ev.modifiers.shift {
                                        return;
                                    }
                                    let pos = ev.position;
                                    let _ = view_d.update(cx, |this, _| {
                                        if let Some((payload, cnt)) = this.shot_drag_for_tile(i) {
                                            this.arm_drag(pos, payload, cnt);
                                        }
                                    });
                                })
                                .on_click(move |ev, window, cx| {
                                    let mods = ev.modifiers();
                                    let _ = view_l.update(cx, |this, cx| this.shot_click(i, mods, window, cx));
                                })
                                .on_mouse_down(MouseButton::Right, move |_, _, cx| {
                                    let _ = view_r.update(cx, |this, cx| this.open_action_panel_for_shot(i, cx));
                                })
                                .child(
                                    div()
                                        .relative()
                                        .h(px(110.))
                                        .rounded(px(10.))
                                        .overflow_hidden()
                                        .border_2()
                                        .border_color(border_col)
                                        .bg(card)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .children(thumb.clone().map(|t| {
                                            gpui::StyledImage::object_fit(
                                                img(ImageSource::Render(t)).size_full(),
                                                gpui::ObjectFit::Contain,
                                            )
                                        }))
                                        .child(
                                            div()
                                                .id(("shot-chk", i))
                                                .absolute()
                                                .top(px(6.))
                                                .left(px(6.))
                                                .size(px(20.))
                                                .rounded_full()
                                                .border_1()
                                                .border_color(if is_picked { primary } else { rim })
                                                .bg(if is_picked {
                                                    primary
                                                } else {
                                                    Hsla { h: 0., s: 0., l: 0.08, a: 0.55 }
                                                })
                                                .text_color(on_accent)
                                                .text_xs()
                                                .font_semibold()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .cursor_pointer()
                                                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                                    cx.stop_propagation();
                                                    let _ = view_chk.update(cx, |this, cx| this.toggle_shot_pick(i, cx));
                                                })
                                                .children(pick_num.map(|n| n.to_string())),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .truncate()
                                        .text_color(if is_picked || i == sel { fg } else { muted })
                                        .child(name.clone()),
                                )
                        },
                    )),
            )
        })
    }

    /// The card on the right: the selected row, and what can be done with it.
    fn render_preview(&self, selected: Option<&Entry>, pal: &ShellPalette, cx: &mut Context<Self>) -> Div {
        let (fg, muted, primary) = (shell_hsla(pal.text), shell_hsla(pal.dim), shell_hsla(pal.accent));
        let (card, line, rim) = (shell_hsla(pal.card), shell_hsla(pal.line), shell_hsla(pal.rim));
        let hover_bg = shell_hsla(pal.glow);
        let inner = if let Some(entry) = selected.cloned() {
            let (tag, icon, tint) = kind(&entry);
            let real = icon_key(&entry.target).and_then(|k| cx.global::<IconCache>().loaded.get(&k).cloned());
            let (art, swatch) = (cover(&entry), swatch(&entry));
            let is_img_stash = matches!(&entry.target, Target::StashItem(i) if matches!(i.kind, smooth_shell::StashKind::Image(_)));
            let acts = actions::actions_for(&entry);
            let primary_act = acts.first().cloned();
            let extra_acts: Vec<_> = acts.iter().skip(1).take(4).cloned().collect();
            let has_more = acts.len() > 5;
            let sub_text: SharedString = if entry.detail.is_empty()
                || PLAIN.contains(&entry.detail.as_ref())
            {
                tag.into()
            } else {
                entry.detail.clone()
            };
            let hero: Div = match (swatch, is_img_stash, real, art) {
                (Some((rgba, hex)), _, _, _) => div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1p5()
                    .child(div().w(px(120.)).h(px(56.)).rounded(px(12.)).bg(rgba).border_1().border_color(rim))
                    .child(div().text_xs().font_medium().text_color(muted).child(hex)),
                (_, true, Some(img_rc), _) => div()
                    .w(px(176.))
                    .h(px(96.))
                    .rounded(px(10.))
                    .overflow_hidden()
                    .bg(shell_hsla(pal.well))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(gpui::StyledImage::object_fit(img(ImageSource::Render(img_rc)).size_full(), gpui::ObjectFit::Contain)),
                (_, _, _, Some(path)) => div()
                    .w(px(140.))
                    .h(px(78.))
                    .rounded(px(10.))
                    .overflow_hidden()
                    .child(gpui::StyledImage::object_fit(img(path).size_full(), gpui::ObjectFit::Cover)),
                (_, _, Some(img_rc), None) => div()
                    .size(px(56.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(img(ImageSource::Render(img_rc)).size(px(52.))),
                _ => div()
                    .size(px(52.))
                    .rounded(px(14.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(Hsla { a: if pal.dark { 0.16 } else { 0.13 }, ..tint })
                    .text_color(tint)
                    .child(Icon::new(icon).size_6()),
            };

            let view_cta = cx.weak_entity();
            let entry_cta = entry.clone();
            let cta_el = primary_act.map(|act| {
                let act_kind = act.kind.clone();
                let cta_label = act.label.clone();
                let accent_hover = shell_hsla(pal.accent.mix(smooth_shell::ShellColor::WHITE, 0.12));
                div()
                    .id("preview-primary-btn")
                    .w_full()
                    .px_3()
                    .py_2()
                    .rounded(px(10.))
                    .bg(primary)
                    .text_color(shell_hsla(pal.on_accent))
                    .text_xs()
                    .font_semibold()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap_1p5()
                    .cursor_pointer()
                    .hover(move |s| s.bg(accent_hover))
                    .on_click(move |_, window, cx| {
                        let _ = view_cta.update(cx, |this, cx| {
                            Self::record_frecency(entry_cta.label.as_ref(), cx);
                            if this.run_action(&act_kind, window, cx) {
                                window.remove_window();
                            }
                        });
                    })
                    .child(cta_label)
            });

            let view_extra = cx.weak_entity();
            let entry_extra_lbl = entry.label.clone();
            let extra_rows: Vec<gpui::AnyElement> = extra_acts
                .into_iter()
                .enumerate()
                .map(|(i, act)| {
                    let v = view_extra.clone();
                    let lbl = entry_extra_lbl.clone();
                    let kind_a = act.kind.clone();
                    let col = if act.destructive { shell_hsla(pal.bad) } else { fg };
                    let ico_col = if act.destructive { shell_hsla(pal.bad) } else { muted };
                    div()
                        .id(("preview-act", i))
                        .w_full()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_2p5()
                        .py_1p5()
                        .rounded(px(8.))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(move |_, window, cx| {
                            let _ = v.update(cx, |this, cx| {
                                Self::record_frecency(lbl.as_ref(), cx);
                                if this.run_action(&kind_a, window, cx) {
                                    window.remove_window();
                                }
                            });
                        })
                        .child(div().flex_none().text_color(ico_col).child(Icon::new(act.icon).size_3p5()))
                        .child(div().flex_1().min_w_0().truncate().text_xs().text_color(col).child(act.label))
                        .children(act.shortcut.map(|s| div().flex_none().text_xs().text_color(shell_hsla(pal.faint)).child(s)))
                        .into_any_element()
                })
                .collect();

            let view_more = cx.weak_entity();
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .items_center()
                .gap_2p5()
                .child(
                    div()
                        .w_full()
                        .window_control_area(WindowControlArea::Drag)
                        .cursor_grab()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_2p5()
                        .child(div().pt_2().child(hero))
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap_0p5()
                                .child(div().w_full().text_sm().font_semibold().truncate().text_center().text_color(fg).child(entry.label))
                                .child(div().w_full().text_xs().truncate().text_center().text_color(muted).child(sub_text)),
                        ),
                )
                .children(cta_el)
                .when(!extra_rows.is_empty(), |d| {
                    d.child(div().w_full().h(px(1.)).bg(line))
                        .child(div().w_full().flex_1().min_h_0().flex().flex_col().gap_0p5().children(extra_rows))
                })
                .when(has_more, |d| {
                    d.child(
                        div()
                            .id("preview-more-acts")
                            .w_full()
                            .pt_1()
                            .text_xs()
                            .text_center()
                            .text_color(shell_hsla(pal.faint))
                            .cursor_pointer()
                            .hover(move |s| s.text_color(fg))
                            .on_click(move |_, _, cx| {
                                let _ = view_more.update(cx, |this, cx| this.open_action_panel_for_current(cx));
                            })
                            .child("More actions · Ctrl K"),
                    )
                })
        } else {
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .child(
                    div()
                        .size(px(44.))
                        .rounded(px(12.))
                        .bg(shell_alpha(pal.accent, 0.14))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(primary)
                        .child(Icon::new(IconName::Search).size_5()),
                )
                .child(div().text_sm().font_medium().text_color(fg).child("Arklight"))
                .child(div().text_xs().text_center().text_color(muted).child("Type to search apps, files, shell controls, or ? to ask Muse"))
        };

        div()
            .flex_none()
            .w(px(268.))
            .h_full()
            .rounded(px(14.))
            .bg(card)
            .border_1()
            .border_color(line)
            .p_3p5()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(inner)
    }

    fn render_footer(&self, snap: &ShellSnapshot, selected: Option<&Entry>, cx: &mut Context<Self>) -> Div {
        let pal = &snap.palette;
        let (fg, muted, primary) = (shell_hsla(pal.text), shell_hsla(pal.dim), shell_hsla(pal.accent));
        let (card, line) = (shell_hsla(pal.card), shell_hsla(pal.line));
        // Dynamic footer hints from the currently selected item/mode
        let selected_hints: Vec<Div> = if self.chat.is_some() {
            vec![hint("Send", "↵", pal)]
        } else if self.shots.is_some() {
            if !self.shot_picked.is_empty() {
                vec![
                    hint(format!("Copy {}", self.shot_picked.len()), "↵", pal),
                    hint("Pin", "Ctrl P", pal),
                ]
            } else {
                vec![hint("Copy", "↵", pal), hint("Keep Open", "Shift ↵", pal), hint("Pin", "Ctrl P", pal)]
            }
        } else if !self.picked_entries.is_empty() {
            vec![
                hint(format!("Copy {}", self.picked_entries.len()), "↵", pal),
                hint("Pin", "Ctrl P", pal),
            ]
        } else if let Some(entry) = selected {
            let acts = actions::actions_for(entry);
            let mut h = Vec::new();
            if let Some(first) = acts.first() {
                h.push(hint(short_hint_label(first.label.as_ref()), "↵", pal));
            }
            if entry_is_pickable(entry) {
                h.push(hint("Pin", "Ctrl P", pal));
            }
            h
        } else {
            vec![hint("Open", "↵", pal)]
        };

        let view_for_actions_btn = cx.weak_entity();
        let subtle_hover = shell_hsla(pal.glow);
        let actions_pill = div()
            .id("footer-actions-btn")
            .flex()
            .items_center()
            .gap_1p5()
            .px_1p5()
            .py(px(2.))
            .rounded(px(6.))
            .cursor_pointer()
            .hover(move |s| s.bg(subtle_hover))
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
            .child(kbd("Ctrl K", pal))
            .child("Actions");

        let esc_label = if self.has_overlay()
            || self.chat.is_some()
            || self.armed.is_some()
            || !self.shot_picked.is_empty()
            || !self.picked_entries.is_empty()
        {
            "Back"
        } else {
            "Close"
        };

        // Quiet live telemetry badges (only shown when genuinely active — never noisy!).
        let muse_chip = (snap.muse.online && !snap.muse.game_mode).then(|| {
            let view_m = cx.weak_entity();
            let (dot_col, label) = if snap.muse.generating && snap.muse.tok_per_sec > 0.5 {
                (primary, format!("Muse {:.0} t/s", snap.muse.tok_per_sec))
            } else if snap.muse.generating {
                (primary, "Muse…".to_string())
            } else {
                (shell_hsla(pal.good), "Muse".to_string())
            };
            div()
                .id("footer-muse-chip")
                .flex()
                .items_center()
                .gap_1p5()
                .px_2()
                .py(px(2.))
                .rounded_full()
                .bg(card)
                .text_color(muted)
                .cursor_pointer()
                .hover(move |s| s.bg(subtle_hover).text_color(fg))
                .on_click(move |_, window, cx| {
                    let _ = view_m.update(cx, |this, cx| this.set_query_text("usage ", window, cx));
                })
                .child(div().size(px(6.)).rounded_full().bg(dot_col))
                .child(label)
        });

        let timer_chip = snap.timer.as_ref().map(|t| {
            let view_t = cx.weak_entity();
            let text = fmt_timer_short(t.left_secs);
            let dot = if t.paused { shell_hsla(pal.warn) } else { primary };
            div()
                .id("footer-timer-chip")
                .flex()
                .items_center()
                .gap_1p5()
                .px_2()
                .py(px(2.))
                .rounded_full()
                .bg(shell_alpha(pal.accent, 0.14))
                .text_color(fg)
                .cursor_pointer()
                .hover(move |s| s.bg(subtle_hover))
                .on_click(move |_, window, cx| {
                    let _ = view_t.update(cx, |this, cx| this.set_query_text("timer ", window, cx));
                })
                .child(div().size(px(6.)).rounded_full().bg(dot))
                .child(text)
        });

        let update_pill = cx.try_global::<UpdateState>().and_then(|u| u.available.clone()).filter(|_| !self.has_overlay()).map(|info| {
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
                .px_2()
                .py(px(2.))
                .rounded_full()
                .cursor_pointer()
                .bg(shell_alpha(pal.accent, 0.18))
                .text_color(primary)
                .hover(move |s| s.bg(shell_alpha(pal.accent, 0.28)))
                .on_click(move |_, _, cx| {
                    let e = entry.clone();
                    let _ = view_upd.update(cx, |this, cx| this.open_action_panel_for_entry(e, cx));
                })
                .child(format!("v{ver}"))
        });

        // Serene, translucent glass footer — brand & middle spacer are native drag zones.
        div()
            .flex_none()
            .flex()
            .items_center()
            .h(px(40.))
            .px_4()
            .border_t_1()
            .border_color(line)
            .text_xs()
            .text_color(shell_hsla(pal.faint))
            .child(
                div()
                    .flex_none()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .h_full()
                            .window_control_area(WindowControlArea::Drag)
                            .cursor_grab()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().size(px(7.)).rounded_full().bg(primary))
                            .child(div().font_medium().text_color(muted).child("Arklight")),
                    )
                    .children(muse_chip)
                    .children(timer_chip)
                    .children(update_pill),
            )
            .child(div().flex_1().h_full().window_control_area(WindowControlArea::Drag).cursor_grab())
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_3()
                    .children(selected_hints)
                    .child(actions_pill)
                    .child(hint(esc_label, "Esc", pal)),
            )
    }

    /// Behind whatever lies on top. A click there closes it.
    fn render_backdrop(&self, cx: &mut Context<Self>) -> Stateful<Div> {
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
    }

    fn render_action_panel(&self, pal: &ShellPalette, cx: &mut Context<Self>) -> Option<Div> {
        let panel = self.action_panel.as_ref()?;
        let (fg, muted, primary) = (shell_hsla(pal.text), shell_hsla(pal.dim), shell_hsla(pal.accent));
        let danger_color = shell_hsla(pal.bad);
        let sel_bg = shell_hsla(if pal.dark {
            pal.accent.mix(smooth_shell::ShellColor::WHITE, 0.40).alpha(0.16)
        } else {
            pal.accent.mix(smooth_shell::ShellColor::WHITE, 0.70).alpha(0.55)
        });
        let hover_bg = shell_hsla(pal.glow);
        let line = shell_hsla(pal.line);
        let rim = shell_hsla(pal.rim);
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
                        .font_medium()
                        .text_color(muted)
                        .child(act.section)
                        .into_any_element(),
                );
            }
            let is_sel = pos == selected;
            let is_armed = armed == Some(*orig_ix);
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
                    .rounded(px(8.))
                    .cursor_pointer()
                    .when(is_sel, |d| d.bg(sel_bg))
                    .hover(move |s| s.bg(hover_bg))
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
                    .children(act.shortcut.map(|s| div().flex_none().text_xs().child(kbd(s, pal))))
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
                .bottom(px(50.))
                .w(px(340.))
                .max_h(px(360.))
                .flex()
                .flex_col()
                .rounded(px(12.))
                .border_1()
                .border_color(rim)
                .bg(overlay_glass_bg(pal))
                .overflow_hidden()
                .child(
                    div()
                        .px_3()
                        .py_2()
                        .border_b_1()
                        .border_color(line)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(div().text_xs().font_medium().truncate().text_color(fg).child(title))
                        .child(div().size(px(7.)).rounded_full().bg(primary)),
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
                        .border_color(line)
                        .text_xs()
                        .text_color(if filter_is_empty { muted } else { fg })
                        .child(filter_display),
                ),
        )
    }

    fn render_inspector(&self, pal: &ShellPalette) -> Option<Div> {
        let insp = self.inspector.as_ref()?;
        let (fg, muted, primary) = (shell_hsla(pal.text), shell_hsla(pal.dim), shell_hsla(pal.accent));
        let scroll = insp.scroll.clone();
        Some(
            div()
                .absolute()
                .inset_4()
                .bottom(px(54.))
                .flex()
                .flex_col()
                .rounded(px(12.))
                .border_1()
                .border_color(shell_hsla(pal.rim))
                .bg(overlay_glass_bg(pal))
                .overflow_hidden()
                .child(
                    div()
                        .px_4()
                        .py_2p5()
                        .border_b_1()
                        .border_color(shell_hsla(pal.line))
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

    fn render_rename_prompt(&self, pal: &ShellPalette) -> Option<Div> {
        let rename = self.rename_prompt.as_ref()?;
        let (fg, muted) = (shell_hsla(pal.text), shell_hsla(pal.dim));
        let parent = rename.path.parent().map(|p| p.display().to_string()).unwrap_or_default();
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(px(128.))
                .flex()
                .justify_center()
                .child(
                    div()
                        .w(px(470.))
                        .p_4()
                        .rounded(px(12.))
                        .border_1()
                        .border_color(shell_hsla(pal.rim))
                        .bg(overlay_glass_bg(pal))
                        .flex()
                        .flex_col()
                        .gap_2p5()
                        .child(div().text_sm().font_medium().text_color(fg).child("Rename"))
                        .child(div().text_xs().truncate().text_color(muted).child(parent))
                        .child(
                            div()
                                .px_3()
                                .py_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(shell_hsla(pal.accent))
                                .bg(shell_hsla(pal.well))
                                .text_sm()
                                .text_color(fg)
                                .child(rename.input.clone()),
                        )
                        .children(rename.error.clone().map(|e| {
                            div().text_xs().text_color(shell_hsla(pal.bad)).child(e)
                        }))
                        .child(div().text_xs().text_color(muted).child("Enter to rename · Esc to cancel")),
                ),
        )
    }
}
