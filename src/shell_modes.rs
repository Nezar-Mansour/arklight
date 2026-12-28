//! GPUI palette mode builders for Arklight × Smooth embedded shell controls:
//! `shell`/`bar`/`modules`, `vol`/`audio`, `bright`/`quick`, `pick`/`color`,
//! `usage`/`ai`/`muse`, `timer`/`focus`, `todo`/`agenda`, `otp`/`code`, `media`/`now`,
//! and unified rich `clip` backed by Smooth's Stash.

use crate::{Entry, Target, catalog::one_line};
use smooth_shell::{ModuleKey, PanelTarget, PowerMode, ShellCmd, ShellSnapshot, StashItem, StashKind};

fn strip_word<'a>(lower: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    prefixes.iter().find_map(|p| {
        lower
            .strip_prefix(p)
            .filter(|r| r.is_empty() || r.starts_with(' '))
            .map(str::trim)
    })
}

/// What follows the word that opens `mode`, with its capitals. For modes that keep the text instead of
/// only searching with it.
pub fn typed_after(query: &str, mode: fn(&str) -> Option<&str>) -> Option<&str> {
    let (word, rest) = query.split_once(' ').unwrap_or((query, ""));
    mode(&word.to_lowercase()).map(|_| rest.trim())
}

pub fn shell_query(lower: &str) -> Option<&str> {
    strip_word(lower, &["shell", "bar", "modules", "module"])
}
pub fn vol_query(lower: &str) -> Option<&str> {
    strip_word(lower, &["vol", "volume", "audio", "sound", "mixer"])
}
pub fn quick_query(lower: &str) -> Option<&str> {
    strip_word(lower, &["quick", "bright", "brightness", "qs"])
}
pub fn pick_query(lower: &str) -> Option<&str> {
    strip_word(lower, &["pick", "color", "colour", "eyedropper"])
}
pub fn usage_query(lower: &str) -> Option<&str> {
    strip_word(lower, &["usage", "ai", "muse", "limits"])
}
pub fn timer_query(lower: &str) -> Option<&str> {
    strip_word(lower, &["timer", "focus", "pomodoro"])
}
pub fn todo_query(lower: &str) -> Option<&str> {
    strip_word(lower, &["todo", "todos", "agenda", "task"])
}
pub fn otp_query(lower: &str) -> Option<&str> {
    strip_word(lower, &["otp", "2fa", "code", "codes"])
}
pub fn media_query(lower: &str) -> Option<&str> {
    strip_word(lower, &["media", "now", "music", "playing"])
}
pub fn suite_query(lower: &str) -> Option<&str> {
    strip_word(lower, &["suite", "bundle", "companions", "rust-suite"])
}
pub fn shelf_query(lower: &str) -> Option<&str> {
    strip_word(lower, &["shelf", "dropshelf", "drop"])
}
pub fn ocr_query(lower: &str) -> Option<&str> {
    strip_word(lower, &["ocr"])
}
pub fn chat_query(lower: &str) -> Option<&str> {
    strip_word(lower, &["chat", "aichat"])
}
pub fn pad_query(lower: &str) -> Option<&str> {
    // Not "notepad": that is what people type to start Notepad.
    strip_word(lower, &["pad", "textpad"])
}
pub fn rec_query(lower: &str) -> Option<&str> {
    strip_word(lower, &["rec", "record", "recorder"])
}
pub fn widgets_query(lower: &str) -> Option<&str> {
    strip_word(lower, &["widgets", "widget"])
}

pub fn is_shell_mode(lower: &str) -> bool {
    shell_query(lower).is_some()
        || vol_query(lower).is_some()
        || quick_query(lower).is_some()
        || pick_query(lower).is_some()
        || usage_query(lower).is_some()
        || timer_query(lower).is_some()
        || todo_query(lower).is_some()
        || otp_query(lower).is_some()
        || media_query(lower).is_some()
        || suite_query(lower).is_some()
        || shelf_query(lower).is_some()
        || ocr_query(lower).is_some()
        || chat_query(lower).is_some()
        || pad_query(lower).is_some()
        || rec_query(lower).is_some()
        || widgets_query(lower).is_some()
}

