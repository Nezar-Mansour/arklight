//! The shell's colours and glass, for the launcher's windows, and the small pieces drawn everywhere.

use gpui::{
    App, Hsla, ParentElement, SharedString, Styled, div, hsla, linear_color_stop, linear_gradient, px,
};
use gpui_component::{StyledExt, Theme, ThemeMode};

use crate::{Entry, Target, extras};

pub(crate) fn shell_hsla(c: smooth_shell::ShellColor) -> Hsla {
    gpui::Rgba { r: c.r, g: c.g, b: c.b, a: c.a }.into()
}

pub(crate) fn shell_alpha(c: smooth_shell::ShellColor, a: f32) -> Hsla {
    shell_hsla(c.alpha(a))
}

/// Top and bottom glass stops for the frosted launcher surface, matched to Smooth's live palette
/// and optional custom transparency override.
pub(crate) fn glass_stops(pal: &smooth_shell::ShellPalette, custom_opacity: Option<f32>) -> (Hsla, Hsla) {
    if let Some(op) = custom_opacity {
        let op = op.clamp(0.12, 0.92);
        if pal.dark {
            return (shell_alpha(pal.tint.0, op), shell_alpha(pal.tint.1, (op + 0.08).clamp(0.18, 0.95)));
        } else {
            let l = (op + 0.16).clamp(0.24, 0.92);
            return (shell_alpha(pal.tint.0, l), shell_alpha(pal.tint.1, (l + 0.06).clamp(0.30, 0.95)));
        }
    }
    if pal.dark {
        let top = shell_alpha(pal.tint.0, (pal.tint.0.a - 0.18).clamp(0.20, 0.84));
        let bot = shell_alpha(pal.tint.1, (pal.tint.1.a - 0.14).clamp(0.28, 0.90));
        (top, bot)
    } else {
        let top = shell_alpha(pal.tint.0, (pal.tint.0.a - 0.14).clamp(0.50, 0.88));
        let bot = shell_alpha(pal.tint.1, (pal.tint.1.a - 0.10).clamp(0.58, 0.92));
        (top, bot)
    }
}

/// Match `glass`, `material`, `opacity`, `fade`, or `transparent` queries for live surface tuning.
pub(crate) fn glass_query(lower: &str) -> Option<&str> {
    ["transparency", "transparent", "opacity", "material", "glass", "fade"]
        .iter()
        .find_map(|p| lower.strip_prefix(p).filter(|r| r.is_empty() || r.starts_with(' ')))
}

pub(crate) fn glass_entries(rest: &str, prefs: &extras::LauncherPrefs, snap: &smooth_shell::ShellSnapshot) -> Vec<Entry> {
    let rest = rest.trim();
    let mut out = Vec::new();
    let active_custom = prefs.opacity;

    if let Ok(pct) = rest.trim_end_matches('%').parse::<u32>() {
        let clamped = pct.clamp(12, 92);
        out.push(Entry {
            label: format!("Set Launcher Glass to {clamped}%").into(),
            detail: "Applies live without closing — press Enter to preview".into(),
            target: Target::SetLauncherOpacity(Some(clamped as f32 / 100.0)),
        });
    }

    let presets: [(&str, Option<f32>, &str); 6] = [
        ("Ultra Sheer (20%)", Some(0.20), "Crystal-clear frosted glass"),
        ("Sheer Glass (32%)", Some(0.32), "Light & faded translucent glass"),
        ("Airy Glass (44%)", Some(0.44), "Balanced Liquid Glass default"),
        ("Balanced Glass (60%)", Some(0.60), "Richer contrast over bright windows"),
        ("Deep Smoked (78%)", Some(0.78), "Dark smoked glass"),
        ("Auto (Match Smooth Bar Tint)", None, "Follows Smooth's Glass tint slider automatically"),
    ];
    for (name, mat, desc) in [
        ("Material: Liquid Glass", smooth_shell::SurfaceMaterial::LiquidGlass, "Live frosted glass blur with specular rim"),
        ("Material: Matte Frost", smooth_shell::SurfaceMaterial::Matte, "Softened high-opacity matte glass"),
        ("Material: OLED Pure Black", smooth_shell::SurfaceMaterial::Oled, "True #000000 OLED surface with crisp edge"),
        ("Material: Crisp Pixel", smooth_shell::SurfaceMaterial::CrispPixel, "High-contrast solid glass with sharp corners"),
    ] {
        if rest.is_empty() || name.to_lowercase().contains(rest) || desc.to_lowercase().contains(rest) {
            let active = snap.material == mat;
            out.push(Entry {
                label: name.into(),
                detail: if active { format!("Active · {desc}") } else { desc.to_string() }.into(),
                target: Target::ShellCmd {
                    cmd: smooth_shell::ShellCmd::SetMaterial(mat),
                    toast_msg: Some(format!("Switched to {name}")),
                    keep_open: true,
                },
            });
        }
    }
    if rest.is_empty() || "day night schedule auto light dark".contains(rest) {
        let on = snap.day_night_schedule;
        out.push(Entry {
            label: format!("{}Auto Day / Night Theme Schedule", if on { "[ON] " } else { "[OFF] " }).into(),
            detail: "Switches Light/Dark automatically at configured sunrise & sunset hours".into(),
            target: Target::ShellModule { key: smooth_shell::ModuleKey::DayNightSchedule, enabled: on },
        });
    }
    for (name, val, desc) in presets {
        let is_active = match (active_custom, val) {
            (None, None) => true,
            (Some(a), Some(b)) => (a - b).abs() < 0.03,
            _ => false,
        };
        if rest.is_empty() || rest.trim_end_matches('%').parse::<u32>().is_ok() || name.to_lowercase().contains(rest) {
            out.push(Entry {
                label: name.into(),
                detail: if is_active { format!("Active · {desc}") } else { desc.to_string() }.into(),
                target: Target::SetLauncherOpacity(val),
            });
        }
    }

    let cur_bar = (snap.look_tint * 100.0).round() as i32;
    let lighter = (snap.look_tint - 0.10).clamp(0.30, 0.95);
    let darker = (snap.look_tint + 0.10).clamp(0.30, 0.95);
    if rest.is_empty() || "bar more transparent lighter fade".contains(rest) {
        out.push(Entry {
            label: format!("Bar & Panels: More Transparent ({}%)", (lighter * 100.0).round() as i32).into(),
            detail: format!("Current bar glass tint: {cur_bar}%").into(),
            target: Target::ShellCmd {
                cmd: smooth_shell::ShellCmd::SetTint(lighter),
                toast_msg: None,
                keep_open: true,
            },
        });
    }
    if rest.is_empty() || "bar more solid darker tint".contains(rest) {
        out.push(Entry {
            label: format!("Bar & Panels: More Solid ({}%)", (darker * 100.0).round() as i32).into(),
            detail: format!("Current bar glass tint: {cur_bar}%").into(),
            target: Target::ShellCmd {
                cmd: smooth_shell::ShellCmd::SetTint(darker),
                toast_msg: None,
                keep_open: true,
            },
        });
    }
    if rest.is_empty() || "center reset position window".contains(rest) {
        out.push(Entry {
            label: "Center Launcher Window".into(),
            detail: if prefs.pos.is_some() {
                "Snap back to center (drag top handle or footer anytime)"
            } else {
                "Currently centered (drag top handle or footer to move freely)"
            }
            .into(),
            target: Target::ResetLauncherPosition,
        });
    }
    out
}

