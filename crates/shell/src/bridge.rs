//! Bidirectional, non-blocking bridge between Arklight's GPUI frontend and the embedded
//! Smooth DirectComposition shell thread.
use crate::jobs::{Link, Msg};
use smooth_core::color::{rgb, Palette};
use smooth_core::config::{Config, Hide, Island, Material, Modules, Widgets};
use smooth_core::feeds::Weather;
use smooth_core::ics::Event;
use smooth_core::muse::MuseStatus;
use smooth_core::stash::StashItem;
use smooth_core::store::{OwnEvent, Todo};
use smooth_core::usage::Plan;
use smooth_platform as os;
use std::sync::{Arc, Mutex, RwLock};

/// Individual feature switches exposed in both Arklight's `shell` palette mode and Smooth's Settings UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModuleKey {
    Bar,
    ReplaceTaskbar,
    AutoHideBar,
    Pill,
    MediaIsland,
    AiChatIsland,
    StartUsesArklight,
    QuickSettings,
    RichClipboard,
    AltTab,
    ScreenshotFlyin,
    ReplacePrintScreen,
    DownloadsFlyin,
    LiveLyrics,
    BluetoothPill,
    DropShelf,
    DesktopIcons,
    MusePill,
    DayNightSchedule,
    WidgetClock,
    WidgetMedia,
    WidgetVitals,
    WidgetAi,
    WidgetsOnTop,
    WinKey,
    MediaKeys,
    DoNotDisturb,
    GamesStepAside,
    AllScreens,
    ReserveSpace,
}