/// Top-level catalog entries exposing Smooth shell controls & visual panels in default search.
pub fn catalog_entries() -> Vec<Entry> {
    let mode = |label: &str, detail: &str, prefix: &'static str| Entry {
        label: label.to_string().into(),
        detail: detail.to_string().into(),
        target: Target::Mode(prefix),
    };
    let panel = |label: &str, detail: &str, p: PanelTarget| Entry {
        label: label.to_string().into(),
        detail: detail.to_string().into(),
        target: Target::ShellPanel(p),
    };
    let cmd = |label: &str, detail: &str, c: ShellCmd, toast_msg: Option<&str>, keep_open: bool| Entry {
        label: label.to_string().into(),
        detail: detail.to_string().into(),
        target: Target::ShellCmd {
            cmd: c,
            toast_msg: toast_msg.map(ToString::to_string),
            keep_open,
        },
    };
    vec![
        mode("Rust Companion Suite (Arke, Argus, FrameRust)", "Type suite to install or launch the Rust desktop trio", "suite "),
        mode("Persistent Scratchpad (Win+Shift+N)", "Type note or note <idea> for instant markdown notes", "note "),
        mode("Window Layouts", "Type layout or layout save <name> to snapshot & restore windows", "layout "),
        mode("Floating Drop Shelf (Win+Shift+D)", "Type shelf to stage files & drag all out or ZIP", "shelf "),
        mode("AI Quick Chat (AGY, Claude Code, Codex)", "Type chat or chat <prompt> to start a session with any AI CLI", "chat "),
        mode("Floating Clipboard Text Pad", "Type pad to edit clipboard text, format JSON, redact secrets & paste back", "pad "),
        mode("Region Screen Recorder (MP4 / GIF · Win+Shift+R)", "Type rec to record any region or window to MP4 or GIF", "rec "),
        mode("Liquid Glass Desktop Widgets", "Type widgets to toggle Clock, Now Playing, System Vitals & AI cards", "widgets "),
        mode("Shell modules & toggles", "Type shell or bar to toggle any module ON/OFF", "shell "),
        mode("Volume & audio mixer", "Type vol, vol 65, or audio for outputs & per-app mixer", "vol "),
        mode("Quick settings & brightness", "Type quick or bright 70 for brightness, Wi-Fi, BT & power", "quick "),
        mode("AI limits & Muse telemetry", "Type usage or muse for live :11437 stats & AI quotas", "usage "),
        mode("Timers & focus mode", "Type timer 10m or focus 25m", "timer "),
        mode("To-dos & calendar quick-add", "Type todo or agenda (e.g. todo standup 14:30)", "todo "),
        mode("2FA / OTP login codes", "Type otp or code to paste recent verification codes", "otp "),
        mode("Now playing & media controls", "Type media or now for GSMTC playback controls", "media "),
        cmd(
            "Take Screenshot (Snip)",
            "Capture a window, region, or full screen with Arklight's Liquid Glass snipper (PrintScreen)",
            ShellCmd::StartSnip,
            None,
            false,
        ),
        cmd(
            "Record Screen Region (MP4 / GIF · Win+Shift+R)",
            "Select any region or window to record to MP4 / GIF and fly straight into the Pill",
            ShellCmd::StartRecord(smooth_shell::RecordFormat::Auto),
            None,
            false,
        ),
        cmd(
            "Open Floating Clipboard Text Pad",
            "Edit, trim, prettify JSON, dedupe, or redact text in a floating Liquid Glass pad",
            ShellCmd::OpenTextPad(None),
            None,
            false,
        ),
        cmd(
            "Extract Text from Screen (OCR · Win+Shift+T)",
            "Drag over any text on screen — offline Windows OCR straight to clipboard",
            ShellCmd::StartOcr,
            None,
            false,
        ),
        cmd(
            "Toggle Floating Drop Shelf (Win+Shift+D)",
            "Park files, screenshots & text from anywhere, then drag all out or ZIP",
            ShellCmd::ToggleDropShelf,
            None,
            false,
        ),
        cmd(
            "Toggle Active Window Always-On-Top (Win+Ctrl+T)",
            "Pin or unpin the currently focused window above all other windows",
            ShellCmd::ToggleStayOnTop,
            None,
            false,
        ),
        cmd(
            "Screen Color Picker",
            "Magnified live eyedropper — click any pixel to copy #hex",
            ShellCmd::StartColorPicker,
            None,
            false,
        ),
        cmd(
            "Auto-Hide Bar (Hover Edge, Full-Space Apps)",
            "Remove the bar strip so apps take 100% full space; hover the bottom/top edge to summon",
            ShellCmd::ToggleModule(ModuleKey::AutoHideBar),
            Some("Toggled Auto-Hide Bar"),
            false,
        ),
        cmd(
            "Restore Windows Taskbar",
            "Immediately show the standard Windows taskbar and disable replacement",
            ShellCmd::RestoreTaskbar,
            Some("Windows taskbar restored"),
            false,
        ),
        cmd(
            "Start Focus Timer (25 min)",
            "Starts a 25-minute focus session with Do Not Disturb in the pill",
            ShellCmd::StartTimer { secs: 25 * 60, focus: true },
            Some("Focus timer started (25m)"),
            false,
        ),
        panel("Open Visual Shell Settings", "Configure bar, appearance, glass, modules & feeds", PanelTarget::SettingsModules),
        panel("Open Desktop Widgets Settings", "Toggle Clock, Now Playing, System Vitals & AI desktop cards", PanelTarget::SettingsWidgets),
        panel("Open AI Quick Chat Widget (AGY · Claude · Codex)", "Prompt box to start or continue Antigravity, Claude Code & Codex chats", PanelTarget::AiChat),
        panel("Open Rust Companion Suite Hub", "Install or manage Arke, Argus & FrameRust", PanelTarget::SettingsSuite),
        panel("Open Floating Drop Shelf", "Glass staging shelf for multi-folder drag-and-drop & ZIP", PanelTarget::Shelf),
        panel("Open Quick Settings (Win+A)", "Wi-Fi, Bluetooth, audio mixer, brightness & tray", PanelTarget::Quick),
        panel("Open Home Panel", "Media, timers, stash, to-dos, calendar & notifications", PanelTarget::Home),
        panel("Open Rich Clipboard (Win+V)", "Visual grid of copied images, colors, files & text", PanelTarget::Clips),
        panel("Open AI Limits & Muse Panel", "Visual rings for Claude, Codex, T3 & Muse :11437", PanelTarget::AiLimits),
        panel("Open Wallpaper Picker", "Browse & switch desktop wallpapers with adaptive glass", PanelTarget::Wallpaper),
        panel("Open Screen Time", "Daily & weekly app usage chart", PanelTarget::ScreenTime),
        panel("Open Weather", "Current conditions, hourly & 5-day forecast", PanelTarget::Weather),
    ]
}

/// `shell` / `bar` / `modules` mode: live ON/OFF control center for every module.
pub fn shell_entries(q: &str, snap: &ShellSnapshot) -> Vec<Entry> {
    let ql = q.to_lowercase();
    let mut out = Vec::new();
    for &key in ModuleKey::ALL {
        let on = snap.module_enabled(key);
        let badge = if on { "[ON] " } else { "[OFF] " };
        let label = format!("{badge}{}", key.label());
        if !ql.is_empty()
            && !key.label().to_lowercase().contains(&ql)
            && !key.description().to_lowercase().contains(&ql)
            && !(ql == "on" && on)
            && !(ql == "off" && !on)
        {
            continue;
        }
        out.push(Entry {
            label: label.into(),
            detail: key.description().into(),
            target: Target::ShellModule { key, enabled: on },
        });
    }
    if ql.is_empty() || "visual settings".contains(&ql) {
        out.push(Entry {
            label: "Open Visual Shell Settings".into(),
            detail: "Full Smooth Settings window (Appearance, Glass, Islands, Feeds)".into(),
            target: Target::ShellPanel(PanelTarget::SettingsModules),
        });
    }
    if ql.is_empty() || "restore taskbar".contains(&ql) {
        out.push(Entry {
            label: "Restore Windows Taskbar Now".into(),
            detail: "Turn off taskbar replacement and restore Explorer's taskbar immediately".into(),
            target: Target::ShellCmd {
                cmd: ShellCmd::RestoreTaskbar,
                toast_msg: Some("Windows taskbar restored".into()),
                keep_open: true,
            },
        });
    }
    out
}

