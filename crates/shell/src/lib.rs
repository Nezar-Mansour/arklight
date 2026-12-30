//! Arklight Shell — Smooth's native DirectComposition floating glass bar, Dynamic Island pill,
//! Home panel, Quick Settings, Rich Clipboard, Screenshot fly-in, and Live Alt+Tab switcher,
//! embedded inside Arklight (GPL-3.0, derived from fursonek/smooth).

mod acts;
mod app;
pub mod bridge;
mod clips;
mod desk;
mod desk_widgets;
mod drop;
mod guard;
mod icons;
mod input;
mod install;
mod jobs;
mod layout;
mod overlay;
mod pick;
mod pin_shot;
mod recorder;
mod render;
mod search;
mod shelf;
mod snip;
mod state;
mod surface;
mod take;
mod text_pad;
mod ui;
mod uia;
mod update;
mod views;
mod win;

pub use bridge::{ModuleKey, PanelTarget, ShellBridge, ShellCmd, ShellSnapshot, TimerSnapshot, TrackSnapshot};
pub use recorder::Format as RecordFormat;
pub use snip::{beautify_pixels, Beautify};
pub use text_pad::{apply_transform as transform_text, text_stats, Transform as TextTransform};
pub use smooth_core::color::{Color as ShellColor, Palette as ShellPalette};
pub use smooth_core::config::{Material as SurfaceMaterial, Modules};
pub use smooth_core::date::Date;
pub use smooth_core::muse::MuseStatus;
pub use smooth_core::quickadd;
pub use smooth_core::release::{read as read_release, Release};
pub use smooth_core::stash::{StashItem, StashKind};
pub use smooth_core::store::{OwnEvent, Todo};
pub use smooth_core::suite::{Companion as SuiteCompanion, CORE as SUITE_CORE};
pub use smooth_core::usage::Plan;
pub use smooth_platform::audio::Sound;
pub use smooth_platform::net::Net;
pub use smooth_platform::power::{Mode as PowerMode, Screen as MonitorScreen};
pub use smooth_platform::suite::{detect as detect_companion, install_companion, status_all as suite_status_all, CompanionState};
pub use smooth_platform::wins::{bounds as window_bounds, restore_bounds as restore_window_bounds, Lister as WindowLister, Win as WindowInfo};
pub use update::install as install_update;

/// True while an Arklight OLE drag-and-drop operation is currently in flight.
pub fn drag_active() -> bool {
    smooth_platform::drag::OURS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Begin an Explorer-compatible multi-file OLE drag from a GPUI or shell thread.
pub fn start_file_drag(paths: Vec<String>, ui_thread: u32, on_done: impl FnOnce(bool) + Send + 'static) -> bool {
    if paths.is_empty() {
        return false;
    }
    smooth_platform::drag::start_detached(smooth_platform::drag::Load::Files(paths), ui_thread, on_done)
}

/// Begin an OLE text drag from a GPUI or shell thread.
pub fn start_text_drag(text: String, ui_thread: u32, on_done: impl FnOnce(bool) + Send + 'static) -> bool {
    if text.is_empty() {
        return false;
    }
    smooth_platform::drag::start_detached(smooth_platform::drag::Load::Text(text), ui_thread, on_done)
}

use smooth_platform::{desktop, taskbar, util};
use std::sync::Arc;
use std::time::Duration;

const PATIENCE: Duration = Duration::from_secs(2);

/// Dispatch helper CLI subcommands that Smooth spawns via `current_exe()` (`--guard`, `--watch`,
/// `--strip`, `--restore`, `--claude-statusline`, `--render`).
///
/// Must be called at the very top of `arklight::main()` BEFORE single-instance mutex or GPUI init!
/// Returns `Some(exit_code)` if the command was handled and the process should exit.
pub fn dispatch_cli(args: &[String]) -> Option<i32> {
    let arg = |i: usize| args.get(i).map_or("", String::as_str);
    match arg(0) {
        "--version" => {
            println!("{} {}", smooth_core::APP, env!("CARGO_PKG_VERSION"));
            Some(0)
        }
        "--handover" => {
            update::hand_over(arg(1).parse().unwrap_or(0), arg(2), &args[3..]);
            Some(0)
        }
        "--guard" => {
            guard::detach(arg(1).parse().unwrap_or(0));
            Some(0)
        }
        "--watch" => {
            guard::watch(arg(1).parse().unwrap_or(0));
            Some(0)
        }
        taskbar::PLACE => {
            taskbar::place(&args[1..]);
            Some(0)
        }
        "--restore" => {
            taskbar::restore();
            desktop::restore();
            Some(0)
        }
        "--claude-statusline" => {
            install::claude_line();
            Some(0)
        }
        "--render" => {
            if let Err(e) = render::run(&args[1..]) {
                eprintln!("{e}");
                return Some(1);
            }
            Some(0)
        }
        _ => None,
    }
}

/// Callback invoked when the shell asks Arklight's GPUI launcher to open (with an optional mode prefix).
pub type LauncherCallback = Arc<dyn Fn(Option<&str>) + Send + Sync>;

/// Start the embedded Smooth DirectComposition shell on a dedicated STA OS thread.
///
/// Zero GPU contention with GPUI (Smooth's DirectComposition compositor uses WARP software
/// rasterization). `modules.replace_taskbar` is on by default; with `trial` the Windows taskbar
/// stays untouched whatever the settings say.
pub fn start_shell(trial: bool, on_launcher: LauncherCallback) -> Result<Arc<ShellBridge>, String> {
    smooth_core::i18n::set_polish(util::system_look().polish);
    if !trial {
        // Says that this copy is here, so the guard of an earlier one leaves the taskbar to it.
        guard::alone();
        // Recover cleanly if a previous copy crashed while replace_taskbar was enabled.
        taskbar::give_back(PATIENCE);
        desktop::restore();
    }
    let bridge = Arc::new(ShellBridge::new());
    let thread_bridge = bridge.clone();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();

    std::thread::Builder::new()
        .name("arklight-shell".into())
        .stack_size(2 * 1024 * 1024)
        .spawn(move || {
            let var = |k: &str| std::env::var(k).ok();
            let screens = var("SMOOTH_SCREEN")
                .map_or(0, |s| s.split(',').filter_map(|n| n.trim().parse::<u32>().ok()).filter(|n| *n < 32).fold(0, |bits, n| bits | 1 << n));
            let how = app::Run { trial, hands_off: var("SMOOTH_TEST").is_some(), screens };
            let _ = ready_tx.send(Ok(()));
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| app::start(how, Some(on_launcher), Some(thread_bridge.clone()))));
            match res {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    taskbar::give_back(PATIENCE);
                    desktop::restore();
                    let _ = std::fs::write(util::data_dir().join("shell-error.txt"), format!("{e}\n"));
                }
                Err(_) => {
                    taskbar::give_back(PATIENCE);
                    desktop::restore();
                    let _ = std::fs::write(util::data_dir().join("shell-error.txt"), "Shell thread panicked; taskbar restored.\n");
                }
            }
        })
        .map_err(|e| format!("failed to spawn shell thread: {e}"))?;

    let _ = ready_rx.recv_timeout(Duration::from_secs(3));
    Ok(bridge)
}