impl ModuleKey {
    pub const ALL: &'static [ModuleKey] = &[
        ModuleKey::Bar,
        ModuleKey::ReplaceTaskbar,
        ModuleKey::AutoHideBar,
        ModuleKey::Pill,
        ModuleKey::MediaIsland,
        ModuleKey::AiChatIsland,
        ModuleKey::StartUsesArklight,
        ModuleKey::QuickSettings,
        ModuleKey::RichClipboard,
        ModuleKey::AltTab,
        ModuleKey::ScreenshotFlyin,
        ModuleKey::ReplacePrintScreen,
        ModuleKey::DownloadsFlyin,
        ModuleKey::LiveLyrics,
        ModuleKey::BluetoothPill,
        ModuleKey::DropShelf,
        ModuleKey::DesktopIcons,
        ModuleKey::MusePill,
        ModuleKey::DayNightSchedule,
        ModuleKey::WidgetClock,
        ModuleKey::WidgetMedia,
        ModuleKey::WidgetVitals,
        ModuleKey::WidgetAi,
        ModuleKey::WidgetsOnTop,
        ModuleKey::WinKey,
        ModuleKey::MediaKeys,
        ModuleKey::DoNotDisturb,
        ModuleKey::GamesStepAside,
        ModuleKey::AllScreens,
        ModuleKey::ReserveSpace,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ModuleKey::Bar => "Floating Glass Bar",
            ModuleKey::ReplaceTaskbar => "Replace Windows Taskbar",
            ModuleKey::AutoHideBar => "Auto-Hide Bar (Hover Edge, Full-Space Apps)",
            ModuleKey::Pill => "Dynamic Island Pill",
            ModuleKey::MediaIsland => "Dedicated Media Pill (Prev / Play-Pause / Next)",
            ModuleKey::AiChatIsland => "AI Quick Chat Pill (AGY · Claude Code · Codex)",
            ModuleKey::StartUsesArklight => "Windows Key Opens Arklight",
            ModuleKey::QuickSettings => "Quick Settings (Win+A)",
            ModuleKey::RichClipboard => "Rich Clipboard & Stash (Win+V)",
            ModuleKey::AltTab => "Live Alt+Tab Window Switcher",
            ModuleKey::ScreenshotFlyin => "Screenshot Fly-In to Pill",
            ModuleKey::ReplacePrintScreen => "Replace PrintScreen (Liquid Glass Snipper)",
            ModuleKey::DownloadsFlyin => "Live Downloads Fly-In to Pill",
            ModuleKey::LiveLyrics => "Live Synced Song Lyrics",
            ModuleKey::BluetoothPill => "Bluetooth & Controller Battery Pill",
            ModuleKey::DropShelf => "Floating Drop Shelf (Win+Shift+D)",
            ModuleKey::DesktopIcons => "Glass Desktop Icons",
            ModuleKey::MusePill => "Live Muse Glimmer Telemetry (:11437)",
            ModuleKey::DayNightSchedule => "Auto Day / Night Theme Schedule",
            ModuleKey::WidgetClock => "Desktop Widget: Clock & Weather",
            ModuleKey::WidgetMedia => "Desktop Widget: Now Playing & Lyrics",
            ModuleKey::WidgetVitals => "Desktop Widget: System Vitals (CPU / RAM / Net)",
            ModuleKey::WidgetAi => "Desktop Widget: AI Quotas & Muse",
            ModuleKey::WidgetsOnTop => "Pin Desktop Widgets Always-On-Top",
            ModuleKey::WinKey => "Intercept Windows Key Shortcuts",
            ModuleKey::MediaKeys => "Volume OSD in Pill",
            ModuleKey::DoNotDisturb => "Do Not Disturb",
            ModuleKey::GamesStepAside => "Step Aside for Fullscreen Games",
            ModuleKey::AllScreens => "Show Bar on All Monitors",
            ModuleKey::ReserveSpace => "Reserve Screen Space for Bar",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            ModuleKey::Bar => "Floating glass islands for apps, clock, status, and system monitors",
            ModuleKey::ReplaceTaskbar => "Hide Windows taskbar, host system tray & arm automatic crash recovery",
            ModuleKey::AutoHideBar => "Remove bar strip so apps take 100% full screen; hover bottom/top edge to summon",
            ModuleKey::Pill => "Center Dynamic Island pill for media, timers, 2FA codes, screenshots & Muse",
            ModuleKey::MediaIsland => "Dedicated bar pill with album art, Prev / Play-Pause / Next buttons & waveform",
            ModuleKey::AiChatIsland => "Add a bar pill with 1-click chat starters for Antigravity (AGY), Claude Code & Codex",
            ModuleKey::StartUsesArklight => "Route Win key & Start button to Arklight GPUI palette (OFF uses Smooth Start)",
            ModuleKey::QuickSettings => "Wi-Fi, Bluetooth, per-app audio mixer, DDC/CI brightness & power modes",
            ModuleKey::RichClipboard => "Unified clipboard history with images, hex colors, files, links & drag-out",
            ModuleKey::AltTab => "Live DWM window thumbnails with type-to-filter and Delete-to-close",
            ModuleKey::ScreenshotFlyin => "Fly new screenshots into the pill to drag anywhere or mark up",
            ModuleKey::ReplacePrintScreen => "Intercept PrintScreen with Arklight's frosted Liquid Glass snipper & annotator",
            ModuleKey::DownloadsFlyin => "Watch Downloads folder (zero CPU) and fly finished files into the pill for instant drag-out",
            ModuleKey::LiveLyrics => "Fetch time-synced LRCLIB lyrics for the playing track in Home & Media Pill",
            ModuleKey::BluetoothPill => "Dynamic Island toast when Bluetooth headphones or controllers connect or drop ≤15%",
            ModuleKey::DropShelf => "Staging glass shelf to park files, images, or text and drag them out together",
            ModuleKey::DesktopIcons => "Show desktop icons as glass tiles matching the bar (turn off to rearrange them)",
            ModuleKey::MusePill => "Poll local Pyroclast / Muse Glimmer loopback telemetry (respects game-mode.on)",
            ModuleKey::DayNightSchedule => "Switch between Light and Dark glass automatically by local sunrise/sunset hours",
            ModuleKey::WidgetClock => "Draggable Liquid Glass clock, date, greeting & weather card",
            ModuleKey::WidgetMedia => "Draggable Now Playing card with live synced lyrics & playback buttons",
            ModuleKey::WidgetVitals => "Draggable CPU/RAM rings & live network speed card",
            ModuleKey::WidgetAi => "Draggable Claude, Antigravity, Codex quota bars & Muse status card",
            ModuleKey::WidgetsOnTop => "Float desktop widgets above normal windows (OFF rests them on desktop)",
            ModuleKey::WinKey => "Enable lone Win tap, Win+1-9 app switching, Win+A and Win+S",
            ModuleKey::MediaKeys => "Show volume slider inside the pill when pressing volume keys",
            ModuleKey::DoNotDisturb => "Silence pill toast popups; notifications wait quietly in Home",
            ModuleKey::GamesStepAside => "Auto-hide bar and release keyboard hooks while a fullscreen game runs",
            ModuleKey::AllScreens => "Display the floating bar across every connected monitor",
            ModuleKey::ReserveSpace => "Keep maximized windows from overlapping the bar when replacing taskbar",
        }
    }

    pub fn get(self, cfg: &Config) -> bool {
        match self {
            ModuleKey::Bar => cfg.modules.bar,
            ModuleKey::ReplaceTaskbar => cfg.modules.replace_taskbar,
            ModuleKey::AutoHideBar => cfg.bar.hide == Hide::Always,
            ModuleKey::Pill => cfg.modules.pill,
            ModuleKey::MediaIsland => cfg.bar.order.contains(&Island::Media),
            ModuleKey::AiChatIsland => cfg.bar.order.contains(&Island::AiChat),
            ModuleKey::StartUsesArklight => cfg.modules.start_uses_arklight,
            ModuleKey::QuickSettings => cfg.modules.quick_settings,
            ModuleKey::RichClipboard => cfg.modules.rich_clipboard,
            ModuleKey::AltTab => cfg.modules.alt_tab,
            ModuleKey::ScreenshotFlyin => cfg.modules.screenshot_flyin,
            ModuleKey::ReplacePrintScreen => cfg.modules.replace_printscreen,
            ModuleKey::DownloadsFlyin => cfg.modules.downloads_flyin,
            ModuleKey::LiveLyrics => cfg.modules.live_lyrics,
            ModuleKey::BluetoothPill => cfg.modules.bluetooth_pill,
            ModuleKey::DropShelf => cfg.modules.drop_shelf,
            ModuleKey::DesktopIcons => cfg.modules.desktop_icons,
            ModuleKey::MusePill => cfg.modules.muse_pill,
            ModuleKey::DayNightSchedule => cfg.look.schedule,
            ModuleKey::WidgetClock => cfg.widgets.clock,
            ModuleKey::WidgetMedia => cfg.widgets.media,
            ModuleKey::WidgetVitals => cfg.widgets.vitals,
            ModuleKey::WidgetAi => cfg.widgets.ai,
            ModuleKey::WidgetsOnTop => cfg.widgets.pin_on_top,
            ModuleKey::WinKey => cfg.general.win_key,
            ModuleKey::MediaKeys => cfg.general.media_keys,
            ModuleKey::DoNotDisturb => cfg.alerts.do_not_disturb,
            ModuleKey::GamesStepAside => cfg.games.step_aside,
            ModuleKey::AllScreens => cfg.bar.all_screens,
            ModuleKey::ReserveSpace => cfg.bar.reserve_space,
        }
    }

    pub fn set(self, cfg: &mut Config, on: bool) {
        match self {
            ModuleKey::Bar => cfg.modules.bar = on,
            ModuleKey::ReplaceTaskbar => {
                cfg.modules.replace_taskbar = on;
                cfg.general.replace_taskbar = on;
            }
            ModuleKey::AutoHideBar => {
                cfg.bar.hide = if on { Hide::Always } else { Hide::Never };
            }
            ModuleKey::Pill => cfg.modules.pill = on,
            ModuleKey::MediaIsland => {
                if on {
                    if !cfg.bar.order.contains(&Island::Media) {
                        let at = cfg.bar.order.iter().position(|i| *i == Island::Pill).map_or(cfg.bar.order.len(), |p| p + 1);
                        cfg.bar.order.insert(at, Island::Media);
                    }
                } else {
                    cfg.bar.order.retain(|i| *i != Island::Media);
                }
            }
            ModuleKey::AiChatIsland => {
                if on {
                    if !cfg.bar.order.contains(&Island::AiChat) {
                        let at = cfg
                            .bar
                            .order
                            .iter()
                            .position(|i| *i == Island::Ai)
                            .map_or(cfg.bar.order.len(), |p| p + 1);
                        cfg.bar.order.insert(at, Island::AiChat);
                    }
                } else {
                    cfg.bar.order.retain(|i| *i != Island::AiChat);
                }
            }
            ModuleKey::StartUsesArklight => cfg.modules.start_uses_arklight = on,
            ModuleKey::QuickSettings => cfg.modules.quick_settings = on,
            ModuleKey::RichClipboard => {
                cfg.modules.rich_clipboard = on;
                cfg.feeds.clipboard = on;
            }
            ModuleKey::AltTab => {
                cfg.modules.alt_tab = on;
                cfg.general.alt_tab = on;
            }
            ModuleKey::ScreenshotFlyin => {
                cfg.modules.screenshot_flyin = on;
                cfg.alerts.shots = on;
            }
            ModuleKey::ReplacePrintScreen => cfg.modules.replace_printscreen = on,
            ModuleKey::DownloadsFlyin => cfg.modules.downloads_flyin = on,
            ModuleKey::LiveLyrics => cfg.modules.live_lyrics = on,
            ModuleKey::BluetoothPill => cfg.modules.bluetooth_pill = on,
            ModuleKey::DropShelf => cfg.modules.drop_shelf = on,
            ModuleKey::DesktopIcons => cfg.modules.desktop_icons = on,
            ModuleKey::MusePill => cfg.modules.muse_pill = on,
            ModuleKey::DayNightSchedule => cfg.look.schedule = on,
            ModuleKey::WidgetClock => cfg.widgets.clock = on,
            ModuleKey::WidgetMedia => cfg.widgets.media = on,
            ModuleKey::WidgetVitals => cfg.widgets.vitals = on,
            ModuleKey::WidgetAi => cfg.widgets.ai = on,
            ModuleKey::WidgetsOnTop => cfg.widgets.pin_on_top = on,
            ModuleKey::WinKey => cfg.general.win_key = on,
            ModuleKey::MediaKeys => cfg.general.media_keys = on,
            ModuleKey::DoNotDisturb => cfg.alerts.do_not_disturb = on,
            ModuleKey::GamesStepAside => cfg.games.step_aside = on,
            ModuleKey::AllScreens => cfg.bar.all_screens = on,
            ModuleKey::ReserveSpace => cfg.bar.reserve_space = on,
        }
    }

    pub fn toggle(self, cfg: &mut Config) -> bool {
        let next = !self.get(cfg);
        self.set(cfg, next);
        next
    }
}