/// `vol` / `audio` mode: direct volume setting (`vol 65`), mute, output device switcher & per-app mixer.
pub fn vol_entries(q: &str, snap: &ShellSnapshot) -> Vec<Entry> {
    let mut out = Vec::new();
    let pct = (snap.sound.volume * 100.0).round() as i32;
    let trimmed = q.trim();
    if let Ok(target_pct) = trimmed.trim_end_matches('%').parse::<i32>() {
        let clamped = target_pct.clamp(0, 100);
        out.push(Entry {
            label: format!("Set Master Volume to {clamped}%").into(),
            detail: format!("Current: {pct}%{}", if snap.sound.muted { " (Muted)" } else { "" }).into(),
            target: Target::ShellCmd {
                cmd: ShellCmd::SetVolume(clamped as f32 / 100.0),
                toast_msg: Some(format!("Volume set to {clamped}%")),
                keep_open: false,
            },
        });
    }
    out.push(Entry {
        label: if snap.sound.muted {
            format!("Unmute Master Audio ({pct}%)")
        } else {
            format!("Mute Master Audio ({pct}%)")
        }
        .into(),
        detail: "Toggle system mute".into(),
        target: Target::ShellCmd {
            cmd: ShellCmd::ToggleMute,
            toast_msg: Some(if snap.sound.muted { "Unmuted" } else { "Muted" }.into()),
            keep_open: true,
        },
    });
    for (label, delta) in [("Volume +10%", 10), ("Volume -10%", -10)] {
        let next = (pct + delta).clamp(0, 100);
        out.push(Entry {
            label: format!("{label} → {next}%").into(),
            detail: "Adjust master volume".into(),
            target: Target::ShellCmd {
                cmd: ShellCmd::StepVolume(delta),
                toast_msg: Some(format!("Volume {next}%")),
                keep_open: true,
            },
        });
    }
    let ql = trimmed.to_lowercase();
    for dev in &snap.sound.devices {
        if !ql.is_empty() && !dev.name.to_lowercase().contains(&ql) && trimmed.parse::<i32>().is_err() {
            continue;
        }
        let active = dev.id == snap.sound.device;
        out.push(Entry {
            label: format!("{}{}", if active { "● " } else { "" }, dev.name).into(),
            detail: if active {
                "Active audio output".into()
            } else {
                "Switch default audio output".into()
            },
            target: Target::ShellCmd {
                cmd: ShellCmd::SetAudioDevice(dev.id.clone()),
                toast_msg: Some(format!("Output: {}", dev.name)),
                keep_open: true,
            },
        });
    }
    for sess in &snap.sound.sessions {
        let name = if sess.exe.is_empty() {
            "System Sounds".to_string()
        } else {
            std::path::Path::new(&sess.exe)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| sess.exe.clone())
        };
        if !ql.is_empty() && !name.to_lowercase().contains(&ql) && trimmed.parse::<i32>().is_err() {
            continue;
        }
        let spct = (sess.volume * 100.0).round() as i32;
        if let Ok(target_pct) = trimmed.trim_end_matches('%').parse::<i32>() {
            let clamped = target_pct.clamp(0, 100);
            out.push(Entry {
                label: format!("Set {name} to {clamped}%").into(),
                detail: format!("App volume (currently {spct}%)").into(),
                target: Target::ShellCmd {
                    cmd: ShellCmd::SetSessionVolume(sess.exe.clone(), clamped as f32 / 100.0),
                    toast_msg: Some(format!("{name}: {clamped}%")),
                    keep_open: true,
                },
            });
        } else {
            out.push(Entry {
                label: format!(
                    "{} {name} ({spct}%)",
                    if sess.muted { "[Muted]" } else if sess.playing { "▶" } else { "•" }
                )
                .into(),
                detail: if sess.muted {
                    "Enter unmutes app · type 'vol 50' to set level".into()
                } else {
                    "Enter mutes app · type 'vol 50' to set level".into()
                },
                target: Target::ShellCmd {
                    cmd: ShellCmd::SetSessionMute(sess.exe.clone(), !sess.muted),
                    toast_msg: Some(format!("{}: {}", name, if sess.muted { "Unmuted" } else { "Muted" })),
                    keep_open: true,
                },
            });
        }
    }
    out.push(Entry {
        label: "Open Visual Audio Mixer".into(),
        detail: "Interactive sliders for all apps and output devices".into(),
        target: Target::ShellPanel(PanelTarget::QuickSound),
    });
    out
}

