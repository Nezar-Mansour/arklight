//! The program: one thread that waits, hears what happened, changes the state and repaints
//! what the change touched. Between events it sleeps.
use crate::icons::FACE;
use crate::jobs::{self, Link, Loader, Msg};
use crate::overlay::{in_the_middle, Overlay, Panel, Scene, Shown, Side, Slot};
use crate::state::*;
use crate::surface::{Place, Poke, LEAP};
use crate::update::Answer;
use crate::views::topic;
use crate::win::{self, Call, Ev};
use smooth_compose::{Bitmap, Gfx};
use smooth_core::agents::{Agent, Phase};
use smooth_core::color::{rgb, Color, Palette};
use smooth_core::config::{Agents, Config, Edge, Glass, Hide, Island, Lang, Material, MotionSpeed, MotionStyle, Seat, Theme};
use smooth_core::edit::TextBox;
use smooth_core::i18n::tr;
use smooth_core::release::{Memory, News, Version};
use smooth_core::stash::StashKind;
use smooth_core::store::{self, KeptTimer};
use smooth_core::tasks::{by_use, first_choice, is_started, on_click, Click, Resting, Seen};
use smooth_core::usage::{self, Turn};
use smooth_core::{rect, Rect};
use smooth_motion::{Motion, Speed, Style};
use smooth_platform as os;
use smooth_platform::stats::{in_order_of, By};
use smooth_platform::{audio, keys, media, net, notify, power, taskbar, tray, util, wins};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant, SystemTime};
use windows::core::Result;
use windows::Win32::System::WinRT::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Things that happen at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tick {
    Minute,
    Second,
    Stats,
    /// Something the pill shows has run out.
    Pill,
    Windows,
    /// Is anything covering a screen?
    Look,
    Cover,
    Tip,
    /// The pointer left a preview.
    Unhover,
    /// Nothing has come of what was started.
    Passing,
    /// Put what was chosen where the user was writing.
    Paste,
    /// The picture of a screenshot reaches the pill.
    Land,
    /// What is being dragged hangs straight again.
    Level,
    Reveal,
    /// Is the window on the pointer still wanted there?
    Haul,
    /// Icons of what is being started hop again.
    Hop,
    Switcher,
    Apps,
    Files,
    Towns,
    Rescan,
    /// Ask the monitors how bright they are.
    Light,
    Weather,
    Calendars,
    Github,
    Limits,
    Agents,
    /// Is there a new version?
    Update,
    /// What an update has left behind can go.
    Clean,
    Save,
    Restyle,
    Display,
    Trim,
    /// The second click of a double click on a tray icon did not come.
    TrayClick,
    /// Lightweight Bluetooth device & battery poll for connect/low-battery pills.
    Bluetooth,
    /// Is the menu of a tray icon still open?
    Guest,
    /// Look at the icons on the desktop again.
    Desk,
    /// The pointer has left the sheet with the icons.
    Fold,
}

/// After this many failures the taskbar comes back while we keep trying.
const GIVE_BACK: u32 = 3;
/// How long a login code is offered.
const CODE: Duration = Duration::from_secs(45);
/// How often to look for a new version, in milliseconds.
const LOOK: u64 = 6 * 60 * 60_000;

/// What must be written to disk.
#[derive(Default)]
pub struct Unsaved {
    pub config: bool,
    pub todos: bool,
    pub own: bool,
    pub stash: bool,
    pub screen: bool,
}

/// Something is being started. Until its window comes, the keyboard stays where it was, and that may be
/// with us. Windows lets the new window have it only sometimes: not after the next key, and that is
/// already the release of Enter; and not if a program hands the work to a copy that is running, as browsers do.
struct Passing {
    /// Who had the keyboard at the start, and who gets it back if nothing comes.
    holder: isize,
    before: isize,
    /// The windows that were open then.
    known: Vec<isize>,
    /// The app that is being started. Not known for a link or a file, whose window may be anybody's.
    app: Option<String>,
    since: SystemTime,
}
fn seen(w: &wins::Win) -> Seen {
    Seen { window: w.hwnd, on_top: wins::on_top(w.hwnd), minimized: w.minimized }
}

/// The menu of a tray icon belongs to its app, which takes the keyboard for it. That is no reason to close
/// the panel with the icon in it.
pub struct Guest {
    /// What was there before the menu.
    known: Vec<isize>,
    since: Instant,
    seen: bool,
}
#[derive(Debug, PartialEq)]
enum Stay {
    Wait,
    Keep,
    Close,
}
impl Guest {
    /// How long an app may take to show its menu.
    const PATIENCE: Duration = Duration::from_millis(1500);

    pub fn new(known: Vec<isize>) -> Self {
        Self { known, since: Instant::now(), seen: false }
    }
    /// `moved_on`: another window has been turned to. `over`: the pointer is on the panel.
    fn look(&mut self, popups: &[isize], waited: Duration, moved_on: bool, over: bool) -> Stay {
        let menu = popups.iter().any(|p| !self.known.contains(p));
        self.seen |= menu;
        if menu {
            Stay::Wait
        } else if moved_on {
            Stay::Close
        } else if !self.seen && waited < Self::PATIENCE {
            Stay::Wait
        } else if over {
            Stay::Keep
        } else {
            Stay::Close
        }
    }
}

pub struct Services {
    pub audio: Sender<audio::Cmd>,
    pub media: Sender<media::Cmd>,
    pub net: Sender<net::Cmd>,
    pub notes: Sender<notify::Cmd>,
    pub light: Sender<power::Cmd>,
    pub muse: Sender<os::muse::Cmd>,
    pub stats: Sender<Option<os::stats::By>>,
    pub clips: Sender<()>,
    pub loader: Loader,
}

/// How it was started.
#[derive(Clone, Copy, Default)]
pub struct Run {
    /// Beside the Windows taskbar: no keys taken, nothing hidden.
    pub trial: bool,
    /// Never take the keyboard; for automatic checks.
    pub hands_off: bool,
    /// Only on these screens: the first is bit 0. None of them means whatever the settings say.
    pub screens: u32,
}

pub struct App {
    pub gfx: Rc<Gfx>,
    pub st: State,
    pub motion: Motion,
    pub run: Run,
    pub link: Link,
    rx: Receiver<Msg>,
    host: isize,
    pub to: Services,
    pub screens: Vec<Overlay>,
    pub shown: Shown,
    pub dirty: u32,
    timers: Vec<(Tick, Instant)>,
    pub unsaved: Unsaved,
    lister: wins::Lister,
    walls: HashMap<isize, Rc<Bitmap>>,
    /// How full each limit was at the last look: account, limit, length.
    used_up: HashMap<(String, String, i64), f32>,
    /// When T3 Code last wrote something.
    agents_at: Option<(u64, std::time::SystemTime)>,
    /// Last seen Bluetooth devices `(connected, battery)` for connect / low-battery pills.
    bt_seen: HashMap<String, (bool, Option<u8>)>,
    bt_ready: bool,
    bt_low_warned: std::collections::HashSet<String>,
    // The pointer and the keyboard.
    pub hover: Option<(isize, Slot, Option<Place>)>,
    /// Where it is, on which input window.
    pub pointer: Option<(isize, f32, f32)>,
    /// Where the last event had it, on the desktop.
    pub last: (i32, i32),
    /// Parts of a wheel step not used yet.
    pub turned: i32,
    pub grab: crate::input::Grab,
    pub focus_tray: bool,
    pub focus: Option<(isize, Slot, Place)>,
    /// What the place with the focus is called.
    pub focus_name: String,
    /// The panel was opened by pointing, so it leaves with the pointer and never takes the keyboard.
    pub soft: bool,
    /// Whose keyboard it was before a panel took it.
    before: isize,
    active: bool,
    passing: Option<Passing>,
    // The world outside.
    /// Screens covered by something that is full screen, and those where a window reaches the bar.
    pub covered: Vec<isize>,
    reached: Vec<isize>,
    /// The screen where the pointer called the bar back.
    pub revealed: Option<isize>,
    pub game: bool,
    visible: bool,
    listening: bool,
    used: (String, i64),
    /// The last notification shown, and when.
    said: (String, Instant),
    /// How many times in a row the screens could not be set up.
    failed: u32,
    pub desk: crate::desk::Desk,
    pub tray_click: Option<(usize, Instant)>,
    pub guest: Option<Guest>,
    /// Apps being started, how many windows each had before, and how many hops are left.
    starting: Vec<(String, usize, u32)>,
    pub switch_all: Vec<isize>,
    /// Whether the mouse may choose from them yet.
    pub resting: Resting,
    /// The windows that were used, the last one first.
    recent: Vec<isize>,
    // What was copied; see `clips`.
    pub pasting: Option<crate::clips::Pasting>,
    pub flight: Option<crate::clips::Flight>,
    pub shots: smooth_core::stash::ShotOffers,
    /// The last version of a screenshot that is being drawn on.
    pub sketch: Option<u64>,
    /// What is being dragged into another program.
    pub taking: Option<crate::clips::Taking>,
    /// Bring what is selected into view after the next painting.
    pub reveal: bool,
    apps_at: Option<Instant>,
    /// How long to wait before each further look at them, the next one last.
    apps_again: Vec<u64>,
    /// About updates, from one run to the next.
    memory: Memory,
    /// The pins the order of the apps was made for.
    pins_were: Vec<String>,
    /// Callback into Arklight's GPUI launcher when Start / Win key triggers it (with optional mode prefix like `"note "`).
    on_launcher: Option<crate::LauncherCallback>,
    /// Shared read-only snapshot mirrored for Arklight's GPUI modes.
    bridge_snap: Option<Arc<RwLock<crate::bridge::ShellSnapshot>>>,
    /// Optional draggable Liquid Glass desktop widgets.
    desk_widgets: crate::desk_widgets::DeskWidgetManager,
    quit: bool,
}

pub fn file(name: &str) -> PathBuf {
    util::data_dir().join(name)
}

impl App {
    pub fn new(
        run: Run,
        on_launcher: Option<crate::LauncherCallback>,
        bridge: Option<&Arc<crate::bridge::ShellBridge>>,
    ) -> Result<App> {
        let _ = std::fs::create_dir_all(util::data_dir());
        let cfg = Config::load(&file("config.toml"));
        let look = util::system_look();
        win::register()?;
        let host = win::host()?;
        let (link, rx) = Link::new(host);
        let bridge_snap = if let Some(b) = bridge {
            b.attach(link.clone());
            Some(b.snapshot_arc())
        } else {
            None
        };
        let gfx = Gfx::new()?;
        gfx.shared.set_family(&cfg.look.font);
        let muse_enabled = cfg.modules.muse_pill;
        let muse_url = cfg.modules.muse_url.clone();
        let mut st = State::new(cfg, look);
        st.user = util::user_name();
        st.todos = store::load(&file("todos.json"));
        st.own = store::load(&file("events.json"));
        // Not into a folder of somebody's own choice: that is for tests, which leave the user's files alone.
        if let (None, Some(d)) = (util::chosen_dir(), std::env::var_os("APPDATA")) {
            crate::clips::adopt(&PathBuf::from(d).join(r"arklight\clipboard.json"), &file("stash.json"));
        }
        st.stash = store::load(&file("stash.json"));
        st.screen = store::load(&file("screen.json"));
        st.battery = power::battery();
        st.claude_ready = crate::install::claude_ready();
        st.autostart = crate::install::autostart();
        let to = Services {
            audio: audio::start(link.post(Msg::Sound)),
            media: media::start(link.post(Msg::Track)),
            net: net::start(link.post(Msg::Net)),
            notes: notify::start(link.post(Msg::Notes)),
            light: power::brightness(link.post(Msg::Screens)),
            muse: os::muse::start(muse_enabled, muse_url, link.post(Msg::Muse)),
            stats: jobs::stats(&link),
            clips: jobs::clips(&link),
            loader: Loader::new(&link),
        };
        let mut a = App {
            gfx,
            st,
            motion: Motion::default(),
            run,
            link,
            rx,
            host,
            to,
            screens: vec![],
            shown: Shown::default(),
            dirty: topic::ALL,
            timers: vec![],
            unsaved: Unsaved::default(),
            lister: wins::Lister::default(),
            walls: HashMap::new(),
            used_up: HashMap::new(),
            agents_at: None,
            bt_seen: HashMap::new(),
            bt_ready: false,
            bt_low_warned: std::collections::HashSet::new(),
            hover: None,
            pointer: None,
            last: (0, 0),
            turned: 0,
            grab: crate::input::Grab::None,
            focus_tray: false,
            focus: None,
            focus_name: String::new(),
            soft: false,
            before: 0,
            passing: None,
            active: false,
            covered: vec![],
            reached: vec![],
            revealed: None,
            game: false,
            visible: true,
            listening: false,
            used: (String::new(), util::now()),
            said: (String::new(), Instant::now()),
            failed: 0,
            desk: Default::default(),
            tray_click: None,
            guest: None,
            starting: vec![],
            switch_all: vec![],
            resting: Resting::default(),
            recent: vec![],
            pasting: None,
            flight: None,
            shots: Default::default(),
            sketch: None,
            taking: None,
            reveal: false,
            apps_at: None,
            apps_again: vec![],
            memory: store::load(&crate::update::memory_file()),
            pins_were: vec![],
            on_launcher,
            bridge_snap,
            desk_widgets: Default::default(),
            quit: false,
        };
        a.tidy();
        a.look();
        a.windows();
        a.build()?;
        a.take_over();
        a.desk();
        // Everything else arrives while the bar is already there.
        wins::watch(a.link.post(Msg::Windows));
        os::privacy::watch(a.link.post(Msg::InUse));
        os::apps::watch(a.link.post(|()| Msg::AppsChanged));
        a.refresh_apps();
        a.wallpaper();
        a.power();
        let now = Instant::now();
        for t in [Tick::Minute, Tick::Light, Tick::Weather, Tick::Calendars, Tick::Github, Tick::Limits, Tick::Agents, Tick::Look] {
            a.at(t, now);
        }
        a.after(Tick::Bluetooth, 4_000);
        a.arrived();
        a.publish_snapshot();
        a.sync_desk_widgets();
        Ok(a)
    }

    pub fn has_launcher(&self) -> bool {
        self.on_launcher.is_some()
    }

    pub fn trigger_launcher(&mut self, prefix: Option<&str>) {
        self.close(false);
        if let Some(cb) = &self.on_launcher {
            cb(prefix);
        }
    }

    pub fn start_snip(&mut self, delay_ms: u64) {
        self.close(false);
        crate::snip::open(self.st.pal, self.link.clone(), delay_ms, crate::snip::SnipMode::Normal);
    }

    pub fn start_ocr(&mut self, delay_ms: u64) {
        self.close(false);
        crate::snip::open(self.st.pal, self.link.clone(), delay_ms, crate::snip::SnipMode::Ocr);
    }