/// Visual Smooth panels that Arklight's GPUI launcher can open directly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelTarget {
    Home,
    Quick,
    QuickSound,
    QuickWifi,
    QuickBluetooth,
    QuickPower,
    Clips,
    Shelf,
    Settings,
    SettingsModules,
    SettingsWidgets,
    SettingsSuite,
    SettingsAi,
    AiLimits,
    AiChat,
    Weather,
    Wallpaper,
    ScreenTime,
    Cpu,
    Memory,
    Disk,
    Network,
}

/// Commands sent asynchronously from Arklight GPUI to Smooth's STA thread.
#[derive(Clone, Debug, PartialEq)]
pub enum ShellCmd {
    ToggleModule(ModuleKey),
    SetModule(ModuleKey, bool),
    RestoreTaskbar,
    OpenPanel(PanelTarget),
    ClosePanels,
    StartColorPicker,
    StartSnip,
    StartOcr,
    StartRecord(crate::recorder::Format),
    StopRecord,
    ToggleDropShelf,
    ToggleStayOnTop,
    InstallCompanion(String),
    ShelfAddFiles(Vec<String>),
    ShelfClear,
    StartAiChat { provider: String, prompt: Option<String>, resume: bool },
    SetVolume(f32),
    StepVolume(i32),
    ToggleMute,
    SetAudioDevice(String),
    SetSessionVolume(String, f32),
    SetSessionMute(String, bool),
    WatchAudioSessions(bool),
    SetBrightness(isize, f32),
    SetTint(f32),
    SetMaterial(Material),
    RefreshScreens,
    SetPowerMode(os::power::Mode),
    ScanNet,
    ToggleWifi(bool),
    ToggleBluetooth(bool),
    MediaToggle,
    MediaNext,
    MediaPrev,
    MediaSeek(f64),
    MediaOther,
    StartTimer { secs: i64, focus: bool },
    TimerPause,
    TimerStop,
    QuickAdd(String),
    TodoToggle(usize),
    TodoDelete(usize),
    EventDelete(usize),
    StashCopy(u64),
    StashPaste(u64),
    StashPin(u64),
    StashDelete(u64),
    StashClear,
    EditStashText(u64),
    OpenTextPad(Option<String>),
    CopyCode,
    Notify { title: String, body: String },
    Shutdown,
}