/// `quick` / `bright` mode: DDC/CI monitor brightness, power mode, Wi-Fi, Bluetooth & Quick Settings.
pub fn quick_entries(q: &str, snap: &ShellSnapshot) -> Vec<Entry> {
    let mut out = Vec::new();
    let trimmed = q.trim();
    let screen_name = |idx: usize, total: usize| {
        if total <= 1 {
            "Display".to_string()
        } else {
            format!("Display {}", idx + 1)
        }
    };
    let screen_count = snap.screens.len();
    if let Ok(pct) = trimmed.trim_end_matches('%').parse::<i32>() {
        let clamped = pct.clamp(0, 100);
        let level = clamped as f32 / 100.0;
        for (idx, scr) in snap.screens.iter().enumerate() {
            let name = screen_name(idx, screen_count);
            out.push(Entry {
                label: format!("Set {name} Brightness to {clamped}%").into(),
                detail: format!("Current: {}%", (scr.level * 100.0).round() as i32).into(),
                target: Target::ShellCmd {
                    cmd: ShellCmd::SetBrightness(scr.monitor, level),
                    toast_msg: Some(format!("{name}: {clamped}%")),
                    keep_open: false,
                },
            });
        }
    }
    for (idx, scr) in snap.screens.iter().enumerate() {
        let name = screen_name(idx, screen_count);
        let cur = (scr.level * 100.0).round() as i32;
        for (tag, target) in [("+15%", (cur + 15).clamp(0, 100)), ("-15%", (cur - 15).clamp(0, 100))] {
            out.push(Entry {
                label: format!("{name} Brightness {tag} → {target}%").into(),
                detail: format!("DDC/CI monitor control (current {cur}%)").into(),
                target: Target::ShellCmd {
                    cmd: ShellCmd::SetBrightness(scr.monitor, target as f32 / 100.0),
                    toast_msg: Some(format!("{name}: {target}%")),
                    keep_open: true,
                },
            });
        }
    }
    if let Some(wifi) = snap.net.wifi {
        out.push(Entry {
            label: format!("Wi-Fi: {} (toggle)", if wifi { "ON" } else { "OFF" }).into(),
            detail: if snap.net.name.is_empty() {
                "Toggle Wi-Fi radio".into()
            } else {
                format!("Connected to {}", snap.net.name).into()
            },
            target: Target::ShellCmd {
                cmd: ShellCmd::ToggleWifi(!wifi),
                toast_msg: Some(if wifi { "Wi-Fi turned OFF" } else { "Wi-Fi turned ON" }.into()),
                keep_open: true,
            },
        });
    }
    if let Some(bt) = snap.net.bluetooth {
        out.push(Entry {
            label: format!("Bluetooth: {} (toggle)", if bt { "ON" } else { "OFF" }).into(),
            detail: "Toggle Bluetooth radio".into(),
            target: Target::ShellCmd {
                cmd: ShellCmd::ToggleBluetooth(!bt),
                toast_msg: Some(if bt { "Bluetooth turned OFF" } else { "Bluetooth turned ON" }.into()),
                keep_open: true,
            },
        });
    }
    for (mode, name) in [
        (PowerMode::Efficiency, "Power Mode: Best Power Efficiency"),
        (PowerMode::Balanced, "Power Mode: Balanced"),
        (PowerMode::Performance, "Power Mode: Best Performance"),
    ] {
        let active = snap.mode == Some(mode);
        out.push(Entry {
            label: format!("{}{name}", if active { "● " } else { "" }).into(),
            detail: if active { "Active Windows power mode" } else { "Switch Windows power mode" }.into(),
            target: Target::ShellCmd {
                cmd: ShellCmd::SetPowerMode(mode),
                toast_msg: Some(name.into()),
                keep_open: true,
            },
        });
    }
    out.push(Entry {
        label: "Open Visual Quick Settings (Win+A)".into(),
        detail: "Full Quick Settings panel with sliders, Wi-Fi list & tray icons".into(),
        target: Target::ShellPanel(PanelTarget::Quick),
    });
    out.push(Entry {
        label: "Screen Color Picker".into(),
        detail: "Live pixel eyedropper — copies #hex to clipboard & stash".into(),
        target: Target::ShellCmd {
            cmd: ShellCmd::StartColorPicker,
            toast_msg: None,
            keep_open: false,
        },
    });
    let ql = trimmed.to_lowercase();
    if !ql.is_empty() && trimmed.trim_end_matches('%').parse::<i32>().is_err() {
        out.retain(|e| e.label.to_lowercase().contains(&ql) || e.detail.to_lowercase().contains(&ql));
    }
    out
}

/// `pick` / `color` mode: screen color picker + recent hex colors from Stash.
pub fn pick_entries(snap: &ShellSnapshot) -> Vec<Entry> {
    let mut out = vec![Entry {
        label: "Start Screen Color Picker".into(),
        detail: "Live magnified pixel eyedropper — click to copy #rrggbb".into(),
        target: Target::ShellCmd {
            cmd: ShellCmd::StartColorPicker,
            toast_msg: None,
            keep_open: false,
        },
    }];
    for item in snap.stash.iter().filter(|i| i.color().is_some()).take(15) {
        let hex = item.line();
        out.push(Entry {
            label: format!("Color {hex}").into(),
            detail: "Enter pastes · Ctrl+Enter copies".into(),
            target: Target::StashItem(item.clone()),
        });
    }
    out
}

/// `usage` / `ai` / `muse` mode: live Pyroclast / Muse Glimmer `:11437` telemetry + AI account quotas.
pub fn usage_entries(snap: &ShellSnapshot) -> Vec<Entry> {
    let mut out = Vec::new();
    let m = &snap.muse;
    let mut parts = Vec::new();
    if m.game_mode {
        parts.push("Game Mode active (GPU reserved)".into());
    } else if !m.online {
        parts.push("Offline — start your local AI server".into());
    } else {
        if !m.backend.is_empty() {
            parts.push(if m.mode.is_empty() { m.backend.clone() } else { format!("{} · {}", m.backend, m.mode) });
        }
        if m.tok_per_sec > 0.5 {
            parts.push(format!("{:.1} tok/s", m.tok_per_sec));
        }
        if let Some(kv) = m.kv_cache_hit_pct {
            parts.push(format!("KV hit {:.0}%", kv));
        }
        if m.total_requests > 0 {
            parts.push(format!("{} req", m.total_requests));
        }
        if m.tool_calls > 0 {
            parts.push(format!("{} tool calls", m.tool_calls));
        }
        if parts.is_empty() {
            parts.push("Online & ready".into());
        }
    }
    let ui_url = format!("{}/ui", snap.modules.muse_url.trim_end_matches('/'));
    out.push(Entry {
        label: format!("{} ({})", m.short_label(), if m.model.is_empty() { "unknown model" } else { &m.model }).into(),
        detail: parts.join(" · ").into(),
        target: Target::OpenUrl(ui_url),
    });
    let now = smooth_platform::util::now();
    for plan in &snap.accounts {
        let mut details = Vec::new();
        for w in &plan.windows {
            let cur = w.current(now);
            let left = (100.0 - cur.used).clamp(0.0, 100.0);
            let name = if !cur.label.is_empty() {
                cur.label.as_str()
            } else if cur.length <= 86400 {
                "5h"
            } else {
                "Week"
            };
            details.push(format!("{name}: {left:.0}% left"));
        }
        out.push(Entry {
            label: format!("{} ({})", plan.name, plan.maker).into(),
            detail: details.join(" · ").into(),
            target: Target::ShellPanel(PanelTarget::AiLimits),
        });
    }
    out.push(Entry {
        label: "Open Visual AI Limits & Muse Panel".into(),
        detail: "Detailed pace bars, reset timers & Muse telemetry card".into(),
        target: Target::ShellPanel(PanelTarget::AiLimits),
    });
    out.push(Entry {
        label: "Configure AI Quota Sources".into(),
        detail: "Connect Claude Code status line, Codex, T3 Code or JSON feeds".into(),
        target: Target::ShellPanel(PanelTarget::SettingsAi),
    });
    out
}

