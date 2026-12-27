// Arklight: a Raycast-style launcher that uses Arke's index for file search.
#![windows_subsystem = "windows"]

mod actions;
mod arke;
mod catalog;
mod extensions;
mod extras;
mod icons;
mod integrations;
mod launcher;
mod layouts;
mod scratchpad;
mod shell_modes;
mod theme;
mod toast;
mod updater;

use std::{path::PathBuf, sync::Arc, time::Duration};

use global_hotkey::{
    GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState,
    hotkey::{Code, HotKey, Modifiers},
};
use gpui::{App, AppContext, Global, QuitMode, SharedString};

use crate::{
    catalog::{installed_apps, system_entries},
    icons::{IconCache, icon_key, load_icons},
    launcher::{OpenWindow, toggle},
    theme::apply_theme_from_palette,
    toast::toast,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Debug, PartialEq)]
enum Target {
    /// A Start menu app id, launched through shell:AppsFolder.
    App(String),
    Open(PathBuf),
    Folder(PathBuf),
    ArkeCommand(String),
    /// An open Arke v0.14.0 tab/pane location (folder, archive folder, or FTP/SFTP/WebDAV remote).
    ArkeLocation(arke::ArkeLocation),
    /// Copy text and paste it into the app behind Arklight (emoji, textmoji).
    Paste(String),
    /// A top-level window and the program behind it (for its icon).
    Window(isize, String),
    System(extras::System),
    /// Switch the launcher to a mode by typing its prefix, e.g. "win ".
    Mode(&'static str),
    /// Run a program with arguments, no console window.
    Run(String, Vec<String>),
    /// POST a text body to a local URL (PhoneBox).
    Post(String, String),
    /// A Steam or Epic game with rich metadata (install dir, store/library URLs, icon).
    Game(integrations::GameInfo),
    /// A git folder: Enter opens it in Arke, Ctrl+Enter opens a terminal there.
    Project(PathBuf),
    /// Ask the local LLM.
    Ask(String),
    /// A running process listed by Argus: Enter ends it (after confirm), Ctrl+K opens contextual actions.
    Process(integrations::ProcessInfo),
    /// A clipboard history entry.
    /// A snippet from snippets.json.
    Snippet { name: String, text: String },
    /// A calculator or unit conversion result.
    Calc { expr: String, result: String },
    /// A fallback web search query.
    WebSearch { query: String, url: String },
    /// A direct URL entry (e.g. Pyroclast Telemetry UI).
    OpenUrl(String),
    /// A torrent reported by rustTorrent / rtbit HTTP API.
    Torrent(integrations::TorrentInfo),
    /// Fallback entry to launch rustTorrent when rtbit API is offline or idle.
    LaunchRustTorrent,
    /// A Tier 3 JSON script extension from `%APPDATA%\arklight\extensions`.
    Extension(extensions::ExtEntry),
    /// Reload extension manifests from disk.
    ReloadExtensions,
    /// Toggle an embedded Smooth shell module ON/OFF at runtime.
    ShellModule { key: smooth_shell::ModuleKey, enabled: bool },
    /// Open a visual Smooth glass panel directly.
    ShellPanel(smooth_shell::PanelTarget),
    /// Execute an embedded Smooth shell command.
    ShellCmd { cmd: smooth_shell::ShellCmd, toast_msg: Option<String>, keep_open: bool },
    /// Unified rich clipboard / stash item (text, image, screenshot, hex color, files, 2FA code).
    StashItem(smooth_shell::StashItem),
    /// An available Arklight update from GitHub Releases.
    Update(updater::UpdateInfo),
    /// Manual check for updates command.
    CheckUpdate,
    /// Set launcher glass opacity (`None` = match Smooth bar tint).
    SetLauncherOpacity(Option<f32>),
    /// Reset remembered launcher position back to screen center.
    ResetLauncherPosition,
    /// A Rust Companion Suite app (Arke, Argus, FrameRust) in `suite` mode or contextual install cards.
    SuiteApp { id: String, installed: bool, exe: Option<PathBuf> },
    /// Download & install every missing Rust Companion Suite app.
    SuiteInstallAll,
    /// Dismissible Home prompt when one or more Core Trio Rust companions aren't installed yet.
    SuitePrompt,
    /// Add a line or checklist item to the persistent scratchpad (`note <text>`).
    NoteAdd(String),
    /// Existing line in `%APPDATA%\arklight\scratchpad.md`.
    NoteLine { index: usize, text: String },
    /// Snapshot all visible desktop windows under a named layout (`layout save <name>`).
    LayoutSave(String),
    /// Restore a saved multi-monitor window layout (`layout <name>`).
    LayoutApply { name: String, count: usize },
    Quit,
}

#[derive(Clone, Debug)]
struct Entry {
    label: SharedString,
    detail: SharedString,
    target: Target,
}

impl AsRef<str> for Entry {
    fn as_ref(&self) -> &str {
        &self.label
    }
}

/// Everything searchable without Arke's index, loaded once at startup.
struct Catalog(Vec<Entry>);
impl Global for Catalog {}

/// Frecency scores persisted to `%APPDATA%\arklight\frecency.json`.
#[derive(Default)]
struct FrecencyState(extras::Frecency);
impl Global for FrecencyState {}

/// Embedded Smooth DirectComposition shell bridge.
#[derive(Default)]
struct ShellState(Option<Arc<smooth_shell::ShellBridge>>);
impl Global for ShellState {}

pub fn shell_bridge(cx: &App) -> Option<Arc<smooth_shell::ShellBridge>> {
    cx.try_global::<ShellState>().and_then(|s| s.0.clone())
}

fn shell_snapshot(cx: &App) -> smooth_shell::ShellSnapshot {
    shell_bridge(cx).map(|b| b.snapshot()).unwrap_or_default()
}

/// Persistent visual & window-position preferences (`%APPDATA%\arklight\prefs.json`).
#[derive(Default)]
struct PrefsState(extras::LauncherPrefs);
impl Global for PrefsState {}

fn launcher_prefs(cx: &App) -> extras::LauncherPrefs {
    cx.try_global::<PrefsState>().map(|p| p.0.clone()).unwrap_or_default()
}

/// Available GitHub Release update, if any, and whether a download is in progress.
#[derive(Default, Clone)]
struct UpdateState {
    available: Option<updater::UpdateInfo>,
    installing: bool,
}
impl Global for UpdateState {}

/// What asks for the launcher.
enum Wake {
    /// Another launch of the program. That should always bring it up, and never close it.
    Show,
    /// The Windows key, Start button, or Scratchpad hotkey (`Win+Shift+N`) via the shell.
    Shell(Option<String>),
    Hotkey,
}

fn main() {
    // Match Smooth's DPI awareness before any window or helper runs.
    unsafe {
        let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
    }
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    // Dispatch Smooth's spawned helper subcommands (--guard, --watch, --strip, --restore, --claude-statusline)
    // BEFORE acquiring Arklight's single-instance mutex or initializing GPUI!
    if let Some(code) = smooth_shell::dispatch_cli(&raw_args) {
        std::process::exit(code);
    }

    let after_update = raw_args.iter().any(|a| a == "--after-update");
    let trial = raw_args.iter().any(|a| a == "--try");
    // Already running: that copy opens the launcher instead (wait briefly after a self-update relaunch).
    // --background (logon) starts without opening the launcher.
    let background = raw_args.iter().any(|a| a == "--background");
    let Some(show_signal) = extras::single_instance(after_update, background) else { return };
    let catalog = system_entries();

    // Start Smooth's embedded DirectComposition shell on its dedicated STA thread.
    // Its unified WH_KEYBOARD_LL hook handles Win, Win+V, Win+A, Win+1-9, Alt+Tab, Volume, & Snip.
    let (wake, woken) = async_channel::unbounded();
    let waker = |why: fn() -> Wake| {
        let wake = wake.clone();
        move || drop(wake.try_send(why()))
    };
    extras::on_show_requested(show_signal, waker(|| Wake::Show));
    let shell_wake = wake.clone();
    let shell_bridge_init = smooth_shell::start_shell(
        trial,
        Arc::new(move |prefix| drop(shell_wake.try_send(Wake::Shell(prefix.map(ToString::to_string))))),
    )
    .ok();

    let on_hotkey = waker(|| Wake::Hotkey);
    GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
        if event.state == HotKeyState::Pressed {
            on_hotkey();
        }
    }));
    // Alt+Space like Raycast; Ctrl+Alt+Space if another launcher already holds it.
    let hotkeys = GlobalHotKeyManager::new().expect("hotkey manager");
    let _ = hotkeys
        .register(HotKey::new(Some(Modifiers::ALT), Code::Space))
        .or_else(|_| hotkeys.register(HotKey::new(Some(Modifiers::ALT | Modifiers::CONTROL), Code::Space)));

    gpui_platform::application()
        .with_assets(gpui_kit_assets::Assets)
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx| {
            gpui_component::init(cx);
            let init_pal = shell_bridge_init.as_ref().map(|b| b.snapshot().palette).unwrap_or_else(|| {
                smooth_shell::ShellSnapshot::default().palette
            });
            apply_theme_from_palette(&init_pal, cx);
            cx.set_global(Catalog(catalog));
            cx.set_global(OpenWindow::default());
            cx.set_global(launcher::LastLauncherMode::default());
            cx.set_global(ShellState(shell_bridge_init));
            cx.set_global(FrecencyState(extras::Frecency::load()));
            cx.set_global(PrefsState(extras::LauncherPrefs::load()));
            cx.set_global(UpdateState::default());
            cx.set_global(IconCache::default());
            if after_update {
                toast(format!("Updated to Arklight v{}", updater::CURRENT_VERSION), cx);
            }
            // Background update check on startup (after 5 s) and every 4 hours.
            cx.spawn(async move |cx| {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                loop {
                    let found = cx
                        .background_executor()
                        .spawn(async { updater::check_latest(false) })
                        .await;
                    if let Ok(Some(info)) = found {
                        cx.update(|cx| {
                            cx.global_mut::<UpdateState>().available = Some(info);
                        });
                    }
                    cx.background_executor().timer(Duration::from_secs(14_400)).await;
                }
            })
            .detach();
            // Exchange rates: the source updates once a day; retry sooner while offline.
            cx.spawn(async move |cx| loop {
                let ok = cx.background_executor().spawn(async { extras::refresh_rates() }).await;
                cx.background_executor().timer(Duration::from_secs(if ok { 43_200 } else { 600 })).await;
            })
            .detach();
            cx.spawn(async move |cx| {
                let _keep = hotkeys;
                while let Ok(why) = woken.recv().await {
                    cx.update(|cx| match why {
                        Wake::Show => launcher::show(cx),
                        Wake::Shell(Some(prefix)) => launcher::open_with_query(cx, &prefix),
                        Wake::Shell(None) => toggle(cx),
                        Wake::Hotkey => {
                            extras::close_stray_window_menu();
                            toggle(cx);
                        }
                    });
                }
            })
            .detach();
            // Games, projects, PhoneBox, LLM switches and Tier 3 extensions load in the background too.
            cx.spawn(async move |cx| {
                let extra = cx
                    .background_executor()
                    .spawn(async {
                        let mut v = integrations::steam_games();
                        v.extend(integrations::epic_games());
                        v.extend(integrations::projects());
                        v.extend(integrations::phonebox_entries());
                        v.extend(integrations::llm_entries());
                        v.extend(extensions::load_entries());
                        v
                    })
                    .await;
                cx.update(|cx| {
                    let keys: Vec<String> = extra.iter().filter_map(|e| icon_key(&e.target)).collect();
                    cx.global_mut::<Catalog>().0.extend(extra);
                    let nobody = cx.new(|_| ()).downgrade();
                    load_icons(keys, nobody, cx);
                });
            })
            .detach();
            // At logon Arklight can be up before Arke, which file search and these commands need: start it and retry.
            cx.spawn(async move |cx| {
                for attempt in 0..60 {
                    let commands = cx.background_executor().spawn(async { arke::commands() }).await;
                    if !commands.is_empty() {
                        cx.update(|cx| cx.global_mut::<Catalog>().0.extend(commands));
                        return;
                    }
                    let Some(exe) = arke::arke_exe() else { return };
                    if attempt == 0 {
                        let _ = std::process::Command::new(exe).arg("--background").spawn();
                    }
                    cx.background_executor().timer(Duration::from_secs(5)).await;
                }
            })
            .detach();
            // Apps load in the background so the window shows at once.
            cx.spawn(async move |cx| {
                let apps = cx.background_executor().spawn(async { installed_apps() }).await;
                cx.update(|cx| {
                    let keys: Vec<String> = apps.iter().filter_map(|a| icon_key(&a.target)).collect();
                    let catalog = &mut cx.global_mut::<Catalog>().0;
                    catalog.splice(0..0, apps);
                    let games: std::collections::HashSet<String> = catalog
                        .iter()
                        .filter(|e| matches!(e.target, Target::Game(..)))
                        .map(|e| e.label.to_lowercase())
                        .collect();
                    catalog.retain(|e| !(matches!(e.target, Target::App(_)) && games.contains(&e.label.to_lowercase())));
                    // Preload every app icon so they show instantly; files load as they appear.
                    let nobody = cx.new(|_| ()).downgrade();
                    load_icons(keys, nobody, cx);
                });
            })
            .detach();
            if !background {
                toggle(cx);
            }
        });
}