#[derive(Clone, Debug, Default)]
pub struct TrackSnapshot {
    pub app: String,
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub position: f64,
    pub duration: f64,
    pub can_next: bool,
    pub can_prev: bool,
    pub can_seek: bool,
    pub sources: usize,
}

#[derive(Clone, Debug, Default)]
pub struct TimerSnapshot {
    pub total: i64,
    pub left_secs: u64,
    pub paused: bool,
    pub focus: bool,
}

/// Read-only live snapshot of the Smooth shell state, shared safely with Arklight GPUI.
#[derive(Clone, Debug)]
pub struct ShellSnapshot {
    pub running: bool,
    pub trial: bool,
    pub palette: Palette,
    pub look_tint: f32,
    pub material: Material,
    pub day_night_schedule: bool,
    pub modules: Modules,
    pub widgets: Widgets,
    pub auto_hide_bar: bool,
    pub media_island: bool,
    pub ai_chat_island: bool,
    /// The agents that are not hidden.
    pub chat_agents: Vec<os::ai_chat::AiProvider>,
    pub win_key: bool,
    pub media_keys: bool,
    pub do_not_disturb: bool,
    pub games_step_aside: bool,
    pub all_screens: bool,
    pub reserve_space: bool,
    pub muse: MuseStatus,
    pub accounts: Vec<Plan>,
    pub sound: os::audio::Sound,
    pub net: os::net::Net,
    pub screens: Vec<os::power::Screen>,
    pub mode: Option<os::power::Mode>,
    pub track: Option<TrackSnapshot>,
    pub lyrics_line: Option<String>,
    pub shelf_count: usize,
    pub recording: bool,
    pub timer: Option<TimerSnapshot>,
    /// Shared, since these two can be long: they are only copied when they have changed.
    pub stash: Arc<Vec<StashItem>>,
    pub todos: Vec<Todo>,
    pub own_events: Vec<OwnEvent>,
    pub ics_events: Arc<Vec<Event>>,
    pub active_code: Option<(String, String)>,
    pub unread_notes: usize,
    pub battery: Option<os::power::Battery>,
    pub weather: Option<Weather>,
}