/// `timer` / `focus` mode: live countdown controls + natural duration start (`timer 10m`, `focus 25m`).
pub fn timer_entries(full_lower: &str, q: &str, snap: &ShellSnapshot) -> Vec<Entry> {
    let mut out = Vec::new();
    let is_focus = full_lower.starts_with("focus") || full_lower.starts_with("pomodoro");
    if let Some(t) = &snap.timer {
        let m = t.left_secs / 60;
        let s = t.left_secs % 60;
        let kind = if t.focus { "Focus" } else { "Timer" };
        out.push(Entry {
            label: format!(
                "{} {kind} ({m:02}:{s:02} left)",
                if t.paused { "Resume" } else { "Pause" }
            )
            .into(),
            detail: if t.paused { "Currently paused" } else { "Running in Dynamic Island pill" }.into(),
            target: Target::ShellCmd {
                cmd: ShellCmd::TimerPause,
                toast_msg: Some(if t.paused { "Timer resumed" } else { "Timer paused" }.into()),
                keep_open: true,
            },
        });
        out.push(Entry {
            label: format!("Stop {kind}").into(),
            detail: "Cancel active timer".into(),
            target: Target::ShellCmd {
                cmd: ShellCmd::TimerStop,
                toast_msg: Some("Timer stopped".into()),
                keep_open: true,
            },
        });
    }
    if !q.is_empty()
        && let Some(secs) = smooth_shell::quickadd::duration(q) {
            let mins = secs / 60;
            let rem = secs % 60;
            let nice = if mins > 0 && rem > 0 {
                format!("{mins}m {rem}s")
            } else if mins > 0 {
                format!("{mins}m")
            } else {
                format!("{rem}s")
            };
            out.push(Entry {
                label: format!("Start {} ({nice})", if is_focus { "Focus Session" } else { "Timer" }).into(),
                detail: if is_focus {
                    "Runs in pill with Do Not Disturb active".into()
                } else {
                    "Runs countdown in the Dynamic Island pill".into()
                },
                target: Target::ShellCmd {
                    cmd: ShellCmd::StartTimer { secs, focus: is_focus },
                    toast_msg: Some(format!("Started {nice} {}", if is_focus { "focus" } else { "timer" })),
                    keep_open: false,
                },
            });
        }
    for (label, secs, focus) in [
        ("Start 5m Timer", 5 * 60, false),
        ("Start 10m Timer", 10 * 60, false),
        ("Start 25m Focus Session", 25 * 60, true),
        ("Start 45m Focus Session", 45 * 60, true),
    ] {
        out.push(Entry {
            label: label.into(),
            detail: if focus { "Focus + Do Not Disturb" } else { "Countdown in pill" }.into(),
            target: Target::ShellCmd {
                cmd: ShellCmd::StartTimer { secs, focus },
                toast_msg: Some(label.into()),
                keep_open: false,
            },
        });
    }
    out
}

/// `todo` / `agenda` mode: natural-language quick-add + check/uncheck To-Dos + upcoming calendar events.
pub fn todo_entries(q: &str, snap: &ShellSnapshot) -> Vec<Entry> {
    let mut out = Vec::new();
    let trimmed = q.trim();
    if !trimmed.is_empty() {
        out.push(Entry {
            label: format!("Add: {trimmed}").into(),
            detail: "Natural-language quick-add (time creates calendar event, else to-do)".into(),
            target: Target::ShellCmd {
                cmd: ShellCmd::QuickAdd(trimmed.to_string()),
                toast_msg: Some(format!("Added: {trimmed}")),
                keep_open: true,
            },
        });
    }
    let ql = trimmed.to_lowercase();
    for (i, t) in snap.todos.iter().enumerate() {
        if !ql.is_empty() && !t.text.to_lowercase().contains(&ql) {
            continue;
        }
        let mark = if t.done { "[x] " } else { "[ ] " };
        out.push(Entry {
            label: format!("{mark}{}", t.text).into(),
            detail: if t.done {
                "Done · Enter marks undone".into()
            } else {
                "Enter marks done".into()
            },
            target: Target::ShellCmd {
                cmd: ShellCmd::TodoToggle(i),
                toast_msg: Some(if t.done { "Marked undone" } else { "Completed!" }.into()),
                keep_open: true,
            },
        });
    }
    for (i, ev) in snap.own_events.iter().enumerate() {
        if !ql.is_empty() && !ev.title.to_lowercase().contains(&ql) {
            continue;
        }
        out.push(Entry {
            label: format!("Event: {}", ev.title).into(),
            detail: "Custom agenda event · Enter opens Home calendar".into(),
            target: Target::ShellPanel(PanelTarget::Home),
        });
        let _ = i;
    }
    for ev in snap.ics_events.iter().take(6) {
        if !ql.is_empty() && !ev.title.to_lowercase().contains(&ql) {
            continue;
        }
        out.push(Entry {
            label: format!("Calendar: {}", ev.title).into(),
            detail: if ev.place.is_empty() { "Subscribed .ics calendar".into() } else { ev.place.clone().into() },
            target: Target::ShellPanel(PanelTarget::Home),
        });
    }
    out
}

/// `otp` / `code` mode: active notification 2FA code + historical codes from Stash.
pub fn otp_entries(snap: &ShellSnapshot) -> Vec<Entry> {
    let mut out = Vec::new();
    if let Some((digits, from)) = &snap.active_code {
        out.push(Entry {
            label: format!("{digits}  ({from})").into(),
            detail: "Live 2FA code · Enter pastes".into(),
            target: Target::Paste(digits.clone()),
        });
    }
    for item in snap.stash.iter() {
        if let StashKind::Code { code, from } = &item.kind {
            if snap.active_code.as_ref().is_some_and(|(d, _)| d == code) {
                continue;
            }
            out.push(Entry {
                label: format!("{code}  ({from})").into(),
                detail: "Captured 2FA code · Enter pastes · Ctrl+Enter copies".into(),
                target: Target::StashItem(item.clone()),
            });
        }
    }
    if out.is_empty() {
        out.push(Entry {
            label: "No recent 2FA / OTP login codes".into(),
            detail: "Codes from Windows notifications appear automatically in the pill & here".into(),
            target: Target::ShellPanel(PanelTarget::Home),
        });
    }
    out
}