    pub fn start_record(&mut self, delay_ms: u64, fmt: crate::recorder::Format) {
        if crate::recorder::is_recording() {
            crate::recorder::stop();
            return;
        }
        self.close(false);
        crate::snip::open(self.st.pal, self.link.clone(), delay_ms, crate::snip::SnipMode::Record(fmt));
    }

    pub fn toggle_record_pause(&mut self) {
        let now_paused = crate::recorder::toggle_pause();
        if let Some(rec) = &mut self.st.recording {
            if now_paused {
                rec.paused_at = Some(Instant::now());
            } else if let Some(at) = rec.paused_at.take() {
                rec.paused_secs += at.elapsed().as_secs();
            }
            self.dirty |= topic::PILL;
        }
    }

    /// Pin or unpin the active desktop window always-on-top (`Win+Ctrl+T`).
    pub fn toggle_stay_on_top(&mut self) {
        let target = self.in_use().unwrap_or_else(wins::foreground);
        if target == 0 || wins::pid(util::hwnd(target)) == std::process::id() {
            self.say("Stay on top", "Focus a window first");
            return;
        }
        let title = {
            let raw = wins::title(target);
            if raw.trim().is_empty() {
                self.st.owner.get(&target).map(|id| self.st.app_name(id)).unwrap_or_else(|| "Window".into())
            } else {
                raw
            }
        };
        match wins::toggle_topmost(target) {
            Some(true) => self.say("Pinned always on top", &title),
            Some(false) => self.say("Unpinned from top", &title),
            None => self.say("Could not pin window", "Elevated or system windows cannot be pinned"),
        }
    }

