//! A short message near the bottom of the screen.

use std::time::Duration;

use gpui::{
    App, AppContext, Bounds, Context, IntoElement, ParentElement, Render, SharedString, Styled, Window,
    WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, div, linear_color_stop, linear_gradient, px, size,
};
use gpui_component::{Icon, IconName, StyledExt};

use crate::{
    extras, launcher_prefs, shell_snapshot,
    theme::{glass_stops, shell_alpha, shell_hsla},
};

/// A small "Copied" note near the bottom of the screen that fades after a second.
pub(crate) struct Toast(SharedString, IconName);

impl Render for Toast {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = shell_snapshot(cx).palette;
        let prefs = launcher_prefs(cx);
        let (glass_top, glass_bot) = glass_stops(&pal, prefs.opacity);
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .gap_2p5()
            .rounded(px(8.))
            .border_1()
            .border_color(shell_hsla(pal.rim))
            .bg(linear_gradient(180., linear_color_stop(glass_top, 0.), linear_color_stop(glass_bot, 1.)))
            .text_sm()
            .font_medium()
            .text_color(shell_hsla(pal.text))
            .child(
                div()
                    .size(px(20.))
                    .rounded_full()
                    .bg(shell_alpha(pal.accent, 0.22))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(shell_hsla(pal.accent))
                    .child(Icon::new(self.1.clone()).size_3p5()),
            )
            .child(self.0.clone())
    }
}

pub(crate) fn toast(text: impl Into<SharedString>, cx: &mut App) {
    show(text.into(), IconName::Check, Duration::from_millis(1100), cx);
}

/// Something did not work: no check mark, and time to read it.
pub(crate) fn warn(text: impl Into<SharedString>, cx: &mut App) {
    show(text.into(), IconName::TriangleAlert, Duration::from_secs(5), cx);
}

fn show(text: SharedString, icon: IconName, stay: Duration, cx: &mut App) {
    let Some(display) = cx.primary_display() else { return };
    let screen = display.bounds();
    let size = size(px((96. + 7.5 * text.chars().count() as f32).clamp(220., 760.)), px(46.));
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
    let handle = cx.open_window(options, move |_, cx| cx.new(|_| Toast(text, icon)));
    cx.spawn(async move |cx| {
        let Ok(handle) = handle.await else { return };
        cx.update(|_| extras::round_corners());
        cx.background_executor().timer(stay).await;
        let _ = cx.update(|cx| handle.update(cx, |_, window, _| window.remove_window()));
    })
    .detach();
}