/// `media` / `now` mode: GSMTC live track info + controls.
pub fn media_entries(snap: &ShellSnapshot) -> Vec<Entry> {
    let mut out = Vec::new();
    if let Some(t) = &snap.track {
        let state = if t.playing { "Playing" } else { "Paused" };
        let cur = format!("{}:{:02}", t.position as u64 / 60, t.position as u64 % 60);
        let dur = if t.duration > 0.0 {
            format!(" / {}:{:02}", t.duration as u64 / 60, t.duration as u64 % 60)
        } else {
            String::new()
        };
        let sub = if let Some(lyric) = &snap.lyrics_line {
            format!("♪ {lyric} · {cur}{dur}")
        } else if t.artist.is_empty() {
            format!("{state} · {cur}{dur}")
        } else {
            format!("{} · {state} · {cur}{dur}", t.artist)
        };
        out.push(Entry {
            label: format!("{} {}", if t.playing { "⏸ Pause:" } else { "▶ Play:" }, t.title).into(),
            detail: sub.into(),
            target: Target::ShellCmd {
                cmd: ShellCmd::MediaToggle,
                toast_msg: Some(if t.playing { "Paused" } else { "Playing" }.into()),
                keep_open: true,
            },
        });
        if t.can_next {
            out.push(Entry {
                label: "Next Track".into(),
                detail: "Skip forward via GSMTC".into(),
                target: Target::ShellCmd {
                    cmd: ShellCmd::MediaNext,
                    toast_msg: Some("Next track".into()),
                    keep_open: true,
                },
            });
        }
        if t.can_prev {
            out.push(Entry {
                label: "Previous Track".into(),
                detail: "Skip backward via GSMTC".into(),
                target: Target::ShellCmd {
                    cmd: ShellCmd::MediaPrev,
                    toast_msg: Some("Previous track".into()),
                    keep_open: true,
                },
            });
        }
        if t.sources > 1 {
            out.push(Entry {
                label: format!("Switch Media Player ({} active)", t.sources).into(),
                detail: "Cycle GSMTC media session".into(),
                target: Target::ShellCmd {
                    cmd: ShellCmd::MediaOther,
                    toast_msg: Some("Switched player".into()),
                    keep_open: true,
                },
            });
        }
    } else {
        out.push(Entry {
            label: "Play / Pause Media".into(),
            detail: "No active GSMTC track detected".into(),
            target: Target::ShellCmd {
                cmd: ShellCmd::MediaToggle,
                toast_msg: None,
                keep_open: false,
            },
        });
    }
    out.push(Entry {
        label: "Open Home Panel (Waveform & Seek)".into(),
        detail: "Album art, live spectrum & timeline scrubber".into(),
        target: Target::ShellPanel(PanelTarget::Home),
    });
    out
}

/// `suite` / `bundle` / `companions` mode: live Rust Companion Suite (Core Trio) hub & 1-click official installers.
pub fn suite_entries(q: &str) -> Vec<Entry> {
    let ql = q.trim().to_lowercase();
    let statuses = smooth_shell::suite_status_all();
    let missing_count = statuses.iter().filter(|s| !s.installed).count();
    let mut out = Vec::new();
    if missing_count > 1 && (ql.is_empty() || "install all missing".contains(&ql)) {
        out.push(Entry {
            label: format!("Install All Missing Rust Companions ({missing_count})").into(),
            detail: "Downloads & launches official GitHub Release installers one by one".into(),
            target: Target::SuiteInstallAll,
        });
    }
    for comp in smooth_shell::SUITE_CORE {
        let st = statuses.iter().find(|s| s.id == comp.id);
        let installed = st.is_some_and(|s| s.installed);
        let exe = st.and_then(|s| s.exe.clone());
        if !ql.is_empty()
            && !comp.name.to_lowercase().contains(&ql)
            && !comp.tagline.to_lowercase().contains(&ql)
            && !comp.unlocks.to_lowercase().contains(&ql)
        {
            continue;
        }
        let badge = if installed { "[Installed] " } else { "[Get] " };
        let detail = if installed {
            format!("{} · Enter launches · Ctrl+Enter GitHub", comp.tagline)
        } else {
            format!("{} · Enter installs latest release from {}", comp.tagline, comp.repo)
        };
        out.push(Entry {
            label: format!("{badge}{}", comp.name).into(),
            detail: detail.into(),
            target: Target::SuiteApp { id: comp.id.to_string(), installed, exe },
        });
    }
    if ql.is_empty() || "visual settings".contains(&ql) {
        out.push(Entry {
            label: "Open Visual Rust Suite Hub".into(),
            detail: "Manage Arke, Argus & FrameRust in Arklight Settings".into(),
            target: Target::ShellPanel(PanelTarget::SettingsSuite),
        });
    }
    out
}

/// `shelf` / `drop` mode: open, inspect, or clear the Floating Drop Shelf.
pub fn shelf_entries(snap: &ShellSnapshot) -> Vec<Entry> {
    let count = snap.shelf_count;
    let mut out = vec![Entry {
        label: if count > 0 {
            format!("Open Floating Drop Shelf ({count} staged)")
        } else {
            "Open Floating Drop Shelf".to_string()
        }
        .into(),
        detail: "Win+Shift+D · Drag files onto the Dynamic Island Pill to stage & batch-drop or ZIP".into(),
        target: Target::ShellPanel(PanelTarget::Shelf),
    }];
    if count > 0 {
        out.push(Entry {
            label: format!("Clear Drop Shelf ({count} items)").into(),
            detail: "Remove all staged items from the Drop Shelf".into(),
            target: Target::ShellCmd {
                cmd: ShellCmd::ShelfClear,
                toast_msg: Some("Cleared Drop Shelf".into()),
                keep_open: true,
            },
        });
    }
    out
}

/// `ocr` mode: launch offline Windows OCR region capture immediately.
pub fn ocr_entries() -> Vec<Entry> {
    vec![
        Entry {
            label: "Extract Text from Screen (Offline OCR)".into(),
            detail: "Win+Shift+T · Drag over any text on screen to copy via Windows OCR".into(),
            target: Target::ShellCmd {
                cmd: ShellCmd::StartOcr,
                toast_msg: None,
                keep_open: false,
            },
        },
        Entry {
            label: "Take Screenshot (Snipper with OCR, Pin & Beautify)".into(),
            detail: "PrintScreen · Press T in snipper for OCR, M for Mockup Frame, Ctrl+P to Pin".into(),
            target: Target::ShellCmd {
                cmd: ShellCmd::StartSnip,
                toast_msg: None,
                keep_open: false,
            },
        },
    ]
}