impl Default for ShellSnapshot {
    fn default() -> Self {
        Self {
            running: false,
            trial: false,
            palette: Palette::new(true, rgb(0x7aa2f7), 0.62),
            look_tint: 0.62,
            material: Material::LiquidGlass,
            day_night_schedule: false,
            modules: Default::default(),
            widgets: Default::default(),
            auto_hide_bar: false,
            media_island: true,
            ai_chat_island: false,
            chat_agents: os::ai_chat::AiProvider::ALL.to_vec(),
            win_key: true,
            media_keys: true,
            do_not_disturb: false,
            games_step_aside: true,
            all_screens: true,
            reserve_space: true,
            muse: Default::default(),
            accounts: Default::default(),
            sound: Default::default(),
            net: Default::default(),
            screens: Default::default(),
            mode: None,
            track: None,
            lyrics_line: None,
            shelf_count: 0,
            recording: false,
            timer: None,
            stash: Default::default(),
            todos: Default::default(),
            own_events: Default::default(),
            ics_events: Default::default(),
            active_code: None,
            unread_notes: 0,
            battery: None,
            weather: None,
        }
    }
}

impl ShellSnapshot {
    pub fn module_enabled(&self, key: ModuleKey) -> bool {
        match key {
            ModuleKey::Bar => self.modules.bar,
            ModuleKey::ReplaceTaskbar => self.modules.replace_taskbar,
            ModuleKey::AutoHideBar => self.auto_hide_bar,
            ModuleKey::Pill => self.modules.pill,
            ModuleKey::MediaIsland => self.media_island,
            ModuleKey::AiChatIsland => self.ai_chat_island,
            ModuleKey::StartUsesArklight => self.modules.start_uses_arklight,
            ModuleKey::QuickSettings => self.modules.quick_settings,
            ModuleKey::RichClipboard => self.modules.rich_clipboard,
            ModuleKey::AltTab => self.modules.alt_tab,
            ModuleKey::ScreenshotFlyin => self.modules.screenshot_flyin,
            ModuleKey::ReplacePrintScreen => self.modules.replace_printscreen,
            ModuleKey::DownloadsFlyin => self.modules.downloads_flyin,
            ModuleKey::LiveLyrics => self.modules.live_lyrics,
            ModuleKey::BluetoothPill => self.modules.bluetooth_pill,
            ModuleKey::DropShelf => self.modules.drop_shelf,
            ModuleKey::DesktopIcons => self.modules.desktop_icons,
            ModuleKey::MusePill => self.modules.muse_pill,
            ModuleKey::DayNightSchedule => self.day_night_schedule,
            ModuleKey::WidgetClock => self.widgets.clock,
            ModuleKey::WidgetMedia => self.widgets.media,
            ModuleKey::WidgetVitals => self.widgets.vitals,
            ModuleKey::WidgetAi => self.widgets.ai,
            ModuleKey::WidgetsOnTop => self.widgets.pin_on_top,
            ModuleKey::WinKey => self.win_key,
            ModuleKey::MediaKeys => self.media_keys,
            ModuleKey::DoNotDisturb => self.do_not_disturb,
            ModuleKey::GamesStepAside => self.games_step_aside,
            ModuleKey::AllScreens => self.all_screens,
            ModuleKey::ReserveSpace => self.reserve_space,
        }
    }
}

/// Thread-safe handle held by Arklight GPUI to inspect live shell state and send commands.
pub struct ShellBridge {
    snapshot: Arc<RwLock<ShellSnapshot>>,
    link: Mutex<Option<Link>>,
}

impl ShellBridge {
    pub(crate) fn new() -> Self {
        Self { snapshot: Arc::new(RwLock::new(ShellSnapshot::default())), link: Mutex::new(None) }
    }

    pub(crate) fn attach(&self, link: Link) {
        if let Ok(mut slot) = self.link.lock() {
            *slot = Some(link);
        }
    }

    pub(crate) fn snapshot_arc(&self) -> Arc<RwLock<ShellSnapshot>> {
        self.snapshot.clone()
    }

    pub fn snapshot(&self) -> ShellSnapshot {
        self.snapshot.read().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn send(&self, cmd: ShellCmd) {
        if let Ok(slot) = self.link.lock() {
            if let Some(link) = slot.as_ref() {
                link.send(Msg::Bridge(cmd));
            }
        }
    }

    pub fn close_panels(&self) {
        self.send(ShellCmd::ClosePanels);
    }

    pub fn shutdown(&self) {
        self.send(ShellCmd::Shutdown);
    }
}