    /// Launch an interactive AI CLI chat window for Antigravity (AGY), Claude Code, or Codex off the UI thread.
    pub fn start_ai_chat(&mut self, provider: os::ai_chat::AiProvider, prompt: Option<String>, resume: bool) {
        wins::let_forward();
        self.say(
            provider.name(),
            if resume {
                "Continuing last chat…"
            } else if prompt.is_some() {
                "Starting chat with prompt…"
            } else {
                "Opening new CLI chat…"
            },
        );
        let link = self.link.clone();
        util::thread("ai-chat", move || {
            let cwd = util::arke_api_raw(r#"{"v":1,"cmd":"state","selection":false}"#)
                .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
                .and_then(|v| {
                    for w in v["windows"].as_array()? {
                        if w["active"].as_bool() != Some(true) {
                            continue;
                        }
                        for t in w["tabs"].as_array()? {
                            if t["active"].as_bool() != Some(true) {
                                continue;
                            }
                            for p in t["panes"].as_array()? {
                                if p["active"].as_bool() == Some(true) && p["location"]["kind"].as_str() == Some("folder") {
                                    if let Some(path) = p["location"]["path"].as_str() {
                                        let pb = PathBuf::from(path);
                                        if pb.is_dir() {
                                            return Some(pb);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    None
                });
            if let Err(e) = os::ai_chat::launch_cli(provider, prompt.as_deref(), resume, cwd.as_deref()) {
                link.send(Msg::NotStarted(provider.name().into(), e));
            }
        });
    }

    /// Bring up or launch the desktop app for Antigravity, Claude, or Codex.
    pub fn open_ai_app(&mut self, provider: os::ai_chat::AiProvider) {
        if let Some(app_id) = crate::views::bar::provider_app_id(&self.st, provider) {
            self.act(Act::App(app_id), self.keyboard());
        } else {
            self.say(provider.name(), "Desktop app not found in Start menu");
        }
    }

    // Time.

    /// Do this at `when`; an earlier appointment is kept.
    pub fn at(&mut self, t: Tick, when: Instant) {
        match self.timers.iter_mut().find(|x| x.0 == t) {
            Some(x) => x.1 = x.1.min(when),
            None => self.timers.push((t, when)),
        }
    }
    pub fn after(&mut self, t: Tick, ms: u64) {
        self.at(t, Instant::now() + Duration::from_millis(ms));
    }
    /// Do this `ms` from now, however often it was asked for before.
    pub fn later(&mut self, t: Tick, ms: u64) {
        self.cancel(t);
        self.after(t, ms);
    }
    pub fn cancel(&mut self, t: Tick) {
        self.timers.retain(|x| x.0 != t);
    }
    pub fn waiting(&self, t: Tick) -> bool {
        self.timers.iter().any(|x| x.0 == t)
    }

    pub fn main_loop(&mut self) {
        while !self.quit {
            let next = self.settle();
            // The compositor sends what was changed from inside `GetMessageW`. Waiting in any
            // other way, however similar, leaves its changes lying around until something else happens.
            unsafe {
                let mut m = MSG::default();
                let due = next.is_some_and(|t| t <= Instant::now());
                if !due {
                    let ms = next.map_or(60_000, |t| t.saturating_duration_since(Instant::now()).as_millis().min(60_000) as u32 + 1);
                    SetTimer(Some(util::hwnd(self.host)), 1, ms, None);
                    if !GetMessageW(&mut m, None, 0, 0).as_bool() {
                        self.quit = true;
                    }
                    // Without this the key that wakes us up types nothing.
                    let _ = TranslateMessage(&m);
                    DispatchMessageW(&m);
                }
                while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                    if m.message == WM_QUIT {
                        self.quit = true;
                    }
                    let _ = TranslateMessage(&m);
                    DispatchMessageW(&m);
                }
            }
            while let Some(e) = win::next() {
                self.event(e);
            }
            self.link.awake();
            while let Ok(m) = self.rx.try_recv() {
                self.message(m);
            }
            let now = Instant::now();
            let due: Vec<Tick> = self.timers.iter().filter(|t| t.1 <= now).map(|t| t.0).collect();
            for t in due {
                self.cancel(t);
                self.tick(t);
            }
        }
        self.leave();
    }

    /// Repaint what changed and find out when something happens next.
    fn settle(&mut self) -> Option<Instant> {
        if self.dirty != 0 {
            self.aside();
            let dirty = std::mem::take(&mut self.dirty);
            self.refresh(dirty);
            self.publish_snapshot();
            self.sync_desk_widgets();
        }
        let now = Instant::now();
        let mut next = None::<Instant>;
        for s in &mut self.screens {
            if let Some(t) = s.tick(now) {
                next = Some(next.map_or(t, |n| n.min(t)));
            }
        }
        self.timers.iter().map(|t| t.1).chain(next).min()
    }

    fn refresh(&mut self, dirty: u32) {
        let mut failed = false;
        for s in &mut self.screens {
            failed |= s.refresh(&self.st, self.motion, &self.shown, dirty).is_err();
        }
        if dirty & topic::ICONS != 0 {
            self.desk.pictures(&self.st);
        }
        // The graphics device can be taken away at any time: a driver update, a crash, sleep.
        if failed && self.gfx.recover() {
            self.restyle();
            for s in &mut self.screens {
                let _ = s.refresh(&self.st, self.motion, &self.shown, topic::ALL);
            }
        }
        let wanted: Vec<String> = self.st.wanted.borrow_mut().drain().collect();
        self.take_off();
        if std::mem::take(&mut self.reveal) {
            if let Some((n, slot)) = self.front() {
                let _ = self.screens[n].with(&self.st, self.motion, slot, |cx, s| {
                    let what = s.what.clone();
                    s.page.reveal(cx, &what)
                });
            }
        }
        if !wanted.is_empty() {
            self.thin_out();
        }
        for k in wanted {
            // Remember that it is on its way, or it would be asked for with every repaint.
            if self.st.icons.borrow_mut().insert(k.clone(), None).is_none() {
                self.to.loader.load(k);
            }
        }
        self.check_focus();
        self.demand();
        crate::uia::publish(self);
    }

    /// Start and stop whatever costs something, depending on what is on show.
    fn demand(&mut self) {
        let bar = self.visible && !self.game && self.screens.iter().any(|s| s.side == Side::Here);
        let widget = match self.shown.panel.as_ref().map(|p| &p.what) {
            Some(What::Widget(i)) => Some(*i),
            _ => None,
        };
        let measured = |i: &Island| matches!(i, Island::Memory | Island::Cpu | Island::Disk | Island::Network);
        let stats = self.st.cfg.widgets.vitals || widget.is_some_and(|i| measured(&i)) || bar && self.st.cfg.bar.order.iter().any(measured);
        if stats && !self.waiting(Tick::Stats) {
            // Real numbers as soon as possible: the processor's load needs two looks.
            self.after(
                Tick::Stats,
                if self.st.cpu.len() < 2 {
                    250
                } else if widget.is_some() {
                    1000
                } else {
                    2000
                },
            );
        } else if !stats {
            self.cancel(Tick::Stats);
        }
        // The second hand: a running timer, a song in Home, or live synced lyrics in the Media Pill.
        let home = self.shown.panel.as_ref().is_some_and(|p| p.what == What::Home);
        let playing = self.st.track.as_ref().is_some_and(|t| t.playing);
        let live_lyrics = self.st.cfg.modules.live_lyrics
            && self.st.lyrics.is_some()
            && (self.st.cfg.widgets.media || (bar && self.st.cfg.bar.order.contains(&Island::Media)));
        let running = self.st.timer.as_ref().filter(|t| t.paused.is_none()).map(|t| t.left());
        if let Some(left) = running {
            let ms = left.subsec_millis() as u64 + 2;
            self.after(Tick::Second, if ms > 990 || left.is_zero() { 1 } else { ms });
        } else if self.st.recording.is_some() || (home || live_lyrics) && playing {
            self.after(Tick::Second, 1000);
        }
        // When does what the pill shows run out?
        let now = Instant::now();
        let ends = [self.st.volume_until, self.st.toast.as_ref().map(|t| t.until), self.st.code.as_ref().map(|c| c.until), self.st.shot.map(|s| s.until)];
        if let Some(t) = ends.into_iter().flatten().filter(|t| *t > now).min() {
            self.cancel(Tick::Pill);
            self.at(Tick::Pill, t);
        }
        let dance = self.visible && !self.game && playing && !self.motion.reduced && self.screens.iter().any(|s| s.has_wave());
        if dance != self.listening {
            self.listening = dance;
            if dance {
                audio::listen(self.link.post(Msg::Levels));
            } else {
                audio::stop_listening();
                for s in &self.screens {
                    s.levels(&[0.0; 5], Duration::from_millis(250));
                }
            }
        }
    }

    fn tick(&mut self, t: Tick) {
        match t {
            Tick::Minute => {
                self.st.now = util::local_now();
                if self.st.cfg.look.schedule {
                    let was_dark = self.st.pal.dark;
                    self.look();
                    if self.st.pal.dark != was_dark {
                        self.restyle();
                    }
                }
                self.dirty |= topic::CLOCK | topic::AGENDA;
                self.power();
                self.screen_time();
                self.after(Tick::Minute, (60 - self.st.now.rem_euclid(60)) as u64 * 1000 + 20);
            }
            Tick::Second => {
                if self.st.timer.as_ref().is_some_and(|t| t.paused.is_none() && t.left().is_zero()) {
                    self.timer_done();
                }
                let media_tick = self.shown.panel.as_ref().is_some_and(|p| p.what == What::Home)
                    || (self.st.cfg.modules.live_lyrics && self.st.lyrics.is_some());
                self.dirty |= topic::TIMER
                    | if media_tick { topic::MEDIA } else { 0 }
                    | if self.st.recording.is_some() { topic::PILL } else { 0 };
            }
            Tick::Stats => {
                let top = match self.shown.panel.as_ref().map(|p| &p.what) {
                    Some(What::Widget(Island::Memory)) => Some(By::Memory),
                    Some(What::Widget(Island::Cpu)) => Some(By::Cpu),
                    // Also before its list is open: a rate needs two looks.
                    Some(What::Widget(Island::Network)) => Some(By::Network),
                    _ => None,
                };
                let _ = self.to.stats.send(top);
            }
            Tick::Pill => {
                let now = Instant::now();
                if self.st.toast.as_ref().is_some_and(|t| t.until <= now) {
                    self.st.toast = None;
                }
                if self.st.code.as_ref().is_some_and(|c| c.until <= now) {
                    self.st.code = None;
                    if self.soft && self.panel() == Some(&What::Code) {
                        self.close(false);
                    }
                }
                self.shot_expires();
                self.dirty |= topic::PILL | topic::NOTES;
            }
            Tick::Paste => self.go_on_pasting(),
            Tick::Land => self.land(),
            Tick::Level => self.level(),
            Tick::Windows => {
                self.windows();
                self.look_around();
            }
            Tick::Passing => {
                if let Some(p) = self.passing.take() {
                    let ours = self.screens.iter().any(|s| s.input == p.holder);
                    if ours && wins::foreground() == p.holder && self.shown.panel.is_none() && wins::exists(p.before) {
                        wins::activate(p.before);
                    }
                }
            }
            Tick::Haul => self.haul(),
            Tick::Look => {
                self.look_around();
                // In case nobody heard that Explorer has shown it.
                taskbar::cover();
                self.after(Tick::Look, 2000);
            }
            Tick::Cover => taskbar::cover(),
            Tick::Desk => self.desk(),
            Tick::Fold => self.desk.rest(self.motion),
            Tick::Tip => self.show_tip(),
            Tick::Unhover => {
                if self.soft && self.shown.menu.is_none() {
                    self.close(false);
                }
            }
            Tick::Reveal => {
                if let Some(s) = self.screens.iter().find(|s| s.side != Side::Here && !self.covered.contains(&s.m.id) && self.at_edge(s)) {
                    self.revealed = Some(s.m.id);
                    self.look_around();
                }
            }
            Tick::Hop => self.hop(),
            Tick::Switcher => self.open_switcher(),
            Tick::Apps => {
                self.apps_at = None;
                self.refresh_apps();
                if let Some(ms) = self.apps_again.pop() {
                    self.after(Tick::Apps, ms);
                }
            }
            Tick::Files => {
                let q = self.st.draft(Field::Search).trim().to_string();
                if self.st.cfg.search.files && q.chars().count() >= 2 {
                    jobs::files(&self.link, q);
                }
            }
            Tick::Towns => {
                let q = self.st.draft(Field::Town).trim().to_string();
                if q.chars().count() >= 2 {
                    jobs::towns(&self.link, &q);
                }
            }
            Tick::Light => {
                let _ = self.to.light.send(power::Cmd::Refresh);
            }
            Tick::Rescan => {
                if matches!(self.panel(), Some(What::Quick(Quick::Wifi | Quick::Bluetooth))) {
                    let _ = self.to.net.send(net::Cmd::Scan);
                    self.after(Tick::Rescan, 10_000);
                }
            }
            Tick::Weather => {
                if let Some(t) = &self.st.cfg.weather.town {
                    jobs::weather(&self.link, t);
                    self.after(Tick::Weather, 30 * 60_000);
                }
            }
            Tick::Calendars => {
                let urls = self.st.cfg.feeds.calendars.clone();
                if !urls.is_empty() {
                    jobs::calendars(&self.link, urls);
                    self.after(Tick::Calendars, 30 * 60_000);
                }
            }
            Tick::Github => {
                if !self.st.cfg.feeds.github.is_empty() {
                    jobs::github(&self.link, &self.st.cfg.feeds.github);
                    self.after(Tick::Github, 60 * 60_000);
                }
            }
            Tick::Limits => {
                jobs::limits(&self.link, &self.st.cfg.ai);
                self.after(Tick::Limits, if self.st.cfg.bar.order.contains(&Island::Ai) { 60_000 } else { 600_000 });
            }
            Tick::Agents if self.st.cfg.alerts.agents != Agents::Off => {
                let now = smooth_platform::agents::root().and_then(|r| smooth_platform::agents::stamp(&r));
                if now != self.agents_at {
                    self.agents_at = now;
                    jobs::agents(&self.link);
                }
                self.after(Tick::Agents, 2000);
            }
            Tick::Agents => {
                (self.agents_at, self.st.agents) = (None, None);
                self.dirty |= topic::APPS | topic::PILL;
            }
            Tick::Update => {
                if self.st.cfg.general.updates && !self.st.update.busy() {
                    crate::update::look(&self.link);
                    self.after(Tick::Update, LOOK);
                }
            }
            Tick::Clean if self.st.update.busy() || crate::update::busy() => {}
            Tick::Clean => crate::update::clean(),
            Tick::Save => self.save(),
            Tick::Restyle => self.restyle(),
            Tick::Display => {
                self.rebuild();
                if self.st.cfg.modules.desktop_icons {
                    // Explorer moves the icons too, after a while.
                    self.later(Tick::Desk, 1200);
                }
            }
            Tick::Trim => {
                if self.shown.panel.is_none() {
                    self.thin_out();
                    self.gfx.trim();
                    util::give_back();
                }
            }
            Tick::TrayClick => self.tray_click = None,
            Tick::Bluetooth => {
                if self.st.cfg.modules.bluetooth_pill && !self.game && self.st.net.bluetooth == Some(true) {
                    let _ = self.to.net.send(net::Cmd::ScanBluetooth);
                }
                if self.st.cfg.modules.bluetooth_pill {
                    self.after(Tick::Bluetooth, 15_000);
                }
            }
            Tick::Guest => self.guest(),
        }
    }

    // What the system says.

    fn event(&mut self, e: Ev) {
        if self.desk_event(&e) {
            return;
        }
        match e {
            Ev::Active(h, on) => {
                if !self.screens.iter().any(|s| s.input == h) {
                    return;
                }
                self.active = on;
                if !on && self.guest.is_some() {
                    return;
                }
                // Clicking anywhere else closes what is open.
                if !on && !self.soft && self.shown.panel.is_some() && !matches!(self.panel(), Some(What::Switcher | What::Welcome(_))) {
                    self.close(false);
                } else if !on {
                    self.close_menu();
                }
            }
            Ev::Shell(code, h) => self.shell(code, h),
            Ev::Clipboard => {
                if self.st.cfg.feeds.clipboard {
                    let _ = self.to.clips.send(());
                }
            }
            Ev::Settings(what) => {
                // SPI_SETDESKWALLPAPER
                if what == 0x14 {
                    self.wallpaper();
                }
                let look = util::system_look();
                if look != self.st.look {
                    self.st.look = look;
                    self.look();
                    self.restyle();
                    self.wallpaper();
                }
                self.after(Tick::Display, 400);
            }
            Ev::Display => self.after(Tick::Display, 400),
            Ev::Resumed => {
                self.after(Tick::Display, 800);
                self.after(Tick::Minute, 0);
                for t in [Tick::Weather, Tick::Calendars, Tick::Github] {
                    self.later(t, 8000);
                }
                let _ = self.to.net.send(net::Cmd::Refresh);
            }
            Ev::Visible(on) => {
                self.screen_time();
                self.visible = on;
                self.dirty |= topic::CLOCK;
            }
            Ev::Power => self.power(),
            Ev::Explorer => {
                // A new taskbar knows nothing about the old one, nor about our strips.
                if !self.run.trial {
                    taskbar::cover_again();
                }
                for s in &mut self.screens {
                    s.forget_strip();
                }
                self.reserve();
                self.after(Tick::Cover, 1500);
                self.later(Tick::Desk, 2500);
            }
            Ev::Ending => {
                self.screen_time();
                self.save();
            }
            Ev::Call(Call::Quit) => self.quit(),
            Ev::Call(Call::Show) => self.open(What::Settings(Page::General), None, None),
            Ev::Drop(h, files, text) => self.dropped(h, files, text),
            Ev::Drag(h, at) => self.dragged(h, at),
            Ev::Ask(h, n, a) => self.asked(h, n, a),
            e => self.input(e),
        }
    }

    fn shell(&mut self, code: u32, h: isize) {
        const ACTIVATED: [u32; 2] = [4, 0x8004];
        const FLASH: u32 = 0x8006;
        if code == FLASH && self.pass_to(h) {
            return;
        }
        if code == FLASH {
            if h != self.st.active && self.st.attention.insert(h) {
                self.dirty |= topic::APPS;
                if let Some(id) = self.st.owner.get(&h).cloned() {
                    self.poke(&id, Poke::Hop(LEAP));
                }
            }
            return;
        }
        if ACTIVATED.contains(&code) {
            self.activated();
            // Do not raise overlays over Arklight's own GPUI launcher or toast popups.
            let fg = wins::foreground();
            let own_fg = fg != 0 && wins::pid(util::hwnd(fg)) == std::process::id();
            // Nor over the menu of a tray icon.
            if !own_fg && self.guest.is_none() {
                for s in &self.screens {
                    s.raise();
                }
            }
        }
        self.after(Tick::Windows, 40);
    }
    /// Something is about to be started: its window is to have the keyboard.
    pub fn expect(&mut self, app: Option<&str>) {
        let known = self.st.wins.iter().filter(|w| !w.minimized).map(|w| w.hwnd).collect();
        let holder = wins::foreground();
        // A little earlier, see `running_since`.
        let since = SystemTime::now() - Duration::from_millis(100);
        self.passing = Some(Passing { holder, before: self.before, known, app: app.map(str::to_string), since });
        // Started from the bar, the keyboard is with another program, where somebody may go on typing.
        let ours = self.screens.iter().any(|s| s.input == holder);
        self.later(Tick::Passing, if ours { 15_000 } else { 5000 });
        wins::let_forward();
    }
    /// May this be the window that is waited for?
    fn awaited(&self, h: isize) -> bool {
        let Some(p) = &self.passing else { return false };
        p.app.as_ref().is_none_or(|app| {
            let since = wins::running_since(wins::pid(util::hwnd(h))).is_some_and(|t| t >= p.since);
            is_started(app, self.st.owner.get(&h).map(String::as_str), since)
        })
    }
    /// This is the window that was started, or one that wants to come forward and may not.
    fn pass_to(&mut self, h: isize) -> bool {
        if !self.awaited(h) {
            return false;
        }
        let Some(p) = self.passing.take() else { return false };
        self.cancel(Tick::Passing);
        // Somebody else has the keyboard by now, most likely the right one.
        let still = wins::foreground() == p.holder && h != p.holder;
        if still {
            wins::activate(h);
        }
        still
    }
    /// Let the icon of an app feel something, wherever it can be seen.
    pub fn poke(&mut self, id: &str, p: Poke) {
        for s in self.screens.iter_mut().filter(|s| s.side == Side::Here) {
            let _ = s.with(&self.st, self.motion, Slot::Bar(Island::Apps), |cx, s| s.page.poke(cx, id, p));
        }
    }
    /// The icon hops until the app has a new window, or it takes too long.
    pub fn starts(&mut self, id: &str) {
        let had = self.open_windows(id);
        self.starting.retain(|s| s.0 != id);
        // An app that is open already may only come to the front.
        self.starting.push((id.into(), had, if had > 0 { 2 } else { 8 }));
        self.later(Tick::Hop, 0);
    }
    fn open_windows(&self, id: &str) -> usize {
        self.st.tasks.iter().find(|t| t.id == id).map_or(0, |t| t.windows.len())
    }
    fn hop(&mut self) {
        let mut list = std::mem::take(&mut self.starting);
        list.retain_mut(|(id, had, left)| {
            let on = *left > 0 && self.open_windows(id) <= *had;
            if on {
                *left -= 1;
                self.poke(id, Poke::Hop(LEAP));
            }
            on
        });
        self.starting = list;
        let time = self.motion.hop();
        if !self.starting.is_empty() && !time.is_zero() {
            self.after(Tick::Hop, time.as_millis() as u64 + 40);
        }
    }
    /// Another window came to the front.
    fn activated(&mut self) {
        let front = wins::foreground();
        let h = wins::root_owner(front);
        if self.screens.iter().any(|s| s.input == h) || h == 0 {
            return;
        }
        // Some windows are listed although they belong to another one, so both count.
        for w in [h, front] {
            if self.recent.first() != Some(&w) {
                self.recent.retain(|r| *r != w);
                self.recent.insert(0, w);
                self.recent.truncate(64);
            }
        }
        if self.st.active != h {
            self.screen_time();
            self.st.active = h;
            self.st.attention.remove(&h);
            self.dirty |= topic::APPS;
        }
        self.used.0 = self.st.owner.get(&h).cloned().unwrap_or_default();
    }

    /// The open windows for Alt+Tab, and which of them comes first.
    pub fn windows_by_use(&self, back: bool) -> (Vec<isize>, usize) {
        let seen: Vec<Seen> = self.st.wins.iter().map(seen).collect();
        let order = by_use(&seen, &self.recent);
        let front = wins::foreground();
        let in_use = order.first().is_some_and(|h| *h == front || *h == wins::root_owner(front));
        let first = first_choice(order.len(), in_use, back);
        (order, first)
    }
    /// The window that has the keyboard, itself or through a dialog of it. None while a panel of ours or the launcher has it.
    pub fn in_use(&self) -> Option<isize> {
        let front = wins::foreground();
        [front, wins::root_owner(front)].into_iter().find(|h| self.st.wins.iter().any(|w| w.hwnd == *h))
    }
    /// What a click on something that stands for these windows does.
    pub fn click_on(&self, windows: &[isize], in_use: Option<isize>) -> Click {
        let seen: Vec<Seen> = self.st.wins.iter().filter(|w| windows.contains(&w.hwnd)).map(seen).collect();
        on_click(&seen, &self.recent, in_use)
    }

    pub fn message(&mut self, m: Msg) {
        let st = &mut self.st;
        match m {
            Msg::Key(k) => self.key(k),
            Msg::Track(t) => {
                let new = t.as_ref().and_then(|t| t.cover.clone());
                match new {
                    Some(p) => {
                        if !st.cover.as_ref().is_some_and(|c| std::sync::Arc::ptr_eq(&c.0, &p)) {
                            let tint = smooth_core::color::accent(&p.rgba());
                            st.cover = Some((p.clone(), Bitmap::new(p.w, p.h, p.bgra.clone()), tint));
                        }
                    }
                    None => st.cover = None,
                }
                let next_key = t
                    .as_ref()
                    .map(|tr| format!("{}|{}", tr.title.trim(), tr.artist.trim()))
                    .unwrap_or_default();
                let mut fetch = None;
                if next_key != st.lyrics_key {
                    st.lyrics_key = next_key.clone();
                    st.lyrics = None;
                    if let Some(tr) = t.as_ref().filter(|tr| st.cfg.modules.live_lyrics && !tr.title.trim().is_empty()) {
                        fetch = Some((next_key, tr.title.clone(), tr.artist.clone(), tr.duration));
                    }
                }
                st.track = t;
                if let Some((key, title, artist, duration)) = fetch {
                    jobs::lyrics(&self.link, key, title, artist, duration);
                }
                self.dirty |= topic::MEDIA;
            }
            Msg::Levels(v) => {
                st.levels = v;
                for s in self.screens.iter().filter(|s| s.has_wave()) {
                    s.levels(&v, Duration::from_millis(60));
                }
            }
            Msg::Sound(s) => {
                // While a slider is being dragged it knows better.
                let mine = matches!(&self.grab, crate::input::Grab::Slide(Slide::Volume | Slide::App(_), ..));
                if !mine && st.sound != s {
                    st.sound = s;
                    self.dirty |= topic::SOUND;
                }
            }
            Msg::Net(n) => {
                let mut bt_toasts: Vec<(String, String)> = Vec::new();
                if n.bluetooth != Some(true) {
                    self.bt_seen.clear();
                    self.bt_ready = false;
                    self.bt_low_warned.clear();
                } else if !n.devices.is_empty() || self.bt_ready {
                    if !self.bt_ready {
                        self.bt_seen = n.devices.iter().map(|d| (d.name.clone(), (d.connected, d.battery))).collect();
                        for d in &n.devices {
                            if d.connected && d.battery.is_some_and(|b| b <= 15) {
                                self.bt_low_warned.insert(d.name.clone());
                            }
                        }
                        self.bt_ready = true;
                    } else {
                        if self.st.cfg.modules.bluetooth_pill && !self.quiet() && !self.game {
                            bt_toasts = bluetooth_alerts(&self.bt_seen, &n.devices, &mut self.bt_low_warned);
                        }
                        self.bt_seen = n.devices.iter().map(|d| (d.name.clone(), (d.connected, d.battery))).collect();
                    }
                }
                if self.st.net != n {
                    self.st.net = n;
                    self.dirty |= topic::NET;
                }
                for (title, body) in bt_toasts {
                    self.say(&title, &body);
                }
            }
            Msg::Screens(v) => {
                if !matches!(&self.grab, crate::input::Grab::Slide(Slide::Brightness(_), ..)) {
                    st.screens = v;
                    self.dirty |= topic::SOUND;
                }
            }
            Msg::InUse(v) => {
                st.in_use = v;
                self.dirty |= topic::PRIVACY;
            }
            Msg::Notes(e) => self.notes(e),
            Msg::Tray(e) => self.tray(e),
            Msg::Windows(wins::Change::List) => self.after(Tick::Windows, 40),
            Msg::Windows(wins::Change::Moved) => self.after(Tick::Look, 60),
            Msg::Windows(wins::Change::Taskbar) => {
                if !self.run.trial {
                    taskbar::cover();
                    self.after(Tick::Cover, 300);
                }
            }
            Msg::Stats(s, top) => {
                st.cpu.push_back(s.cpu);
                st.traffic.push_back((s.down as f32, s.up as f32));
                while st.cpu.len() > 60 {
                    st.cpu.pop_front();
                }
                while st.traffic.len() > 60 {
                    st.traffic.pop_front();
                }
                st.stats = s;
                if let Some(t) = top {
                    // Nothing moves under a pointer that is about to end something.
                    self.st.top = if self.st.ending.is_some() || self.on_end_button() { in_order_of(&self.st.top, t) } else { t };
                    if self.st.ending.as_ref().is_some_and(|e| self.st.top.iter().all(|p| p.exe != *e)) {
                        self.st.ending = None;
                    }
                }
                self.dirty |= topic::STATS;
            }
            Msg::NotEnded(exe) => {
                let name = st.app_name(&exe);
                self.say(tr("Windows did not allow it"), &name);
            }
            Msg::Copied(c) => self.copied(c),
            Msg::Dragged => self.drag_on(),
            Msg::Taken(yes) => self.taken(yes),
            Msg::Desk(i) => self.desk_read(i),
            // Explorer needs a moment to give a new one its place.
            Msg::DeskChanged => self.later(Tick::Desk, 350),
            Msg::DeskMenu => {
                self.desk.menu = false;
                self.later(Tick::Fold, crate::desk::LINGER);
                self.later(Tick::Desk, 350);
            }
            Msg::Icon(k, p) => {
                // Whatever is still in use will be asked for again.
                if st.icons.borrow().len() > 500 {
                    st.icons.borrow_mut().retain(|k, _| k.starts_with("tray:"));
                }
                st.icons.borrow_mut().insert(k, p.map(|p| Bitmap::new(p.w, p.h, p.bgra)));
                self.dirty |= topic::ICONS;
            }
            Msg::Apps(v) => {
                if st.apps == v {
                    return;
                }
                let gone: Vec<String> = st.apps.iter().map(|a| a.id.clone()).filter(|id| !v.iter().any(|a| a.id == *id)).collect();
                if !gone.is_empty() {
                    let mut icons = st.icons.borrow_mut();
                    for id in &gone {
                        icons.remove(id);
                    }
                    self.dirty |= topic::ICONS;
                }
                st.apps = v;
                self.mend_pins();
                self.windows();
                self.refresh_search();
                self.dirty |= topic::APPS | topic::SEARCH;
            }
            Msg::AppsChanged => {
                self.apps_changed(1200);
            }
            Msg::NotStarted(id, why) => {
                self.starting.retain(|s| s.0 != id);
                let name = self.st.app_name(&id);
                self.say(&tr("{} did not start").replace("{}", &name), &why);
            }
            Msg::Uninstalled(_, name, Err(e)) => self.say(&format!("{}: {name}", tr("That did not work")), &e),
            Msg::Uninstalled(id, name, Ok(())) => {
                st.apps.retain(|a| a.id != id);
                st.icons.borrow_mut().remove(&id);
                let start = st.cfg.bar.start_pins.clone().filter(|v| v.contains(&id));
                let bar = Some(st.pins().to_vec()).filter(|v| v.contains(&id));
                if start.is_some() || bar.is_some() {
                    let without = |v: Vec<String>| v.into_iter().filter(|p| *p != id).collect::<Vec<_>>();
                    let (start, bar) = (start.map(without), bar.map(without));
                    self.set(|c| {
                        c.bar.start_pins = start.or(c.bar.start_pins.take());
                        c.bar.pins = bar.or(c.bar.pins.take());
                    });
                }
                self.windows();
                self.refresh_search();
                self.dirty |= topic::APPS | topic::SEARCH | topic::ICONS;
                // Its shortcut may go a moment later, so rescan once it has settled.
                self.apps_changed(2000);
                self.say(&tr("{} is uninstalled").replace("{}", &name), "");
            }
            Msg::Pins(v) => {
                st.taskbar_pins = v.iter().map(|p| p.id.clone()).collect();
                st.shortcuts = v;
                self.mend_pins();
                self.windows();
            }
            Msg::Name(exe, name) => {
                st.names.insert(exe, name);
                self.dirty |= topic::APPS | topic::STATS;
            }
            Msg::Recent(v) => {
                st.recent = v;
                self.dirty |= topic::SEARCH;
            }
            Msg::Files(q, v) => {
                if st.draft(Field::Search).trim() == q {
                    st.results.retain(|h| !matches!(h.icon, IconRef::File(_)));
                    st.results.extend(v.iter().map(crate::search::file_hit));
                    crate::search::sort(&mut st.results);
                    self.dirty |= topic::SEARCH;
                }
            }
            Msg::Weather(w) => match w {
                Some(w) => {
                    st.weather = Some(w);
                    self.dirty |= topic::WEATHER;
                }
                // Perhaps there is no network yet.
                None => self.later(Tick::Weather, 60_000),
            },
            Msg::Towns(v) => {
                st.towns = v;
                self.dirty |= topic::VIEW;
            }
            Msg::Events(v) => {
                st.events = v;
                self.dirty |= topic::AGENDA;
            }
            Msg::Github(v) => {
                st.github = v;
                self.dirty |= topic::GITHUB;
            }
            Msg::Limits(accounts, found) => {
                if st.accounts != accounts || st.found != found {
                    (st.accounts, st.found) = (accounts, found);
                    self.dirty |= topic::LIMITS;
                }
                self.limits();
            }
            Msg::Release(a) => self.newest(a),
            Msg::Fetched(v) => {
                if st.update.busy() {
                    st.update.stage = Stage::Fetching(v);
                    self.dirty |= topic::UPDATE;
                }
            }
            Msg::Updated(Ok(())) => {
                st.update.stage = Stage::Ready;
                self.dirty |= topic::UPDATE;
                self.keep_timer();
                self.quit();
            }
            Msg::Updated(Err(e)) => {
                if self.panel() != Some(&What::Update) {
                    self.say(tr("That did not work"), &e);
                }
                self.st.update.stage = Stage::Failed(e);
                self.dirty |= topic::UPDATE;
            }
            Msg::Agents(now) => {
                if now != st.agents {
                    self.agents(now);
                }
            }
            Msg::Wallpaper(small, accent, blurred) => {
                st.wallpaper = Some(Bitmap::new(small.w, small.h, small.bgra));
                self.walls = blurred.into_iter().map(|(id, p)| (id, Bitmap::new(p.w, p.h, p.bgra))).collect();
                let accent = accent.unwrap_or(smooth_core::color::rgb(0x7aa2f7));
                let glass = !self.walls.is_empty();
                if accent != st.accent || glass {
                    st.accent = accent;
                    self.look();
                    self.restyle();
                }
                self.dirty |= topic::WALL;
            }
            Msg::Wallpapers(v) => {
                st.wallpapers = v;
                self.dirty |= topic::WALL;
            }
            Msg::ChosenIcon(id, path) => self.set(move |c| {
                c.bar.icons.insert(id.clone(), path.clone());
            }),
            Msg::Picked(p) => self.picked(p),
            Msg::Snipped { path, saved_as } => {
                let name = path
                    .as_deref()
                    .and_then(|p| std::path::Path::new(p).file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if saved_as {
                    self.say("Screenshot saved", &name);
                } else if !self.st.cfg.modules.screenshot_flyin
                    || !self.st.cfg.alerts.shots
                    || !self.st.cfg.modules.rich_clipboard
                    || !self.st.cfg.feeds.clipboard
                {
                    self.say("Screenshot copied", &name);
                }
            }
            Msg::SnipNotSaved { copied, kept } => {
                let now = match (copied, kept) {
                    (true, true) => "It is on your clipboard and in your Screenshots folder",
                    (true, false) => "It is on your clipboard",
                    (false, true) => "It is in your Screenshots folder",
                    (false, false) => "It could not be kept anywhere, please take it again",
                };
                self.say("Could not save the screenshot there", now);
            }
            Msg::OcrDone(res) => match res {
                Ok(text) => {
                    let lines = text.lines().filter(|l| !l.trim().is_empty()).count().max(1);
                    let preview: String = text.lines().next().unwrap_or("").chars().take(64).collect();
                    let title = if lines == 1 { "OCR copied (1 line)".into() } else { format!("OCR copied ({lines} lines)") };
                    self.say(&title, &preview);
                }
                Err(e) => self.say("OCR could not extract text", &e),
            },
            Msg::Downloaded(path) => self.offer_download(path),
            Msg::Lyrics(key, synced) => {
                if st.lyrics_key == key {
                    st.lyrics = synced;
                    self.dirty |= topic::MEDIA;
                }
            }
            Msg::SuiteStatus(list) => {
                st.suite = list;
                self.dirty |= topic::VIEW;
            }
            Msg::SuiteInstalled(id, res) => {
                st.suite_busy.remove(&id);
                match res {
                    Ok(msg) => self.say("Rust Suite", &msg),
                    Err(e) => self.say("Suite install failed", &e),
                }
                self.dirty |= topic::VIEW;
            }
            Msg::Muse(m) => {
                if st.muse != m {
                    st.muse = m;
                    self.dirty |= topic::MUSE | topic::PILL;
                    self.publish_snapshot();
                }
            }
            Msg::TextPadDone { stash_id, text, paste_to } => {
                self.text_pad_done(stash_id, text, paste_to);
                self.publish_snapshot();
            }
            Msg::Recording(info) => {
                self.st.recording = info;
                self.dirty |= topic::PILL;
                self.publish_snapshot();
            }
            Msg::Recorded(res) => match res {
                Ok(path) => {
                    let name = std::path::Path::new(&path)
                        .file_name()
                        .map_or_else(|| "Recording".into(), |n| n.to_string_lossy().into_owned());
                    if self.st.cfg.modules.downloads_flyin {
                        self.offer_download(path);
                    } else {
                        self.keep(StashKind::Files(vec![path]));
                        self.say("Recording saved & copied", &name);
                    }
                    self.publish_snapshot();
                }
                Err(e) => self.say("Recording failed", &e),
            },
            Msg::WidgetMoved { id, x, y } => {
                self.set(move |c| {
                    c.widgets.positions.insert(id, (x, y));
                });
            }
            Msg::WidgetClosed(id) => {
                self.set(move |c| match id.as_str() {
                    "clock" => c.widgets.clock = false,
                    "media" => c.widgets.media = false,
                    "vitals" => c.widgets.vitals = false,
                    "ai" => c.widgets.ai = false,
                    _ => {}
                });
            }
            Msg::WidgetTogglePin => {
                let next = !self.st.cfg.widgets.pin_on_top;
                self.set(move |c| c.widgets.pin_on_top = next);
                self.say(
                    "Desktop Widgets",
                    if next { "Pinned always-on-top" } else { "Resting on desktop" },
                );
            }
            Msg::Bridge(cmd) => {
                self.handle_bridge(cmd);
                self.publish_snapshot();
            }
        }
    }

    // The desktop around.

    /// Everything about how it looks: language, colours, motion.
    pub fn look(&mut self) {
        let (cfg, sys) = (&self.st.cfg, self.st.look);
        smooth_core::i18n::set_polish(match cfg.general.language {
            Lang::Auto => sys.polish,
            Lang::En => false,
            Lang::Pl => true,
        });
        let dark = if cfg.look.material == Material::Oled {
            true
        } else if cfg.look.schedule {
            smooth_core::config::scheduled_dark(self.st.now, cfg.look.day_hour, cfg.look.night_hour)
        } else {
            match cfg.look.theme {
                Theme::Dark => true,
                Theme::Light => false,
                Theme::Auto => sys.dark,
            }
        };
        let accent = Color::parse(&cfg.look.accent).unwrap_or(self.st.accent);
        self.motion = Motion {
            style: if cfg.look.style == MotionStyle::Calm { Style::Calm } else { Style::Springy },
            speed: match cfg.look.speed {
                MotionSpeed::Relaxed => Speed::Relaxed,
                MotionSpeed::Normal => Speed::Normal,
                MotionSpeed::Snappy => Speed::Snappy,
            },
            reduced: !sys.animations,
        };
        let mut pal = match cfg.look.material {
            Material::LiquidGlass => Palette::new(dark, accent, cfg.look.tint),
            Material::Matte => {
                let mut p = Palette::new(dark, accent, cfg.look.tint.max(0.82));
                p.rim = if dark { Color::WHITE.alpha(0.09) } else { Color::BLACK.alpha(0.09) };
                p
            }
            Material::Oled => {
                let mut p = Palette::new(true, accent, 0.95);
                p.solid = rgb(0x000000);
                p.tint = (rgb(0x000000).alpha(0.96), rgb(0x000000).alpha(0.98));
                p.card = Color::WHITE.alpha(0.05);
                p.well = Color::WHITE.alpha(0.045);
                p.rim = Color::WHITE.alpha(0.14);
                p
            }
            Material::CrispPixel => {
                let mut p = Palette::new(dark, accent, 0.92);
                p.rim = if dark { accent.alpha(0.45) } else { accent.alpha(0.55) };
                p.line = if dark { Color::WHITE.alpha(0.16) } else { Color::BLACK.alpha(0.14) };
                p
            }
        };
        if cfg.look.material == Material::Oled {
            pal.dark = true;
        }
        self.st.pal = pal;
    }
    /// Without transparency in Windows there is nothing to blur.
    pub fn solid(&self) -> bool {
        !self.st.look.transparency
            || self.st.cfg.look.glass == Glass::Solid
            || matches!(self.st.cfg.look.material, Material::Oled | Material::CrispPixel)
    }
    pub fn restyle(&mut self) {
        let solid = self.solid();
        for s in &mut self.screens {
            let wall = self.walls.get(&s.m.id).filter(|_| self.st.cfg.look.glass == Glass::Wallpaper);
            let _ = s.restyle(&self.st, self.motion, solid, wall);
        }
        if self.desk.on() {
            self.desk_build();
        }
        self.dirty = topic::ALL;
    }
    pub fn wallpaper(&self) {
        let v = if self.st.cfg.look.glass == Glass::Wallpaper { self.screens.iter().map(|s| (s.m.id, s.m.x, s.m.y, s.m.w, s.m.h)).collect() } else { vec![] };
        let main = self.screens.first().map_or((0, 0), |s| (s.m.x + s.m.w / 2, s.m.y + s.m.h / 2));
        jobs::wallpaper(&self.link, main, v);
    }

    fn monitors(&self) -> Vec<util::Monitor> {
        let all = util::monitors();
        match self.run.screens {
            0 if self.st.cfg.bar.all_screens => all,
            0 => all.into_iter().take(1).collect(),
            bits => all.into_iter().enumerate().filter(|(n, _)| bits >> n & 1 == 1).map(|m| m.1).collect(),
        }
    }
    fn build(&mut self) -> Result<()> {
        self.screens.clear();
        for m in self.monitors() {
            self.screens.push(Overlay::new(&self.gfx, &self.st, &m)?);
        }
        for s in &self.screens {
            crate::drop::accept(s.input);
        }
        self.st.monitor = self.screens.first().map_or(0, |s| s.m.id);
        let px = if self.screens.iter().any(|s| s.scale > 1.55) { 96 } else { 64 };
        if crate::icons::SIZE.swap(px, Relaxed) != px {
            self.st.icons.borrow_mut().retain(|k, _| k.starts_with("tray:"));
        }
        self.restyle();
        self.reserve();
        Ok(())
    }
    /// Screens came, went or changed size.
    fn rebuild(&mut self) {
        let same = {
            let now = self.monitors();
            now.len() == self.screens.len() && now.iter().zip(&self.screens).all(|(a, b)| *a == b.m)
        };
        if same {
            if self.gfx.recover() {
                self.restyle();
            }
            return;
        }
        self.start_over();
        let _ = self.to.light.send(power::Cmd::Refresh);
    }
    pub fn start_over(&mut self) {
        (self.shown, self.hover, self.pointer, self.focus) = (Shown::default(), None, None, None);
        self.grab = crate::input::Grab::None;
        self.gfx.recover();
        if self.build().is_ok() {
            if self.failed >= GIVE_BACK {
                self.take_over();
            }
            self.failed = 0;
        } else {
            self.after(Tick::Display, 2000);
            self.failed += 1;
            if self.failed == GIVE_BACK && !self.run.trial {
                // Nothing to show, so nobody should have to do without the real one.
                self.release_keys();
                tray::stop();
                taskbar::give_back(Duration::ZERO);
            }
        }
        self.wallpaper();
        self.look_around();
    }

    /// Leave the keys to Windows. If that happens in the middle of Alt+Tab, nobody hears that Alt is released, and what was
    /// chosen from would still be there the next time.
    fn release_keys(&mut self) {
        self.end_switch();
        keys::stop();
    }
    /// Hide the taskbar, take the keys: whatever the settings say.
    pub fn take_over(&mut self) {
        let g = &self.st.cfg.general;
        let m = &self.st.cfg.modules;
        let on = !self.run.trial;
        let win_tap = on && g.win_key;
        let bar_apps = on && g.win_key && m.bar;
        let quick = on && g.win_key && m.quick_settings;
        let alt_tab = on && g.alt_tab && m.alt_tab;
        let volume = on && g.media_keys && m.pill;
        let clips = on && g.clips_key && m.rich_clipboard && self.st.cfg.feeds.clipboard;
        let snip = on && m.screenshot_flyin;
        let snip_capture = on && m.replace_printscreen;
        let ocr_capture = on && (m.replace_printscreen || g.win_key);
        let drop_shelf = on && m.drop_shelf;
        let scratchpad = on && g.win_key && self.has_launcher();
        let record_capture = on && (m.replace_printscreen || g.win_key);
        let stay_on_top = on && g.win_key;
        let downloads_flyin = m.downloads_flyin;
        let replace = m.replace_taskbar;
        keys::WIN_TAP.store(win_tap, Relaxed);
        keys::BAR_APPS.store(bar_apps, Relaxed);
        keys::QUICK.store(quick, Relaxed);
        keys::ALT_TAB.store(alt_tab, Relaxed);
        keys::VOLUME.store(volume, Relaxed);
        keys::CLIPS.store(clips, Relaxed);
        keys::SNIP_WATCH.store(snip, Relaxed);
        keys::SNIP_CAPTURE.store(snip_capture, Relaxed);
        keys::OCR_CAPTURE.store(ocr_capture, Relaxed);
        keys::DROP_SHELF.store(drop_shelf, Relaxed);
        keys::SCRATCHPAD.store(scratchpad, Relaxed);
        keys::RECORD_CAPTURE.store(record_capture, Relaxed);
        keys::STAY_ON_TOP.store(stay_on_top, Relaxed);
        if on && !self.game && (win_tap || bar_apps || quick || alt_tab || volume || clips || snip || snip_capture || ocr_capture || drop_shelf || scratchpad || record_capture || stay_on_top) {
            keys::start(self.link.post(Msg::Key));
        } else {
            self.release_keys();
        }
        if downloads_flyin && !self.run.hands_off {
            os::downloads::watch(self.link.post(Msg::Downloaded));
        } else {
            os::downloads::stop();
        }
        if on && replace {
            crate::guard::start();
            taskbar::hide();
            self.after(Tick::Cover, 500);
            // Better before there is a tray host of ours in between, but not at any price.
            taskbar::finish(Duration::from_millis(300));
            tray::start(self.link.post(Msg::Tray));
        } else if on {
            tray::stop();
            taskbar::give_back(Duration::from_millis(300));
            self.st.tray.clear();
        }
        self.reserve();
    }
    /// Keep maximised windows off the bar, or keep an eye on whether they reach it.
    fn reserve(&mut self) {
        let c = &self.st.cfg;
        wins::FOLLOW.store(c.bar.hide == Hide::Covered, Relaxed);
        let on = c.bar.reserve_space && c.bar.hide == Hide::Never && c.modules.replace_taskbar && !self.run.trial;
        for s in &mut self.screens {
            s.reserve(&self.st, on);
        }
    }

    pub fn refresh_apps(&mut self) {
        if self.apps_at.is_none_or(|t| t.elapsed().as_secs() > 600) {
            self.apps_at = Some(Instant::now());
            jobs::apps(&self.link);
        }
    }
    /// Look at the apps again in `ms`, and twice more: Windows takes some seconds to put a new shortcut into its own
    /// list, or to drop one, and does not say when it has.
    fn apps_changed(&mut self, ms: u64) {
        self.apps_at = None;
        self.apps_again = vec![10_000, 4000];
        self.later(Tick::Apps, ms);
    }
    fn refresh_search(&mut self) {
        if self.panel() != Some(&What::Start) {
            return;
        }
        let q = self.st.draft(Field::Search).to_string();
        if q.trim().is_empty() {
            return;
        }
        self.st.results = crate::search::refresh(&self.st, &q, &self.st.results);
        self.st.selected = self.st.selected.min(self.st.results.len().saturating_sub(1));
    }

    /// Exchange pins that cannot be started for the apps they stand for.
    fn mend_pins(&mut self) {
        let st = &mut self.st;
        let apps: Vec<(&str, &str)> = st.apps.iter().map(|a| (a.id.as_str(), a.target.as_str())).collect();
        let mend = |v: &[String]| smooth_core::tasks::mend(v, &st.shortcuts, &apps);
        let (bar, start) = (st.cfg.bar.pins.as_deref().map(mend), st.cfg.bar.start_pins.as_deref().map(mend));
        st.taskbar_pins = mend(&st.taskbar_pins);
        self.set(|c| (c.bar.pins, c.bar.start_pins) = (bar, start));
    }

    /// Read the list of windows and match them with apps.
    pub fn windows(&mut self) {
        let list = self.lister.list();
        let st = &mut self.st;
        let apps: Vec<(&str, &str)> = st.apps.iter().map(|a| (a.id.as_str(), a.target.as_str())).collect();
        let mut owner = HashMap::new();
        for w in &list {
            let own = smooth_core::tasks::own_shortcut(&w.aumid, &st.shortcuts, &apps).map(str::to_string);
            let app = || smooth_core::tasks::match_app(&w.aumid, &w.exe, &apps).map(|i| st.apps[i].id.clone());
            let id = own.or_else(app).unwrap_or_else(|| {
                // A pinned program that is not in the app list goes by its path.
                if !w.exe.is_empty() {
                    w.exe.clone()
                } else {
                    w.aumid.clone()
                }
            });
            owner.insert(w.hwnd, id);
        }
        let pairs: Vec<(isize, String)> = list.iter().map(|w| (w.hwnd, owner[&w.hwnd].clone())).collect();
        let pins = st.pins().to_vec();
        if st.cfg.bar.pins.is_none() && self.pins_were != pins {
            // The taskbar's pins arrive after the first look at the windows, and again with better ids. An arrangement
            // of one's own is in the settings.
            smooth_core::tasks::pins_first(&mut st.order, &pins);
            self.pins_were.clone_from(&pins);
        }
        let tasks = smooth_core::tasks::arrange(&mut st.order, &pins, &pairs, &st.cfg.bar.hidden_apps);
        for id in owner.values() {
            if id.contains(":\\") && !st.apps.iter().any(|a| a.id == *id) && !st.names.contains_key(id) {
                st.names.insert(id.clone(), util::file_stem(id));
                jobs::describe(&self.link, id.clone());
            }
        }
        if tasks != st.tasks || list != st.wins {
            self.dirty |= topic::APPS;
        }
        st.attention.retain(|h| owner.contains_key(h));
        (st.wins, st.owner, st.tasks) = (list, owner, tasks);
        self.activated();
        if let Some(p) = &self.passing {
            let new = |w: &&wins::Win| !w.minimized && !p.known.contains(&w.hwnd) && self.awaited(w.hwnd);
            if let Some(h) = self.st.wins.iter().find(new).map(|w| w.hwnd) {
                self.pass_to(h);
            }
        }
    }

    /// Step aside on screens where something covers everything; let go of the keys during games.
    pub fn look_around(&mut self) {
        self.desk.settle();
        let front = wins::foreground();
        let mut covered: Vec<isize> = vec![];
        self.reached.clear();
        for s in &self.screens {
            let reaches = |w: &wins::Win| !w.minimized && wins::reaches(w.hwnd, s.m.id, s.area(&self.st));
            if self.st.cfg.bar.hide == Hide::Covered && self.st.wins.iter().any(reaches) {
                self.reached.push(s.m.id);
            }
            // What is in front on that screen decides, not only what has the keyboard.
            let top = self.st.wins.iter().find(|w| w.monitor == s.m.id && !w.minimized).map(|w| w.hwnd);
            if [Some(front), top].into_iter().flatten().any(|h| wins::fullscreen(h) == Some(s.m.id)) {
                covered.push(s.m.id);
            }
        }
        let game = self.st.cfg.games.step_aside && !covered.is_empty() && {
            let exe = self.st.wins.iter().find(|w| w.hwnd == front).map(|w| w.exe.to_lowercase()).unwrap_or_default();
            let known = exe.contains("\\steamapps\\common\\") || self.st.cfg.games.exes.iter().any(|e| exe.ends_with(&e.to_lowercase()));
            wins::fullscreen(front).is_some() && known || wins::game_running()
        };
        if game != self.game {
            self.game = game;
            if game {
                self.close(false);
                self.release_keys();
            } else {
                self.take_over();
            }
            for s in &self.screens {
                s.vanish(game);
            }
            self.dirty |= topic::CLOCK;
        }
        if let Some(m) = self.revealed {
            // Shown by the pointer at the edge; hidden again once the pointer is elsewhere.
            let near = !covered.contains(&m) && self.screens.iter().any(|s| s.m.id == m && self.near(s));
            let busy = self.shown.panel.is_some() || self.shown.menu.is_some() || !matches!(self.grab, crate::input::Grab::None);
            if !near && !busy {
                self.revealed = None;
            } else {
                self.after(Tick::Look, 400);
            }
        }
        self.covered = covered;
        self.aside();
    }
    /// Show as much of the bar on each screen as is wanted there.
    pub fn aside(&mut self) {
        for n in 0..self.screens.len() {
            let id = self.screens[n].m.id;
            let full = self.covered.contains(&id);
            self.screens[n].keep_off(&self.st, full);
            let s = &self.screens[n];
            let away = full || self.st.cfg.bar.hide == Hide::Always || self.reached.contains(&id);
            // It does not leave from under the pointer, except for something that is full screen.
            if away && !full && s.side == Side::Here && self.revealed.is_none() && self.near(s) {
                self.revealed = Some(id);
                self.after(Tick::Look, 400);
            }
            let s = &self.screens[n];
            let panel = self.shown.panel.as_ref().filter(|p| p.monitor == id).map(|p| in_the_middle(&p.what));
            let cargo = self.shown.cargo.as_ref().is_some_and(|c| s.concerns(c)) || self.taking.as_ref().is_some_and(|t| s.touches(t.size, t.at));
            let menu = self.shown.menu.as_ref().is_some_and(|p| p.monitor == id);
            // The card of a screenshot is the pill still, and the rest of the bar stays away.
            let shot = panel.is_some() && self.panel() == Some(&What::Shot);
            // Nor does the pill, while it is pointed at.
            let pointed = s.side == Side::Pill && matches!(self.hover, Some((w, Slot::Bar(Island::Pill), _)) if w == s.input);
            let middle = panel == Some(true) || cargo || self.shown.picker.as_ref().is_some_and(|p| p.monitor == id);
            let used = panel == Some(false) && !shot || panel.is_none() && menu;
            let side = match (self.st.cfg.modules.bar, self.st.cfg.modules.pill) {
                (false, false) => {
                    if used {
                        Side::Here
                    } else if middle {
                        Side::Panel
                    } else {
                        Side::Gone
                    }
                }
                (false, true) => {
                    if used {
                        Side::Here
                    } else if middle {
                        Side::Panel
                    } else if full && !self.news(true) {
                        Side::Gone
                    } else {
                        Side::Pill
                    }
                }
                (true, _) => Side::of(Scene {
                    away,
                    revealed: self.revealed == Some(id),
                    used,
                    middle,
                    news: self.st.cfg.modules.pill && (pointed || shot || self.news(full)),
                }),
            };
            if s.side != side {
                let from = self.along(&self.screens[n]);
                self.screens[n].step_aside(&self.st, self.motion, side, from);
                self.dirty |= topic::CLOCK;
            }
            if pointed {
                self.after(Tick::Look, 400);
            }
        }
    }
    /// Has the pill something to say that is worth coming out for? Over a video only the volume is.
    fn news(&self, full: bool) -> bool {
        let (st, now) = (&self.st, Instant::now());
        let secs = Duration::from_secs(st.cfg.alerts.seconds as u64);
        // A code is offered for longer than anyone wants the pill in the way.
        let code = st.code.as_ref().is_some_and(|c| c.until > now && (c.copied || c.until - now + secs > CODE));
        let shot = st.shot.is_some_and(|s| s.until > now);
        st.recording.is_some() || st.volume_until.is_some_and(|t| t > now) || !full && (shot || st.toast.as_ref().is_some_and(|t| t.until > now) || code)
    }
    /// Where the pointer is on the desktop. Automatic checks only pretend to have one.
    pub fn pointer(&self) -> (i32, i32) {
        if self.run.hands_off {
            self.last
        } else {
            util::cursor()
        }
    }
    /// How far the pointer is from the edge the bar is at, if it is on that screen.
    pub fn depth(&self, s: &Overlay) -> Option<i32> {
        let (x, y) = self.pointer();
        (util::monitor_at(x, y) == s.m.id).then_some(if self.st.cfg.bar.edge == Edge::Bottom { s.m.y + s.m.h - y } else { y - s.m.y })
    }
    /// Where along the bar the pointer is, if it is on that screen.
    fn along(&self, s: &Overlay) -> Option<f32> {
        let (x, y) = self.pointer();
        (util::monitor_at(x, y) == s.m.id).then(|| s.point(x - s.m.x, 0).0)
    }
    pub fn at_edge(&self, s: &Overlay) -> bool {
        self.depth(s).is_some_and(|d| (d as f32) <= (6.0 * s.scale).max(4.0))
    }
    fn near(&self, s: &Overlay) -> bool {
        self.depth(s).is_some_and(|d| (d as f32) < 80.0 * s.scale)
    }

    fn power(&mut self) {
        let b = power::battery();
        if b != self.st.battery {
            self.st.battery = b;
            self.dirty |= topic::POWER;
        }
    }
    /// Give the time since the last look to the app that was in front, unless nobody was there.
    fn screen_time(&mut self) {
        let now = util::now();
        let secs = now - self.used.1;
        self.used.1 = now;
        if self.visible && (1..=300).contains(&secs) && util::idle_seconds() < 180 && !self.used.0.is_empty() {
            let id = self.used.0.clone();
            self.st.screen.add(self.st.today(), &id, secs);
            self.unsaved.screen = true;
            self.after(Tick::Save, 60_000);
            self.dirty |= topic::SCREEN;
        }
    }

    // Panels.

    pub fn panel(&self) -> Option<&What> {
        self.shown.panel.as_ref().map(|p| &p.what)
    }
    /// The screen to open something on when nobody said which.
    pub fn here(&self) -> isize {
        let (x, y) = util::cursor();
        let m = util::monitor_at(x, y);
        if self.screens.iter().any(|s| s.m.id == m) {
            m
        } else {
            self.st.monitor
        }
    }
    pub fn screen(&self, id: isize) -> Option<&Overlay> {
        self.screens.iter().find(|s| s.m.id == id)
    }

    /// Open a panel. `from`: what it belongs to; found out when not given.
    pub fn open(&mut self, what: What, monitor: Option<isize>, from: Option<Rect>) {
        self.close_menu();
        self.cancel(Tick::Unhover);
        self.guest = None;
        // A screen that has just lost its bar cannot show anything.
        let monitor = monitor.filter(|m| self.screen(*m).is_some()).unwrap_or_else(|| match &self.shown.panel {
            Some(p) => p.monitor,
            None => self.here(),
        });
        let island = match &what {
            What::Widget(i) => *i,
            What::Weather | What::Quick(_) => Island::Status,
            What::Windows(_) => Island::Apps,
            _ => Island::Pill,
        };
        let from = from.or_else(|| {
            let s = self.screen(monitor)?;
            s.island(island).or_else(|| s.island(Island::Pill))
        });
        let fresh = self.panel() != Some(&what);
        let was = std::mem::take(&mut self.soft);
        self.shown.panel = Some(Panel { what: what.clone(), monitor, from: from.unwrap_or(rect(0.0, 0.0, 0.0, 0.0)) });
        self.passing = None;
        self.shown.tip = None;
        self.st.monitor = monitor;
        self.focus = None;
        self.set_field(None);
        if fresh || was {
            self.prepare(&what);
        }
        self.dirty |= topic::VIEW;
        if what != What::Switcher && !self.run.hands_off {
            if let Some(h) = self.screen(monitor).map(|s| s.input) {
                let front = wins::foreground();
                if front != h {
                    if !self.screens.iter().any(|s| s.input == front) {
                        self.before = front;
                    }
                    win::focus(h);
                }
            }
        }
    }
    /// Once the menu of a tray icon is gone, the panel gets the keyboard back or closes.
    fn guest(&mut self) {
        let Some(p) = &self.shown.panel else {
            self.guest = None;
            return;
        };
        let Some(s) = self.screen(p.monitor) else {
            self.guest = None;
            return;
        };
        let (input, front) = (s.input, wins::foreground());
        let (x, y) = util::cursor();
        let (x, y) = s.point(x - s.m.x, y - s.m.y);
        let over = s.hit(&self.st, x, y).is_some();
        let moved_on = front != input && front != self.before && wins::proper(front);
        let Some(g) = &mut self.guest else { return };
        match g.look(&wins::popups(), g.since.elapsed(), moved_on, over) {
            Stay::Wait => self.later(Tick::Guest, 100),
            Stay::Keep => {
                self.guest = None;
                if front != input && !self.run.hands_off {
                    win::focus(input);
                    // What was chosen in the menu may still open a window.
                    wins::let_forward();
                }
            }
            Stay::Close => self.close(front == input),
        }
    }
    /// Open by pointing: no keyboard, and it leaves with the pointer.
    pub fn open_soft(&mut self, what: What, monitor: isize, from: Rect) {
        self.shown.panel = Some(Panel { what, monitor, from });
        self.shown.tip = None;
        self.soft = true;
        self.dirty |= topic::VIEW;
    }
    /// Have ready what a panel is going to show.
    fn prepare(&mut self, w: &What) {
        let watch = matches!(w, What::Quick(Quick::Sound));
        let _ = self.to.audio.send(audio::Cmd::Watch(watch));
        match w {
            What::Start => {
                self.st.drafts.insert(Field::Search, TextBox::default());
                (self.st.results, self.st.selected) = (vec![], 0);
                self.set_field(Some(Field::Search));
                self.refresh_apps();
                if self.st.cfg.search.recent {
                    jobs::recent(&self.link);
                }
            }
            What::Clips => self.open_clips(),
            What::Home => {
                self.st.day = self.st.today();
                self.st.now = util::local_now();
            }
            What::Quick(q) => {
                self.st.mode = power::mode();
                self.st.plans = power::plans();
                // Monitors take their time to answer, so the panel opens first.
                self.later(Tick::Light, 500);
                match q {
                    Quick::Wifi | Quick::Bluetooth => {
                        self.forget_password();
                        self.after(Tick::Rescan, 0);
                    }
                    Quick::Main => {
                        let _ = self.to.net.send(net::Cmd::Refresh);
                    }
                    _ => {}
                }
            }
            What::Update if self.st.update.release.is_none() => self.look_for_update(),
            What::Widget(Island::Wallpaper) => jobs::wallpapers(&self.link),
            What::Widget(Island::Ai) => self.after(Tick::Limits, 0),
            What::Widget(Island::AiChat) => {
                for (i, p) in os::ai_chat::AiProvider::ALL.into_iter().enumerate() {
                    self.st.ai_cli[i] = os::ai_chat::find_cli(p)
                        .and_then(|b| b.file_name().map(|n| n.to_string_lossy().into_owned()));
                }
                self.st.drafts.entry(Field::AiPrompt).or_default();
                self.set_field(Some(Field::AiPrompt));
            }
            What::Widget(Island::ScreenTime) => {
                self.st.screen_day = 0;
                self.screen_time();
            }
            What::Widget(Island::Memory | Island::Cpu | Island::Disk | Island::Network) => {
                self.st.top.clear();
                (self.st.all_tasks, self.st.ending) = (false, None);
                self.later(Tick::Stats, 0);
            }
            What::Settings(page) => {
                let c = &self.st.cfg;
                for (f, t) in [(Field::Name, &c.general.name), (Field::Font, &c.look.font), (Field::Github, &c.feeds.github)] {
                    self.st.drafts.insert(f, TextBox::new(t));
                }
                self.st.autostart = crate::install::autostart();
                self.st.claude_ready = crate::install::claude_ready();
                if *page == Page::Suite || self.st.suite.is_empty() {
                    jobs::suite_status(&self.link);
                }
            }
            What::Welcome(_) => {
                jobs::suite_status(&self.link);
            }
            _ => {}
        }
    }
    /// Close what is open. `back`: return the keyboard to whoever had it.
    pub fn close(&mut self, back: bool) {
        self.close_menu();
        self.guest = None;
        self.shown.tip = None;
        let Some(p) = self.shown.panel.take() else { return };
        self.commit_field();
        self.set_field(None);
        self.forget_password();
        if matches!(p.what, What::Welcome(_)) && !self.st.cfg.general.welcomed {
            self.set(|c| c.general.welcomed = true);
        }
        if p.what == What::Clips {
            self.st.clip_picked.clear();
        }
        let _ = self.to.audio.send(audio::Cmd::Watch(false));
        self.focus = None;
        self.soft = false;
        self.dirty |= topic::VIEW;
        self.later(Tick::Trim, 5000);
        let mine = wins::foreground();
        if back && self.before != 0 && self.screens.iter().any(|s| s.input == mine) && wins::exists(self.before) {
            wins::activate(self.before);
        }
        self.before = 0;
    }
    pub fn forget_password(&mut self) {
        self.st.wifi_ask = None;
        self.st.drafts.remove(&Field::WifiPassword);
    }
    pub fn close_menu(&mut self) {
        if self.shown.menu.take().is_some() {
            self.focus = None;
            self.dirty |= topic::VIEW;
        }
    }
    pub fn open_menu(&mut self, what: What, monitor: isize, x: f32, y: f32) {
        self.shown.tip = None;
        self.cancel(Tick::Tip);
        self.cancel(Tick::Unhover);
        self.focus = None;
        self.shown.menu = Some(Panel { what, monitor, from: rect(x, y, 0.0, 0.0) });
        self.dirty |= topic::VIEW;
        if !self.run.hands_off {
            if let Some(h) = self.screen(monitor).map(|s| s.input) {
                if wins::foreground() != h {
                    self.before = wins::foreground();
                    win::focus(h);
                }
            }
        }
    }
    /// Whether this is already open, in any of its variants.
    pub fn is_open(&self, w: &What, monitor: isize) -> bool {
        self.shown.panel.as_ref().is_some_and(|p| p.monitor == monitor && (p.what == *w || matches!((&p.what, w), (What::Quick(_), What::Quick(_)))))
    }

    // Things that happen to the user.

    fn notes(&mut self, e: notify::Event) {
        match e {
            notify::Event::Denied => self.st.notes_denied = true,
            notify::Event::All(v, new) => {
                self.st.notes_denied = false;
                self.st.notes = v;
                // Pictures of people go when their messages do.
                let notes = &self.st.notes;
                self.st.icons.borrow_mut().retain(|k, _| k.strip_prefix(FACE).is_none_or(|p| notes.iter().any(|n| n.face.as_ref().is_some_and(|f| f.path == p))));
                let fresh: Vec<_> = self.st.notes.iter().filter(|n| new.contains(&n.id) && !self.st.cfg.alerts.muted.contains(&n.aumid)).cloned().collect();
                for n in fresh.into_iter().rev() {
                    self.toast(n);
                }
            }
        }
        self.dirty |= topic::NOTES;
    }
    pub fn quiet(&self) -> bool {
        self.st.cfg.alerts.do_not_disturb || self.st.timer.as_ref().is_some_and(|t| t.focus && t.paused.is_none())
    }
    /// Let the pill say something.
    pub fn toast(&mut self, n: notify::Note) {
        // The same thing said twice: by a program and by the phone, or as a balloon that Windows
        // turns into a notification.
        let text = format!("{}\n{}", n.title, n.body);
        let again = self.said.0 == text && self.said.1.elapsed() < Duration::from_secs(4);
        self.said = (text, Instant::now());
        if again || self.told_by_shot(&n.aumid) {
            return;
        }
        // The agents of T3 Code are told about by `agents`, which knows the thread.
        if self.st.cfg.alerts.agents != Agents::Off && self.st.t3().is_some_and(|a| a.id == self.st.sender(&n)) {
            return;
        }
        let secs = Duration::from_secs(self.st.cfg.alerts.seconds as u64);
        if self.st.cfg.alerts.codes {
            if let Some(d) = smooth_core::codes::find(&format!("{}\n{}", n.title, n.body)) {
                let from = if n.title.is_empty() { n.app.clone() } else { n.title.clone() };
                self.keep(StashKind::Code { code: d.clone(), from: from.clone() });
                self.st.code = Some(Code { digits: d, from, copied: false, until: Instant::now() + CODE });
                self.dirty |= topic::PILL;
                return;
            }
        }
        if self.st.cfg.alerts.in_pill && !self.quiet() {
            self.st.toast = Some(Toast { note: n, until: Instant::now() + secs, to: To::Sender });
            self.dirty |= topic::NOTES;
        }
    }
    /// A message of our own.
    pub fn say(&mut self, title: &str, body: &str) {
        let n = notify::Note { id: 0, app: smooth_core::APP.into(), aumid: String::new(), title: title.into(), body: body.into(), at: util::now(), face: None };
        self.st.toast = Some(Toast { note: n, until: Instant::now() + Duration::from_secs(self.st.cfg.alerts.seconds as u64), to: To::Sender });
        crate::uia::announce(self, &format!("{title} {body}"));
        self.dirty |= topic::NOTES;
    }
    fn tray(&mut self, e: tray::Event) {
        match e {
            tray::Event::Icons(v) => {
                let mut icons = self.st.icons.borrow_mut();
                icons.retain(|k, _| !k.starts_with("tray:"));
                for (i, t) in v.iter().enumerate() {
                    let b = t.image.as_ref().map(|p| Bitmap::new(p.w, p.h, p.bgra.clone()));
                    icons.insert(format!("tray:{i}"), b);
                }
                drop(icons);
                self.st.tray = v;
                self.dirty |= topic::TRAY;
            }
            tray::Event::Balloon { hwnd, title, body } => {
                let exe = self.st.tray.iter().find(|i| i.hwnd == hwnd).and_then(|i| util::process_path(tray::owner_pid(i))).unwrap_or_default();
                let id = self.st.apps.iter().find(|a| a.target.eq_ignore_ascii_case(&exe)).map_or(exe, |a| a.id.clone());
                if !self.st.cfg.alerts.muted.contains(&id) {
                    let app = self.st.app_name(&id);
                    self.toast(notify::Note { id: 0, app, aumid: id, title, body, at: util::now(), face: None });
                }
            }
        }
    }
    /// Say when a limit is nearly used up, and when it is back.
    fn limits(&mut self) {
        let now = util::now();
        let seats = usage::seats(&self.st.cfg.ai, &self.st.accounts);
        let mut news = vec![];
        for (p, seat) in self.st.accounts.iter().zip(seats) {
            for w in &p.windows {
                let is = w.current(now);
                let was = self.used_up.insert((p.id.clone(), w.label.clone(), w.length), is.used);
                if let Some(t) = was.and_then(|was| usage::turn(was, is.used)).filter(|_| seat != Seat::Hidden) {
                    news.push((p.name.clone(), t, is));
                }
            }
        }
        if self.st.cfg.ai.warn && !self.quiet() {
            for (name, t, w) in news {
                let what = crate::views::widgets::window_name(&w);
                let limit = |used| crate::views::bar::limit(&self.st.cfg.ai, used);
                match t {
                    Turn::NearlyOut if w.resets_at > now => {
                        self.say(&format!("{name}: {}", tr("limit nearly used up")), &format!("{what}: {}, {} {}", limit(w.used), tr("resets in"), smooth_core::date::span(w.resets_at - now)))
                    }
                    Turn::NearlyOut => self.say(&format!("{name}: {}", tr("limit nearly used up")), &format!("{what}: {}", limit(w.used))),
                    Turn::Fresh => self.say(&format!("{name}: {}", tr("limit is back")), &what),
                }
            }
        }
    }
    /// Agents have moved on. What matters most is told, unless the user is looking at T3 Code anyway.
    fn agents(&mut self, now: Option<Vec<Agent>>) {
        let was = std::mem::replace(&mut self.st.agents, now);
        self.dirty |= topic::APPS | topic::PILL;
        let (Some(was), Some(now)) = (was, &self.st.agents) else { return };
        let mut news = smooth_core::agents::news(&was, now);
        news.retain(|a| a.phase.wanted(self.st.cfg.alerts.agents));
        let Some(a) = news.into_iter().max_by_key(|a| (a.phase.waits(), a.phase == Phase::Failed)).cloned() else { return };
        let app = self.st.t3().map_or(String::new(), |a| a.id.clone());
        let looking = !app.is_empty() && self.st.owner.get(&self.st.active) == Some(&app);
        if looking || self.quiet() {
            return;
        }
        let body = [crate::views::bar::doing(a.phase), a.project.as_str()].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" · ");
        self.say(&a.title, &body);
        if let Some(t) = &mut self.st.toast {
            (t.note.app, t.note.aumid, t.to) = ("T3 Code".into(), app, To::Thread(a.id));
        }
    }
    // New versions.

    /// The first moments of this copy. If it is an update, or one that had to be taken back, that is worth a word.
    fn arrived(&mut self) {
        let kept = file("timer.json");
        if kept.exists() {
            let t: KeptTimer = store::load(&kept);
            let _ = std::fs::remove_file(kept);
            if let Some(ms) = t.now(util::now()) {
                let left = Duration::from_millis(ms as u64);
                self.st.timer = Some(Timer { total: t.total, ends: Instant::now() + left, paused: t.paused.then_some(left), focus: t.focus });
            }
        }
        let was = self.memory.clone();
        let own = Version::own();
        let news = self.memory.begin(own);
        if self.memory != was {
            let _ = store::save(&crate::update::memory_file(), &self.memory);
        }
        // Whoever has just updated may ask at once what is new. Otherwise there is no hurry, and maybe no network yet.
        self.after(Tick::Update, if news == Some(News::Updated) { 1000 } else { 40_000 });
        // By then the old copy has seen that this one is well.
        self.after(Tick::Clean, 40_000);
        let own = own.to_string();
        match news {
            Some(News::Updated) => self.say_update(&format!("Arklight is now {own}"), tr("Click to see what is new")),
            Some(News::Failed(v)) => self.say_update(&format!("Arklight {v} did not start"), &format!("So this is {own} again")),
            None => {}
        }
    }
    /// A word about a version; a click on it shows more.
    fn say_update(&mut self, title: &str, body: &str) {
        self.say(title, body);
        if let Some(t) = &mut self.st.toast {
            t.to = To::Update;
            t.until += Duration::from_secs(6);
        }
    }
    pub fn look_for_update(&mut self) {
        if !self.st.update.busy() {
            self.st.update.stage = Stage::Looking;
            self.dirty |= topic::UPDATE;
            crate::update::look(&self.link);
        }
    }
    fn newest(&mut self, a: Answer) {
        let u = &mut self.st.update;
        if u.busy() {
            return;
        }
        let asked = u.stage == Stage::Looking;
        u.stage = Stage::Rest;
        match a {
            Answer::Newest(r) => (u.release, u.looked) = (Some(r), Some(util::local_now())),
            Answer::Nothing => u.looked = Some(util::local_now()),
            Answer::Silence => {
                if asked {
                    u.stage = Stage::Failed(tr("GitHub does not answer").into());
                }
                self.later(Tick::Update, 30 * 60_000);
            }
        }
        self.dirty |= topic::UPDATE;
        // Told once for each version, and not while somebody wants quiet. A later look tells it then.
        let Some(v) = self.st.update.newer().map(|r| r.version) else { return };
        let looking = asked || matches!(self.panel(), Some(What::Update));
        if (looking || !self.quiet() && !self.game) && self.memory.tell(v) {
            let _ = store::save(&crate::update::memory_file(), &self.memory);
            if looking {
                return;
            }
            self.say_update(&format!("Arklight {v} is here"), tr("Click to see what is new"));
        }
    }
    /// A timer goes on in the next copy.
    fn keep_timer(&self) {
        if let Some(t) = &self.st.timer {
            let t = KeptTimer { total: t.total, left: t.left().as_millis() as i64, at: util::now(), paused: t.paused.is_some(), focus: t.focus };
            let _ = store::save(&file("timer.json"), &t);
        }
    }

    fn timer_done(&mut self) {
        let Some(t) = self.st.timer.take() else { return };
        unsafe {
            let _ = windows::Win32::System::Diagnostics::Debug::MessageBeep(MB_ICONASTERISK);
        }
        let len = smooth_core::date::exact(t.total);
        self.say(if t.focus { tr("Focus is over") } else { tr("Time is up") }, &len);
        self.dirty |= topic::TIMER;
    }

    // Settings and files.

    /// Change the settings and do whatever follows from the change.
    pub fn set(&mut self, f: impl FnOnce(&mut Config)) {
        let was = self.st.cfg.clone();
        f(&mut self.st.cfg);
        self.st.cfg.repair();
        let now = self.st.cfg.clone();
        if was == now {
            return;
        }
        self.unsaved.config = true;
        self.after(Tick::Save, 400);
        if was.look != now.look || was.general.language != now.general.language {
            if was.look.font != now.look.font {
                self.gfx.shared.set_family(&now.look.font);
            }
            self.look();
            if was.look.glass != now.look.glass {
                self.wallpaper();
            }
            self.after(Tick::Restyle, 25);
        }
        if was.general.size != now.general.size || was.bar.edge != now.bar.edge || was.bar.all_screens != now.bar.all_screens {
            let open = self.shown.panel.clone();
            self.start_over();
            // Stay in the settings while trying things out.
            if let Some(p) = open {
                self.open(p.what, Some(p.monitor), None);
            }
        }
        let g = |c: &Config| {
            let g = &c.general;
            (
                c.modules.clone(),
                g.replace_taskbar,
                g.win_key,
                g.alt_tab,
                g.media_keys,
                g.clips_key && c.feeds.clipboard,
                c.bar.reserve_space,
                c.bar.hide,
            )
        };
        if g(&was) != g(&now) {
            if now.bar.hide == Hide::Always && was.bar.hide != Hide::Always {
                self.revealed = None;
            }
            self.take_over();
            self.look_around();
        }
        if was.modules.desktop_icons != now.modules.desktop_icons {
            self.desk();
        } else if was.modules.desktop_panel != now.modules.desktop_panel && self.desk.on() {
            self.desk_build();
        }
        if was.modules.muse_pill != now.modules.muse_pill {
            let _ = self.to.muse.send(os::muse::Cmd::Enable(now.modules.muse_pill));
        }
        if was.modules.muse_url != now.modules.muse_url {
            let _ = self.to.muse.send(os::muse::Cmd::SetUrl(now.modules.muse_url.clone()));
        }
        if was.modules.live_lyrics != now.modules.live_lyrics {
            if !now.modules.live_lyrics {
                self.st.lyrics = None;
            } else if let Some(tr) = self.st.track.as_ref().filter(|tr| !tr.title.trim().is_empty()) {
                let key = format!("{}|{}", tr.title.trim(), tr.artist.trim());
                self.st.lyrics_key = key.clone();
                jobs::lyrics(&self.link, key, tr.title.clone(), tr.artist.clone(), tr.duration);
            }
        }
        if was.modules.bluetooth_pill != now.modules.bluetooth_pill && now.modules.bluetooth_pill {
            self.after(Tick::Bluetooth, 500);
        }
        if !now.alerts.shots || !now.feeds.clipboard || !now.modules.screenshot_flyin {
            self.drop_shot();
        }
        if was.weather.town != now.weather.town {
            self.st.weather = None;
            self.st.towns.clear();
            self.later(Tick::Weather, 0);
        }
        if was.feeds.calendars != now.feeds.calendars {
            self.st.events.clear();
            self.later(Tick::Calendars, 0);
        }
        if was.alerts.agents != now.alerts.agents {
            self.after(Tick::Agents, 0);
        }
        if was.ai != now.ai {
            self.after(Tick::Limits, 0);
        }
        if now.general.updates && !was.general.updates {
            self.look_for_update();
        }
        if was.feeds.github != now.feeds.github {
            self.st.github.clear();
            self.later(Tick::Github, 0);
        }
        if was.bar.pins != now.bar.pins || was.bar.hidden_apps != now.bar.hidden_apps {
            self.windows();
        }
        if was.bar.pins != now.bar.pins || was.bar.start_pins != now.bar.start_pins {
            crate::search::pins_changed(&mut self.st);
        }
        if was.bar.icons != now.bar.icons || was.bar.magnify != now.bar.magnify {
            self.after(Tick::Restyle, 0);
        }
        self.dirty = topic::ALL;
    }

    pub fn save(&mut self) {
        let u = std::mem::take(&mut self.unsaved);
        let st = &self.st;
        let mut ok = true;
        if u.config {
            ok &= st.cfg.save(&file("config.toml")).is_ok();
        }
        if u.todos {
            ok &= store::save(&file("todos.json"), &st.todos).is_ok();
        }
        if u.own {
            ok &= store::save(&file("events.json"), &st.own).is_ok();
        }
        if u.stash {
            ok &= store::save(&file("stash.json"), &st.stash).is_ok();
        }
        if u.screen {
            ok &= store::save(&file("screen.json"), &st.screen).is_ok();
        }
        if !ok {
            // The disk may be full or busy; what is not written yet is not forgotten.
            self.unsaved = u;
            self.later(Tick::Save, 30_000);
        }
    }

    pub fn quit(&mut self) {
        self.quit = true;
    }
    fn leave(&mut self) {
        self.screen_time();
        self.save();
        audio::stop_listening();
        keys::stop();
        tray::stop();
        wins::stop_watch();
        os::privacy::stop_watch();
        os::apps::stop_watch();
        os::downloads::stop();
        crate::recorder::stop();
        self.desk_widgets.stop();
        let _ = self.to.audio.send(audio::Cmd::Stop);
        let _ = self.to.media.send(media::Cmd::Stop);
        let _ = self.to.net.send(net::Cmd::Stop);
        let _ = self.to.muse.send(os::muse::Cmd::Stop);
        self.screens.clear();
        os::desktop::stop_watch();
        os::desktop::restore();
        self.desk = Default::default();
        win::unhost(self.host);
        if !self.run.trial && self.st.cfg.modules.replace_taskbar {
            taskbar::give_back(Duration::from_secs(2));
        }
        if let Some(snap) = &self.bridge_snap {
            if let Ok(mut w) = snap.write() {
                w.running = false;
            }
        }
    }

    fn sync_desk_widgets(&mut self) {
        let st = &self.st;
        let w = &st.cfg.widgets;
        let now_utc = util::now();
        let day = smooth_core::date::Date::of(st.now);
        let time_str = st.clock(smooth_core::date::minutes(st.now));
        let date_str = smooth_core::i18n::long_date(day);
        let greeting = crate::views::bar::greeting(st);
        let weather = st.weather.as_ref().map(|wx| {
            format!("{} {}", crate::views::bar::sky_glyph(wx.sky, wx.day), crate::views::bar::degrees(st, wx.temp))
        });
        let (has_track, title, artist, playing, lyric) = match &st.track {
            Some(t) => {
                let lyr = if st.cfg.modules.live_lyrics && t.playing {
                    st.lyrics.as_ref().and_then(|l| l.current(t.now()).map(str::to_string))
                } else {
                    None
                };
                (true, t.title.clone(), t.artist.clone(), t.playing, lyr)
            }
            None => (false, String::new(), String::new(), false, None),
        };
        let mem = if st.stats.mem_total > 0 {
            st.stats.mem_used as f32 / st.stats.mem_total as f32
        } else {
            0.0
        };
        let mem_text = if st.stats.mem_total > 0 {
            format!("{} / {}", crate::ui::bytes(st.stats.mem_used), crate::ui::bytes(st.stats.mem_total))
        } else {
            "Sampling…".into()
        };
        let mut ai_items = Vec::new();
        for p in st.accounts.iter().take(3) {
            let whole: Vec<_> = p.windows.iter().filter(|win| win.label.is_empty()).collect();
            let pool: Vec<_> = if whole.is_empty() { p.windows.iter().collect() } else { whole };
            let w5 = pool.iter().find(|win| win.length > 0 && win.length <= 86_400).map(|win| win.current(now_utc));
            let ww = pool.iter().find(|win| win.length > 86_400).map(|win| win.current(now_utc));
            let id_l = p.id.to_ascii_lowercase();
            let accent = if id_l.contains("claude") {
                rgb(0xe07b53)
            } else if id_l.contains("antigravity") {
                rgb(0x60a5fa)
            } else if id_l.contains("codex") {
                rgb(0x34d399)
            } else {
                st.pal.accent
            };
            let fmt = |used: f32| crate::views::bar::percent(st.cfg.ai.shown(used / 100.0));
            let shown = |used: f32| st.cfg.ai.shown(used / 100.0);
            if let Some(primary) = w5.as_ref().or(ww.as_ref()).or_else(|| pool.first().copied()) {
                let sec = if w5.is_some() { ww.as_ref() } else { None };
                ai_items.push(crate::desk_widgets::AiBarItem {
                    name: p.name.clone(),
                    accent,
                    primary_pct: shown(primary.used),
                    primary_lbl: if w5.is_some() { format!("5h {}", fmt(primary.used)) } else { fmt(primary.used) },
                    secondary_pct: sec.map(|s| shown(s.used)),
                    secondary_lbl: sec.map(|s| format!("Wk {}", fmt(s.used))),
                });
            }
        }
        let muse_label = if st.cfg.modules.muse_pill && st.muse.online && !st.muse.game_mode {
            Some(format!("● {}", st.muse.short_label()))
        } else {
            None
        };
        let model = crate::desk_widgets::WidgetModel {
            pal: st.pal,
            material: st.cfg.look.material,
            pin_on_top: w.pin_on_top,
            enabled: [w.clock, w.media, w.vitals, w.ai],
            positions: w.positions.clone(),
            time_str,
            date_str,
            greeting,
            weather,
            title,
            artist,
            lyric,
            playing,
            has_track,
            cpu: st.stats.cpu,
            mem,
            mem_text,
            down_text: crate::views::bar::speed(st.stats.down),
            up_text: crate::views::bar::speed(st.stats.up),
            ai_items,
            muse_label,
        };
        self.desk_widgets.sync(model, &self.link);
    }

    fn publish_snapshot(&self) {
        let Some(snap) = &self.bridge_snap else { return };
        let Ok(mut w) = snap.write() else { return };
        let st = &self.st;
        w.running = !self.quit;
        w.trial = self.run.trial;
        w.palette = st.pal;
        w.look_tint = st.cfg.look.tint;
        w.material = st.cfg.look.material;
        w.day_night_schedule = st.cfg.look.schedule;
        w.modules = st.cfg.modules.clone();
        w.widgets = st.cfg.widgets.clone();
        w.auto_hide_bar = st.cfg.bar.hide == Hide::Always;
        w.media_island = st.cfg.bar.order.contains(&Island::Media);
        w.ai_chat_island = st.cfg.bar.order.contains(&Island::AiChat);
        w.chat_agents = st.chat_agents();
        w.win_key = st.cfg.general.win_key;
        w.media_keys = st.cfg.general.media_keys;
        w.do_not_disturb = st.cfg.alerts.do_not_disturb;
        w.games_step_aside = st.cfg.games.step_aside;
        w.all_screens = st.cfg.bar.all_screens;
        w.reserve_space = st.cfg.bar.reserve_space;
        w.muse = st.muse.clone();
        w.accounts = st.accounts.clone();
        w.sound = st.sound.clone();
        w.net = st.net.clone();
        w.screens = st.screens.clone();
        w.mode = st.mode;
        w.track = st.track.as_ref().map(|t| crate::bridge::TrackSnapshot {
            app: t.app.clone(),
            title: t.title.clone(),
            artist: t.artist.clone(),
            playing: t.playing,
            position: t.now(),
            duration: t.duration,
            can_next: t.can_next,
            can_prev: t.can_prev,
            can_seek: t.can_seek,
            sources: t.sources,
        });
        w.lyrics_line = if st.cfg.modules.live_lyrics {
            st.track
                .as_ref()
                .and_then(|t| st.lyrics.as_ref()?.current(t.now()).map(str::to_string))
        } else {
            None
        };
        w.shelf_count = st.shelf.len();
        w.recording = st.recording.is_some();
        w.timer = st.timer.as_ref().map(|t| crate::bridge::TimerSnapshot {
            total: t.total,
            left_secs: t.left().as_secs(),
            paused: t.paused.is_some(),
            focus: t.focus,
        });
        if *w.stash != st.stash.items {
            w.stash = Arc::new(st.stash.items.clone());
        }
        w.todos = st.todos.clone();
        w.own_events = st.own.clone();
        if *w.ics_events != st.events {
            w.ics_events = Arc::new(st.events.clone());
        }
        w.active_code = st.code.as_ref().filter(|c| c.until > Instant::now()).map(|c| (c.digits.clone(), c.from.clone()));
        w.unread_notes = st.unread();
        w.battery = st.battery;
        w.weather = st.weather.clone();
    }

    fn handle_bridge(&mut self, cmd: crate::bridge::ShellCmd) {
        use crate::bridge::{PanelTarget, ShellCmd};
        let kb = self.keyboard();
        match cmd {
            ShellCmd::ToggleModule(key) => {
                self.set(|c| {
                    key.toggle(c);
                });
            }
            ShellCmd::SetModule(key, on) => {
                self.set(|c| key.set(c, on));
            }
            ShellCmd::RestoreTaskbar => self.act(Act::RestoreTaskbar, kb),
            ShellCmd::OpenPanel(target) => {
                let what = match target {
                    PanelTarget::Home => What::Home,
                    PanelTarget::Quick => What::Quick(Quick::Main),
                    PanelTarget::QuickSound => What::Quick(Quick::Sound),
                    PanelTarget::QuickWifi => What::Quick(Quick::Wifi),
                    PanelTarget::QuickBluetooth => What::Quick(Quick::Bluetooth),
                    PanelTarget::QuickPower => What::Quick(Quick::Power),
                    PanelTarget::Clips => What::Clips,
                    PanelTarget::Shelf => What::Shelf,
                    PanelTarget::Settings => What::Settings(Page::General),
                    PanelTarget::SettingsModules => What::Settings(Page::Modules),
                    PanelTarget::SettingsWidgets => What::Settings(Page::Widgets),
                    PanelTarget::SettingsSuite => What::Settings(Page::Suite),
                    PanelTarget::SettingsAi => What::Settings(Page::Ai),
                    PanelTarget::AiLimits => What::Widget(Island::Ai),
                    PanelTarget::AiChat => What::Widget(Island::AiChat),
                    PanelTarget::Weather => What::Weather,
                    PanelTarget::Wallpaper => What::Widget(Island::Wallpaper),
                    PanelTarget::ScreenTime => What::Widget(Island::ScreenTime),
                    PanelTarget::Cpu => What::Widget(Island::Cpu),
                    PanelTarget::Memory => What::Widget(Island::Memory),
                    PanelTarget::Disk => What::Widget(Island::Disk),
                    PanelTarget::Network => What::Widget(Island::Network),
                };
                self.open(what, Some(self.here()), None);
            }
            ShellCmd::ClosePanels => self.close(false),
            ShellCmd::StartColorPicker => self.act(Act::ColorPicker, kb),
            ShellCmd::StartSnip => self.start_snip(120),
            ShellCmd::StartOcr => self.start_ocr(120),
            ShellCmd::StartRecord(fmt) => self.start_record(120, fmt),
            ShellCmd::StopRecord => crate::recorder::stop(),
            ShellCmd::ToggleDropShelf => self.act(Act::Toggle(What::Shelf), kb),
            ShellCmd::ToggleStayOnTop => self.toggle_stay_on_top(),
            ShellCmd::InstallCompanion(id) => self.act(Act::InstallCompanion(id), kb),
            ShellCmd::ShelfAddFiles(paths) => {
                let added = self.st.shelf.add_files(paths);
                if added > 0 {
                    self.open(What::Shelf, Some(self.here()), None);
                    self.dirty |= topic::LISTS | topic::VIEW;
                }
            }
            ShellCmd::ShelfClear => self.act(Act::ShelfClear, kb),
            ShellCmd::StartAiChat { provider, prompt, resume } => {
                if let Some(p) = os::ai_chat::AiProvider::from_id(&provider) {
                    self.close(false);
                    self.start_ai_chat(p, prompt, resume);
                }
            }
            ShellCmd::SetVolume(v) => {
                self.slide_to(&Slide::Volume, v.clamp(0.0, 1.0));
            }
            ShellCmd::StepVolume(steps) => self.volume(steps),
            ShellCmd::ToggleMute => self.act(Act::Mute, kb),
            ShellCmd::SetAudioDevice(id) => self.act(Act::Output(id), kb),
            ShellCmd::SetSessionVolume(exe, v) => self.slide_to(&Slide::App(exe), v.clamp(0.0, 1.0)),
            ShellCmd::SetSessionMute(exe, m) => self.act(Act::MuteApp(exe, m), kb),
            ShellCmd::WatchAudioSessions(on) => {
                let _ = self.to.audio.send(audio::Cmd::Watch(on));
            }
            ShellCmd::SetBrightness(mon, v) => self.slide_to(&Slide::Brightness(mon), v.clamp(0.0, 1.0)),
            ShellCmd::SetTint(v) => {
                let v = v.clamp(0.30, 0.95);
                self.set(move |c| c.look.tint = v);
            }
            ShellCmd::SetMaterial(m) => {
                self.set(move |c| c.look.material = m);
            }
            ShellCmd::RefreshScreens => {
                let _ = self.to.light.send(power::Cmd::Refresh);
            }
            ShellCmd::SetPowerMode(mode) => self.act(Act::Mode(mode), kb),
            ShellCmd::ScanNet => {
                let _ = self.to.net.send(net::Cmd::Scan);
            }
            ShellCmd::ToggleWifi(on) => self.act(Act::Wifi(on), kb),
            ShellCmd::ToggleBluetooth(on) => self.act(Act::Bluetooth(on), kb),
            ShellCmd::MediaToggle => self.act(Act::Media(media::Cmd::Toggle), kb),
            ShellCmd::MediaNext => self.act(Act::Media(media::Cmd::Next), kb),
            ShellCmd::MediaPrev => self.act(Act::Media(media::Cmd::Prev), kb),
            ShellCmd::MediaSeek(pos) => {
                if let Some(t) = &mut self.st.track {
                    (t.position, t.at) = (pos.max(0.0), Instant::now());
                    self.dirty |= topic::MEDIA;
                }
                let _ = self.to.media.send(media::Cmd::Seek(pos.max(0.0)));
            }
            ShellCmd::MediaOther => self.act(Act::Media(media::Cmd::Other), kb),
            ShellCmd::StartTimer { secs, focus } => {
                if focus {
                    self.st.timer = Some(Timer { total: secs.max(1), ends: Instant::now() + Duration::from_secs(secs.max(1) as u64), paused: None, focus: true });
                    self.cancel(Tick::Second);
                    self.dirty |= topic::TIMER;
                } else {
                    self.act(Act::Timer(secs.max(1)), kb);
                }
            }
            ShellCmd::TimerPause => self.act(Act::TimerPause, kb),
            ShellCmd::TimerStop => self.act(Act::TimerStop, kb),
            ShellCmd::QuickAdd(text) => {
                let today = self.st.today();
                if let Some(e) = smooth_core::quickadd::parse(&text, today) {
                    match e.minutes {
                        None => {
                            self.st.todos.push(smooth_core::store::Todo { text: e.title, done: false, day: e.day });
                            self.unsaved.todos = true;
                            self.after(Tick::Save, 500);
                            self.dirty |= topic::LISTS;
                        }
                        Some(m) => {
                            self.st.own.push(smooth_core::store::OwnEvent { title: e.title, start: e.day.at(m) });
                            self.unsaved.own = true;
                            self.after(Tick::Save, 500);
                            self.dirty |= topic::AGENDA;
                        }
                    }
                }
            }
            ShellCmd::TodoToggle(i) => self.act(Act::TodoDone(i), kb),
            ShellCmd::TodoDelete(i) => self.act(Act::TodoDelete(i), kb),
            ShellCmd::EventDelete(i) => self.act(Act::EventDelete(i), kb),
            ShellCmd::StashCopy(id) => self.act(Act::StashCopy(id), kb),
            ShellCmd::StashPaste(id) => self.act(Act::Paste(id), kb),
            ShellCmd::StashPin(id) => self.act(Act::StashPin(id), kb),
            ShellCmd::StashDelete(id) => self.act(Act::StashDelete(id), kb),
            ShellCmd::StashClear => self.act(Act::StashClear, kb),
            ShellCmd::EditStashText(id) => self.edit_text(id),
            ShellCmd::OpenTextPad(text) => self.open_text_pad(text.unwrap_or_default()),
            ShellCmd::CopyCode => self.act(Act::CopyCode, kb),
            ShellCmd::Notify { title, body } => self.say(&title, &body),
            ShellCmd::Shutdown => self.quit(),
        }
    }

    // For the parts of the program that live in other files.

    pub fn link_host(&self) -> isize {
        self.host
    }
    /// Whose keyboard it was before a panel took it, or 0.
    pub fn before(&self) -> isize {
        self.before
    }
}

/// Start the interface and stay in it until the end.
pub fn start(
    run: Run,
    on_launcher: Option<crate::LauncherCallback>,
    bridge: Option<Arc<crate::bridge::ShellBridge>>,
) -> Result<()> {
    unsafe { RoInitialize(RO_INIT_SINGLETHREADED)? };
    // Animations need it for as long as the thread runs.
    let _queue =
        unsafe { CreateDispatcherQueueController(DispatcherQueueOptions { dwSize: size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_STA })? };
    // For dragging things onto the bar.
    unsafe { windows::Win32::System::Ole::OleInitialize(None)? };
    let res = App::new(run, on_launcher, bridge.as_ref()).map(|mut a| a.main_loop());
    unsafe {
        windows::Win32::System::Ole::OleUninitialize();
        RoUninitialize();
    }
    res
}

/// Detect newly connected Bluetooth devices and low-battery drops (`<= 15%`) for Dynamic Island toasts.
fn bluetooth_alerts(
    prev: &HashMap<String, (bool, Option<u8>)>,
    cur: &[os::net::Bluetooth],
    low_warned: &mut std::collections::HashSet<String>,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for d in cur {
        let was_connected = prev.get(&d.name).is_some_and(|(c, _)| *c);
        if d.connected && !was_connected {
            let body = match d.battery {
                Some(b) => format!("Bluetooth · {b}% battery"),
                None => "Bluetooth device connected".into(),
            };
            out.push((format!("{} connected", d.name), body));
            if d.battery.is_some_and(|b| b <= 15) {
                low_warned.insert(d.name.clone());
            }
        } else if d.connected {
            if let Some(b) = d.battery {
                if b <= 15 {
                    if low_warned.insert(d.name.clone()) {
                        out.push((format!("{} low battery", d.name), format!("{b}% remaining")));
                    }
                } else if b >= 20 {
                    low_warned.remove(&d.name);
                }
            }
        } else {
            low_warned.remove(&d.name);
        }
    }
    out
}

#[cfg(test)]
mod bt_tests {
    use super::*;
    use smooth_platform::net::Bluetooth;

    #[test]
    fn bluetooth_connect_and_low_battery_fire_once() {
        let mut prev = HashMap::new();
        prev.insert("DualSense".into(), (false, None));
        prev.insert("AirPods".into(), (true, Some(40)));
        let mut low = std::collections::HashSet::new();

        let cur = vec![
            Bluetooth { name: "DualSense".into(), connected: true, battery: Some(85) },
            Bluetooth { name: "AirPods".into(), connected: true, battery: Some(12) },
        ];
        let alerts = bluetooth_alerts(&prev, &cur, &mut low);
        assert_eq!(alerts.len(), 2);
        assert_eq!(alerts[0], ("DualSense connected".into(), "Bluetooth · 85% battery".into()));
        assert_eq!(alerts[1], ("AirPods low battery".into(), "12% remaining".into()));

        // Next poll with identical state produces no repeat toasts.
        let prev2: HashMap<_, _> = cur.iter().map(|d| (d.name.clone(), (d.connected, d.battery))).collect();
        assert!(bluetooth_alerts(&prev2, &cur, &mut low).is_empty());

        // Recharging above 20% resets low-battery latch.
        let charged = vec![Bluetooth { name: "AirPods".into(), connected: true, battery: Some(50) }];
        assert!(bluetooth_alerts(&prev2, &charged, &mut low).is_empty());
        assert!(!low.contains("AirPods"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_stays_open_under_the_menu_of_a_tray_icon() {
        let (soon, late) = (Duration::from_millis(100), Duration::from_secs(5));
        let mut g = Guest::new(vec![1]);
        // Not there yet, then open for as long as it likes.
        assert_eq!(g.look(&[1], soon, false, true), Stay::Wait);
        assert_eq!(g.look(&[1, 2], late, false, false), Stay::Wait);
        // Gone: it depends on where the pointer is, and on what came forward.
        assert_eq!(g.look(&[1], late, false, true), Stay::Keep);
        assert_eq!(g.look(&[1], late, false, false), Stay::Close);
        assert_eq!(g.look(&[1], late, true, true), Stay::Close);
        // An app without a menu is not waited for forever.
        assert_eq!(Guest::new(vec![]).look(&[], late, false, false), Stay::Close);
    }
}