/// `chat` / `aichat` mode: start a fresh or continued chat with Antigravity (AGY), Claude Code, or Codex.
pub fn chat_entries(q: &str, snap: &ShellSnapshot) -> Vec<Entry> {
    let prompt = q.trim();
    let mut out = Vec::new();
    let shown = |id: &str| snap.chat_agents.iter().any(|a| a.id() == id);
    for (id, name, desc) in [
        ("antigravity", "Antigravity (AGY)", "Google Antigravity interactive CLI"),
        ("claude", "Claude Code", "Anthropic Claude Code interactive CLI"),
        ("codex", "Codex", "OpenAI Codex interactive CLI"),
    ] {
        if !shown(id) {
            continue;
        }
        let label = if prompt.is_empty() {
            format!("New {name} Chat")
        } else {
            format!("Ask {name}: {prompt}")
        };
        out.push(Entry {
            label: label.into(),
            detail: format!("{desc} · opens in Windows Terminal (active Arke folder)").into(),
            target: Target::ShellCmd {
                cmd: ShellCmd::StartAiChat {
                    provider: id.into(),
                    prompt: (!prompt.is_empty()).then(|| prompt.to_string()),
                    resume: false,
                },
                toast_msg: None,
                keep_open: false,
            },
        });
    }
    if prompt.is_empty() {
        for (id, name) in [("antigravity", "Antigravity (AGY)"), ("claude", "Claude Code"), ("codex", "Codex")] {
            if !shown(id) {
                continue;
            }
            out.push(Entry {
                label: format!("Continue Last {name} Chat").into(),
                detail: "Resumes the most recent CLI conversation".into(),
                target: Target::ShellCmd {
                    cmd: ShellCmd::StartAiChat { provider: id.into(), prompt: None, resume: true },
                    toast_msg: None,
                    keep_open: false,
                },
            });
        }
        out.push(Entry {
            label: "Open AI Quick Chat Widget".into(),
            detail: "Floating glass quick-chat prompt for AGY, Claude Code & Codex".into(),
            target: Target::ShellPanel(PanelTarget::AiChat),
        });
    }
    out
}

/// `pad` / `textpad` mode: open recent clipboard text or typed text in the Floating Clipboard Text Pad.
pub fn pad_entries(q: &str, snap: &ShellSnapshot) -> Vec<Entry> {
    let trimmed = q.trim();
    let mut out = Vec::new();
    if !trimmed.is_empty() {
        out.push(Entry {
            label: format!("Open Floating Pad with: {}", one_line(trimmed)).into(),
            detail: "Edit, trim, format JSON, dedupe, sort, redact & paste back".into(),
            target: Target::ShellCmd {
                cmd: ShellCmd::OpenTextPad(Some(trimmed.to_string())),
                toast_msg: None,
                keep_open: false,
            },
        });
    }
    for item in snap.stash.iter() {
        if let StashKind::Text(ref t) = item.kind
            && (trimmed.is_empty() || t.to_lowercase().contains(&trimmed.to_lowercase()))
        {
            out.push(Entry {
                label: format!("Edit in Floating Pad: {}", one_line(t)).into(),
                detail: "Updates Stash & clipboard · Ctrl+Enter pastes back".into(),
                target: Target::ShellCmd {
                    cmd: ShellCmd::EditStashText(item.id),
                    toast_msg: None,
                    keep_open: false,
                },
            });
            if out.len() >= 8 {
                break;
            }
        }
    }
    out.push(Entry {
        label: "Open Blank Floating Text Pad".into(),
        detail: "Always-on-top scratch editor with 1-click Trim, 1-Line, JSON, Dedupe & Redact".into(),
        target: Target::ShellCmd {
            cmd: ShellCmd::OpenTextPad(None),
            toast_msg: None,
            keep_open: false,
        },
    });
    out
}

/// `rec` / `record` mode: start or stop the Region MP4 / GIF Screen Recorder.
pub fn rec_entries(snap: &ShellSnapshot) -> Vec<Entry> {
    let mut out = Vec::new();
    if snap.recording {
        out.push(Entry {
            label: "Stop Active Screen Recording".into(),
            detail: "Saves to Pictures\\Screenshots, copies file & flies into the Dynamic Island Pill".into(),
            target: Target::ShellCmd {
                cmd: ShellCmd::StopRecord,
                toast_msg: Some("Stopping recording…".into()),
                keep_open: false,
            },
        });
    }
    out.push(Entry {
        label: "Record Region or Window (MP4 / Auto · Win+Shift+R)".into(),
        detail: "Uses crisp 24 FPS H.264 MP4 when ffmpeg is installed, else built-in GIF".into(),
        target: Target::ShellCmd {
            cmd: ShellCmd::StartRecord(smooth_shell::RecordFormat::Auto),
            toast_msg: None,
            keep_open: false,
        },
    });
    out.push(Entry {
        label: "Record Region as Animated GIF".into(),
        detail: "Pure-Rust looping GIF — ideal for instant sharing on Discord, GitHub & Slack".into(),
        target: Target::ShellCmd {
            cmd: ShellCmd::StartRecord(smooth_shell::RecordFormat::Gif),
            toast_msg: None,
            keep_open: false,
        },
    });
    out.push(Entry {
        label: "Record Region as MP4 Video (ffmpeg)".into(),
        detail: "24 FPS H.264 MP4 (falls back cleanly to GIF if ffmpeg is not installed)".into(),
        target: Target::ShellCmd {
            cmd: ShellCmd::StartRecord(smooth_shell::RecordFormat::Mp4),
            toast_msg: None,
            keep_open: false,
        },
    });
    out.push(Entry {
        label: "Open Liquid Glass Snipper (PrintScreen)".into(),
        detail: "Click the red camera button on the toolbar to record any selected region".into(),
        target: Target::ShellCmd {
            cmd: ShellCmd::StartSnip,
            toast_msg: None,
            keep_open: false,
        },
    });
    out
}

/// `widgets` mode: 1-click ON/OFF toggles for draggable Liquid Glass Desktop Widgets.
pub fn widgets_entries(q: &str, snap: &ShellSnapshot) -> Vec<Entry> {
    let ql = q.trim().to_lowercase();
    let keys = [
        ModuleKey::WidgetClock,
        ModuleKey::WidgetMedia,
        ModuleKey::WidgetVitals,
        ModuleKey::WidgetAi,
        ModuleKey::WidgetsOnTop,
    ];
    let mut out = Vec::new();
    for key in keys {
        let on = snap.module_enabled(key);
        let badge = if on { "[ON] " } else { "[OFF] " };
        if !ql.is_empty()
            && !key.label().to_lowercase().contains(&ql)
            && !key.description().to_lowercase().contains(&ql)
        {
            continue;
        }
        out.push(Entry {
            label: format!("{badge}{}", key.label()).into(),
            detail: key.description().into(),
            target: Target::ShellModule { key, enabled: on },
        });
    }
    out.push(Entry {
        label: "Open Visual Desktop Widgets Settings".into(),
        detail: "Toggle widgets, pin-on-top & reset saved positions".into(),
        target: Target::ShellPanel(PanelTarget::SettingsWidgets),
    });
    out
}