/// Deeper frosted glass surface for floating overlays (Action Panel, Inspector, Rename).
pub(crate) fn overlay_glass_bg(pal: &smooth_shell::ShellPalette) -> gpui::Background {
    let top = shell_alpha(pal.solid.mix(pal.tint.0, 0.35), if pal.dark { 0.95 } else { 0.97 });
    let bot = shell_alpha(pal.solid, if pal.dark { 0.97 } else { 0.98 });
    linear_gradient(180., linear_color_stop(top, 0.), linear_color_stop(bot, 1.))
}

/// Synchronize GPUI's global theme with Smooth's live wallpaper-derived Liquid Glass palette.
pub(crate) fn apply_theme_from_palette(pal: &smooth_shell::ShellPalette, cx: &mut App) {
    Theme::change(if pal.dark { ThemeMode::Dark } else { ThemeMode::Light }, None, cx);
    let t = Theme::global_mut(cx);
    let clear = hsla(0., 0., 0., 0.);
    let sel_bg = if pal.dark {
        smooth_shell::ShellColor::WHITE.alpha(0.095)
    } else {
        smooth_shell::ShellColor::WHITE.alpha(0.76)
    };
    t.popover = clear;
    t.background = clear;
    t.tokens.background = clear.into();
    t.tokens.popover = clear.into();
    t.foreground = shell_hsla(pal.text);
    t.popover_foreground = t.foreground;
    t.muted_foreground = shell_hsla(pal.dim);
    t.accent = shell_hsla(sel_bg);
    t.accent_foreground = t.foreground;
    t.border = shell_hsla(pal.line);
    t.input = clear;
    t.primary = shell_hsla(pal.accent);
    t.caret = t.primary;
    t.ring = clear;
    t.selection = shell_alpha(pal.accent, 0.28);
    t.radius = px(10.);
    t.radius_lg = px(14.);
}

pub(crate) fn kbd(key: impl Into<SharedString>, pal: &smooth_shell::ShellPalette) -> gpui::Div {
    div()
        .px_1p5()
        .py(px(1.5))
        .rounded(px(5.))
        .bg(shell_hsla(pal.track))
        .text_color(shell_hsla(pal.dim))
        .child(key.into())
}

pub(crate) fn hint(label: impl Into<SharedString>, key: impl Into<SharedString>, pal: &smooth_shell::ShellPalette) -> gpui::Div {
    div().flex().items_center().gap_1p5().child(kbd(key, pal)).child(label.into())
}

/// Quiet right-aligned tag — Smooth-style understated text, reserving pills only for live status.
pub(crate) fn row_tag(tag: &'static str, pal: &smooth_shell::ShellPalette) -> gpui::Div {
    match tag {
        "ON" => div()
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .py(px(1.5))
            .rounded_full()
            .bg(shell_alpha(pal.good, 0.14))
            .text_xs()
            .font_medium()
            .text_color(shell_hsla(pal.good))
            .child(div().size(px(5.)).rounded_full().bg(shell_hsla(pal.good)))
            .child("ON"),
        "2FA" => div()
            .flex_none()
            .px_2()
            .py(px(1.5))
            .rounded_full()
            .bg(shell_alpha(pal.warn, 0.15))
            .text_xs()
            .font_medium()
            .text_color(shell_hsla(pal.warn))
            .child("2FA"),
        "Update" => div()
            .flex_none()
            .px_2()
            .py(px(1.5))
            .rounded_full()
            .bg(shell_alpha(pal.accent, 0.16))
            .text_xs()
            .font_medium()
            .text_color(shell_hsla(pal.accent))
            .child("Update"),
        _ => div().flex_none().text_xs().text_color(shell_hsla(pal.faint)).child(tag),
    }
}