/// Unified `clip` mode backed by Smooth's rich `Stash` (images, hex colors, files, links, 2FA, text).
pub fn stash_entries(rest: &str, snap: &ShellSnapshot) -> Vec<Entry> {
    let words: Vec<String> = rest.split_whitespace().map(|w| w.to_lowercase()).collect();
    let mut items: Vec<&StashItem> = snap
        .stash
        .iter()
        .filter(|i| {
            if words.is_empty() {
                return true;
            }
            let hay = stash_search_text(i);
            words.iter().all(|w| hay.contains(w.as_str()))
        })
        .collect();
    items.sort_by_key(|i| !i.pinned);
    items
        .into_iter()
        .take(60)
        .map(|i| {
            let (label, detail) = stash_display(i);
            Entry { label: label.into(), detail: detail.into(), target: Target::StashItem(i.clone()) }
        })
        .collect()
}

fn stash_search_text(item: &StashItem) -> String {
    let mut s = match &item.kind {
        StashKind::Text(t) => t.chars().take(4000).collect::<String>(),
        StashKind::Files(f) => format!("files {}", f.join(" ")),
        StashKind::Image(p) => format!("image picture {} {}", if item.shot() { "screenshot" } else { "" }, p),
        StashKind::Code { code, from } => format!("code otp 2fa {code} {from}"),
    };
    if item.color().is_some() {
        s.push_str(" color hex");
    }
    if item.link().is_some() {
        s.push_str(" link url");
    }
    s.to_lowercase()
}

fn stash_display(item: &StashItem) -> (String, String) {
    let pin = if item.pinned { "Pinned · " } else { "" };
    match &item.kind {
        StashKind::Text(t) => {
            if item.color().is_some() {
                (t.trim().to_string(), format!("{pin}Color swatch · Enter pastes"))
            } else if item.link().is_some() {
                (one_line(t), format!("{pin}Link · Enter pastes · Ctrl+K opens"))
            } else {
                (one_line(t), format!("{pin}Enter pastes · Ctrl+K Floating Pad & transforms"))
            }
        }
        StashKind::Code { code, from } => (format!("{code} ({from})"), format!("{pin}2FA Code · Enter pastes")),
        StashKind::Image(path) => {
            let name = std::path::Path::new(path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Image".into());
            let dims = item
                .picture
                .map(|p| format!("{}×{} · ", p.w, p.h))
                .unwrap_or_default();
            let what = if item.shot() { "Screenshot" } else { "Image" };
            (name, format!("{pin}{what} · {dims}Enter pastes · Ctrl+K markup"))
        }
        StashKind::Files(files) => {
            let first = files
                .first()
                .and_then(|p| std::path::Path::new(p).file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Files".into());
            let label = if files.len() > 1 {
                format!("{first} (+{} more)", files.len() - 1)
            } else {
                first
            };
            (label, format!("{pin}{} file(s) · Enter pastes", files.len()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_mode_leaves_out_hidden_agents() {
        let labels = |q: &str, snap: &ShellSnapshot| chat_entries(q, snap).iter().map(|e| e.label.to_string()).collect::<Vec<_>>();
        let mut snap = ShellSnapshot::default();
        assert_eq!(labels("hi", &snap).len(), 3);
        snap.chat_agents.retain(|a| a.id() == "claude");
        assert_eq!(labels("hi", &snap), ["Ask Claude Code: hi"]);
        assert_eq!(labels("", &snap), ["New Claude Code Chat", "Continue Last Claude Code Chat", "Open AI Quick Chat Widget"]);
    }

    #[test]
    fn shell_mode_prefix_matchers_avoid_false_positives() {
        assert_eq!(shell_query("shell"), Some(""));
        assert_eq!(shell_query("shell bar"), Some("bar"));
        assert_eq!(shell_query("shells"), None);
        assert_eq!(vol_query("vol 65"), Some("65"));
        assert_eq!(vol_query("volume"), Some(""));
        assert_eq!(vol_query("volcano"), None);
        assert_eq!(usage_query("usage"), Some(""));
        assert_eq!(usage_query("muse"), Some(""));
        assert_eq!(usage_query("museum"), None);
        assert_eq!(timer_query("timer 10m"), Some("10m"));
        assert_eq!(timer_query("focus 25m"), Some("25m"));
        assert_eq!(todo_query("todo buy milk"), Some("buy milk"));
        assert_eq!(otp_query("otp"), Some(""));
        assert_eq!(media_query("now"), Some(""));
        assert_eq!(pad_query("pad"), Some(""));
        assert!(!is_shell_mode("notepad"), "it starts Notepad");
    }

    #[test]
    fn text_a_mode_keeps_has_its_capitals() {
        assert_eq!(typed_after("Note https://Example.com/AbC", crate::scratchpad::query), Some("https://Example.com/AbC"));
        assert_eq!(typed_after("layout save Work PC", crate::layouts::query), Some("save Work PC"));
        assert_eq!(typed_after("todo  Call Mom ", todo_query), Some("Call Mom"));
        assert_eq!(typed_after("CHAT", chat_query), Some(""));
        assert_eq!(typed_after("notes", crate::scratchpad::query), Some(""));
        assert_eq!(typed_after("noted", crate::scratchpad::query), None);
        assert_eq!(typed_after("Notepad", crate::scratchpad::query), None);
    }

    #[test]
    fn shell_entries_list_all_toggles_and_filter() {
        let snap = ShellSnapshot::default();
        let all = shell_entries("", &snap);
        assert!(all.len() >= ModuleKey::ALL.len());
        let tb = shell_entries("taskbar", &snap);
        assert!(tb.iter().any(|e| e.label.contains("Replace Windows Taskbar")));
    }

    #[test]
    fn vol_entries_parse_numeric_level() {
        let snap = ShellSnapshot::default();
        let rows = vol_entries("65", &snap);
        assert_eq!(rows[0].label.as_ref(), "Set Master Volume to 65%");
    }
}
