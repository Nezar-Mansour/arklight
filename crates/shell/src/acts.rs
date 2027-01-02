//! Doing what was asked for.
use crate::app::{App, Guest, Tick};
use crate::jobs;
use crate::overlay::{grows_from, Slot};
use crate::state::*;
use crate::surface::{Poke, STEP};
use crate::views::topic;
use smooth_core::edit::TextBox;
use smooth_core::i18n::tr;
use smooth_core::removal::Remove;
use smooth_core::stash::StashKind;
use smooth_core::store::{OwnEvent, Todo};
use smooth_core::tasks::Click;
use smooth_core::{quickadd, Rect};
use smooth_platform::{apps, audio, clipboard, media, net, notify, power, taskbar, tray, util, wallpaper, wins};
use std::time::{Duration, Instant};

/// Where an action was started.
#[derive(Clone, Copy)]
pub struct At {
    pub monitor: isize,
    pub slot: Slot,
    pub from: Rect,
    pub x: f32,
    pub y: f32,
}

impl App {
    pub fn act(&mut self, a: Act, at: At) {
        // A menu is gone once something was chosen from it.
        if at.slot == Slot::Menu {
            self.close_menu();
        }
        match a {
            Act::None | Act::Slide(_) => {}
            Act::Open(What::Menu(m)) => {
                // A menu of the bar has nothing to do with the panel that is open next to it.
                if matches!(at.slot, Slot::Bar(i) if self.panel().is_some_and(|p| grows_from(p) != Some(i))) {
                    self.close(false);
                }
                self.open_menu(What::Menu(m), at.monitor, at.x, at.y)
            }
            // It must not take the keyboard from whatever the screenshot is for.
            Act::Open(What::Shot) => self.open_soft(What::Shot, at.monitor, at.from),
            Act::Open(What::Start) if self.st.cfg.modules.start_uses_arklight && self.has_launcher() => {
                self.trigger_launcher(None);
            }
            Act::Open(w) => {
                let from = matches!(w, What::Windows(_)).then_some(at.from);
                self.open(w, Some(at.monitor), from)
            }
            Act::Toggle(What::Start) if self.st.cfg.modules.start_uses_arklight && self.has_launcher() => {
                self.trigger_launcher(None);
            }
            Act::Toggle(w) => {
                if self.is_open(&w, at.monitor) && !self.soft {
                    self.close(true)
                } else {
                    let from = matches!(w, What::Widget(smooth_core::config::Island::Apps)).then_some(at.from);
                    self.open(w, Some(at.monitor), from)
                }
            }
            Act::Close => self.close(true),

            Act::App(id) => self.app(&id),
            Act::Windows(id) => self.open(What::Windows(id), Some(at.monitor), Some(at.from)),
            Act::Launch(id) => self.launch(id, false),
            Act::Admin(id) => self.launch(id, true),
            Act::NewWindow(id) => self.launch(id, false),
            Act::Pin(id) => {
                let mut v = self.st.pins().to_vec();
                if !v.contains(&id) {
                    v.push(id);
                }
                self.set(|c| c.bar.pins = Some(v));
            }
            Act::Unpin(id) => {
                let mut v = self.st.pins().to_vec();
                v.retain(|p| *p != id);
                self.set(|c| c.bar.pins = Some(v));
            }
            Act::StartPin(id, on) => {
                let mut v = crate::views::start::pinned(&self.st);
                v.retain(|p| *p != id);
                if on {
                    v.push(id);
                }
                self.set(|c| c.bar.start_pins = Some(v));
            }
            Act::Uninstall(id) => {
                self.expect(None);
                self.close(false);
                if let Some(a) = self.st.app(&id).cloned() {
                    if matches!(a.remove, Remove::Package(_)) {
                        self.say(&tr("Uninstalling {}").replace("{}", &a.name), "");
                    }
                    jobs::uninstall(&self.link, a);
                }
            }
            Act::HideApp(id) => self.set(|c| c.bar.hidden_apps.push(id)),
            Act::ChooseIcon(id) => {
                self.close(false);
                jobs::choose_icon(&self.link, id);
            }
            Act::ResetIcon(id) => self.set(|c| {
                c.bar.icons.remove(&id);
            }),
            Act::CloseApp(id) => {
                for h in self.windows_of(&id) {
                    wins::close(h);
                }
            }
            Act::EndTask(id) => {
                let mut pids: Vec<u32> = self.st.wins.iter().filter(|w| self.st.owner.get(&w.hwnd) == Some(&id)).map(|w| w.pid).collect();
                pids.sort_unstable();
                pids.dedup();
                let failed = pids.into_iter().filter(|p| !wins::end_task(*p)).count();
                if failed > 0 {
                    self.say(tr("Windows did not allow it"), &self.st.app_name(&id));
                }
            }
            Act::EndProcess(pid) => {
                if !wins::end_task(pid) {
                    self.say(tr("Windows did not allow it"), "");
                }
            }
            Act::AskEnd(exe) => {
                self.st.ending = exe;
                self.dirty |= topic::STATS;
            }
            Act::EndProgram(exe) => {
                self.st.ending = None;
                // If Windows refuses, the next look brings it back.
                self.st.top.retain(|p| p.exe != exe);
                self.dirty |= topic::STATS;
                jobs::end_program(&self.link, exe);
            }
            Act::AllTasks => {
                self.st.all_tasks ^= true;
                self.st.ending = None;
                self.dirty |= topic::STATS;
            }
            Act::Window(h) => {
                self.close(false);
                wins::activate(h);
            }
            Act::CloseWindow(h) => {
                wins::close(h);
                self.after(Tick::Windows, 200);
            }

            Act::Media(c) => {
                if c == media::Cmd::Toggle {
                    // Do not wait for the player to answer.
                    if let Some(t) = &mut self.st.track {
                        (t.position, t.at, t.playing) = (t.now(), Instant::now(), !t.playing);
                        self.dirty |= topic::MEDIA;
                    }
                }
                let _ = self.to.media.send(c);
            }
            Act::MediaApp => self.open_media_app(at),
            Act::Timer(s) => self.timer(s, false),
            Act::Focus => self.timer(self.st.cfg.home.focus_minutes * 60, true),
            Act::TimerPause => {
                if let Some(t) = &mut self.st.timer {
                    match t.paused.take() {
                        Some(left) => t.ends = Instant::now() + left,
                        None => t.paused = Some(t.left()),
                    }
                }
                self.cancel(Tick::Second);
                self.dirty |= topic::TIMER;
            }
            Act::TimerStop => {
                self.st.timer = None;
                self.cancel(Tick::Second);
                self.dirty |= topic::TIMER;
            }

            Act::Tab(t) => {
                self.set_field(None);
                self.st.tab = t;
                self.dirty |= topic::VIEW;
            }
            Act::Paste(id) => self.paste(id),
            Act::StashCopy(id) => self.copy_item(id),
            Act::StashPick(id) => self.toggle_clip_pick(id),
            Act::StashCopyPicked => self.copy_picked_clips(),
            Act::StashClearPicked => {
                self.st.clip_picked.clear();
                self.dirty |= topic::VIEW;
            }
            Act::Sort(s) => self.sort_clips(s),
            Act::Edit(p) => self.draw_on(p),
            Act::EditText(id) => self.edit_text(id),
            Act::OpenTextPad(text) => self.open_text_pad(text),
            Act::StashPin(id) => {
                if let Some(i) = self.st.stash.items.iter_mut().find(|i| i.id == id) {
                    i.pinned ^= true;
                }
                self.forget_pictures(vec![]);
            }
            Act::StashDelete(id) => {
                let gone = self.st.stash.remove(id);
                self.forget_pictures(gone);
            }
            Act::StashClear => {
                let gone = self.st.stash.clear();
                self.forget_pictures(gone);
            }
            Act::ShelfAdd(id) => {
                if let Some(item) = self.st.stash.get(id).cloned() {
                    let added = self.st.shelf.add_stash(&item);
                    self.dirty |= topic::LISTS | topic::VIEW;
                    self.open(What::Shelf, Some(at.monitor), None);
                    if added == 0 {
                        self.say("Drop Shelf", "Already staged on Drop Shelf");
                    }
                }
            }
            Act::ShelfRemove(id) => {
                self.st.shelf.remove(id);
                self.dirty |= topic::LISTS | topic::VIEW;
            }
            Act::ShelfCopyAll => self.copy_shelf(),
            Act::ShelfZip => self.zip_shelf(),
            Act::ShelfClear => {
                self.st.shelf.clear();
                self.dirty |= topic::LISTS | topic::VIEW;
            }
            Act::OcrImage(path) => {
                self.close(false);
                self.say("Extracting text…", "Running offline Windows OCR");
                jobs::ocr_file(&self.link, path);
            }
            Act::InstallCompanion(id) => {
                if self.st.suite_busy.insert(id.clone()) {
                    let name = smooth_core::suite::Companion::by_id(&id).map_or(id.as_str(), |c| c.name);
                    self.say("Rust Suite", &format!("Downloading {name}…"));
                    jobs::install_companion(&self.link, id);
                    self.dirty |= topic::VIEW;
                }
            }
            Act::AiChatPick(provider) => {
                let already = self.panel() == Some(&What::Widget(smooth_core::config::Island::AiChat));
                self.st.ai_provider = provider;
                self.dirty |= topic::VIEW | topic::EDIT;
                if !already {
                    self.open(What::Widget(smooth_core::config::Island::AiChat), Some(at.monitor), Some(at.from));
                }
                self.set_field(Some(Field::AiPrompt));
            }
            Act::AiChatStart { provider, resume } => {
                let prompt = if resume {
                    None
                } else {
                    let text = self.st.draft(Field::AiPrompt).trim().to_string();
                    self.st.drafts.insert(Field::AiPrompt, TextBox::default());
                    (!text.is_empty()).then_some(text)
                };
                self.close(false);
                self.start_ai_chat(provider, prompt, resume);
            }
            Act::AiChatApp(provider) => {
                self.close(false);
                self.open_ai_app(provider);
            }
            Act::TodoDone(i) => {
                if let Some(t) = self.st.todos.get_mut(i) {
                    t.done ^= true;
                }
                self.todos_changed();
            }
            Act::TodoDelete(i) => {
                if i < self.st.todos.len() {
                    self.st.todos.remove(i);
                }
                self.todos_changed();
            }
            Act::Agent(id) => {
                if self.st.toast.as_ref().is_some_and(|t| t.to == To::Thread(id.clone())) {
                    self.st.toast = None;
                    self.dirty |= topic::NOTES;
                }
                if let Some(link) = smooth_platform::agents::root().and_then(|r| smooth_platform::agents::link(&r, &id)) {
                    self.act(Act::Url(link), at);
                }
            }
            Act::NoteOpen(id) => {
                let note = self.st.notes.iter().find(|n| n.id == id).or(self.st.toast.as_ref().map(|t| &t.note)).cloned();
                self.dismiss(id);
                if let Some(n) = note.filter(|n| !n.aumid.is_empty()) {
                    self.bring(&self.st.sender(&n));
                    self.close(false);
                }
            }
            Act::NoteDismiss(id) => self.dismiss(id),
            Act::NotesClear => {
                let _ = self.to.notes.send(notify::Cmd::Clear);
                self.st.notes.clear();
                self.st.toast = None;
                self.dirty |= topic::NOTES;
            }
            Act::CopyCode => {
                if let Some(c) = self.st.code.clone() {
                    if self.copy(&c.digits) {
                        self.st.code = Some(Code { copied: true, until: Instant::now() + Duration::from_millis(1800), ..c });
                        self.dirty |= topic::PILL;
                    }
                }
            }

            Act::Day(d) => {
                self.st.day = d;
                self.dirty |= topic::VIEW;
            }
            Act::Month => {
                self.st.month ^= true;
                self.dirty |= topic::VIEW;
            }
            Act::EventDelete(i) => {
                if i < self.st.own.len() {
                    self.st.own.remove(i);
                }
                self.events_changed();
            }
            Act::Field(f) => self.set_field(Some(f)),
            Act::Submit(f) => self.submit(f),
            Act::Result(i) => {
                if let Some(h) = self.st.results.get(i).cloned() {
                    self.act(h.act, at);
                }
            }

            Act::Session(s) => {
                self.close(false);
                self.save();
                match s {
                    Session::Lock => util::session::lock(),
                    Session::Sleep => util::session::sleep(),
                    Session::SignOut => util::session::sign_out(),
                    Session::Restart => util::session::restart(),
                    Session::ShutDown => util::session::shut_down(),
                }
            }

            Act::Wifi(on) => {
                self.st.net.wifi = Some(on);
                let _ = self.to.net.send(net::Cmd::WifiPower(on));
                self.dirty |= topic::NET;
            }
            Act::Bluetooth(on) => {
                self.st.net.bluetooth = Some(on);
                let _ = self.to.net.send(net::Cmd::BluetoothPower(on));
                self.dirty |= topic::NET;
            }
            Act::Connect(ssid, ask) => {
                if ask {
                    self.st.drafts.insert(Field::WifiPassword, TextBox::default());
                    self.st.wifi_ask = Some(ssid);
                    self.set_field(Some(Field::WifiPassword));
                    self.dirty |= topic::VIEW;
                } else {
                    self.st.wifi_ask = None;
                    let _ = self.to.net.send(net::Cmd::Connect(ssid, None));
                }
            }
            Act::Disconnect => {
                let _ = self.to.net.send(net::Cmd::Disconnect);
            }
            Act::Output(id) => {
                self.st.sound.device.clone_from(&id);
                let _ = self.to.audio.send(audio::Cmd::Device(id));
                self.dirty |= topic::SOUND;
            }
            Act::Mute => {
                self.st.sound.muted ^= true;
                let _ = self.to.audio.send(audio::Cmd::ToggleMute);
                self.dirty |= topic::SOUND;
            }
            Act::MuteApp(exe, on) => {
                for s in self.st.sound.sessions.iter_mut().filter(|s| s.exe == exe) {
                    s.muted = on;
                }
                let _ = self.to.audio.send(audio::Cmd::SessionMute(exe, on));
                self.dirty |= topic::SOUND;
            }
            Act::Mode(m) => {
                power::set_mode(m);
                self.st.mode = power::mode();
                self.dirty |= topic::POWER;
            }
            Act::Plan(id) => {
                power::set_plan(id);
                self.st.plans = power::plans();
                self.st.mode = power::mode();
                self.dirty |= topic::POWER;
            }

            Act::Tray(i) => {
                let again = self.tray_click.take().is_some_and(|(k, t)| k == i && t.elapsed() < tray::double_click_time());
                if !again {
                    self.tray_click = Some((i, Instant::now()));
                    self.later(Tick::TrayClick, tray::double_click_time().as_millis() as u64);
                }
                self.tray_icon(i, at, if again { tray::Click::Double } else { tray::Click::Left });
            }
            Act::TrayMenu(i) => self.tray_icon(i, at, tray::Click::Right),

            Act::Wallpaper(p) => util::thread("set wallpaper", move || {
                wallpaper::set(&p);
            }),
            Act::ScreenDay(d) => {
                self.st.screen_day = d.clamp(-59, 0);
                self.dirty |= topic::VIEW | topic::SCREEN;
            }
            Act::Url(u) => {
                self.expect(None);
                self.close(false);
                let shot = u.starts_with("ms-screenclip:");
                util::thread("open", move || {
                    if shot {
                        // Our own panel should not be in the picture.
                        std::thread::sleep(Duration::from_millis(350));
                    }
                    util::open(&u);
                });
            }
            Act::Reveal(p) => {
                self.expect(None);
                self.close(false);
                util::thread("open", move || util::reveal(&p));
            }
            Act::Copy(t) => {
                if self.copy(&t) {
                    self.close(true);
                    self.say(tr("Copied"), &t);
                }
            }
            Act::Town(t) => {
                self.st.drafts.insert(Field::Town, TextBox::default());
                self.set_field(None);
                self.set(|c| c.weather.town = Some(t));
            }
            Act::Set(f) => self.set(|c| f(c)),
            Act::Autostart(on) => {
                if let Err(e) = crate::install::set_autostart(on) {
                    self.say(tr("That did not work"), &e.message());
                }
                self.st.autostart = crate::install::autostart();
                self.dirty |= topic::VIEW;
            }
            Act::ClaudeSetup => {
                match crate::install::claude_setup() {
                    Ok(()) => self.say("Claude Code", tr("Connected. The limits appear after its next answer.")),
                    Err(e) => self.say(tr("That did not work"), &e),
                }
                self.st.claude_ready = crate::install::claude_ready();
                self.dirty |= topic::VIEW | topic::LIMITS;
            }
            Act::Update => {
                if let (Some(r), false) = (self.st.update.newer().cloned(), self.st.update.busy()) {
                    self.st.update.stage = Stage::Fetching(0.0);
                    self.dirty |= topic::UPDATE;
                    crate::update::fetch(&self.link, r, self.run.trial);
                }
            }
            Act::ColorPicker => {
                self.close(false);
                crate::pick::colour(&self.link);
            }
            Act::Snip => {
                if self.st.cfg.modules.replace_printscreen {
                    self.start_snip(120);
                } else {
                    self.act(Act::Url("ms-screenclip:".into()), at);
                }
            }
            Act::RecordStart => self.start_record(120, crate::recorder::Format::Auto),
            Act::RecordPause => self.toggle_record_pause(),
            Act::RecordStop => crate::recorder::stop(),
            Act::RestoreTaskbar => {
                self.set(|c| {
                    c.modules.replace_taskbar = false;
                    c.general.replace_taskbar = false;
                });
                taskbar::restore();
                self.say("Windows Taskbar", "Standard Windows taskbar restored");
            }
            Act::Quit => self.quit(),
            Act::RestartExplorer => util::thread("explorer", || {
                let mut pids: Vec<u32> = taskbar::explorer_bars().into_iter().map(wins::pid).collect();
                pids.dedup();
                for p in pids {
                    wins::end(p);
                }
                // Windows usually starts it again by itself.
                std::thread::sleep(Duration::from_secs(3));
                if taskbar::explorer_bars().is_empty() {
                    util::run("explorer.exe", "", false);
                }
            }),
        }
    }

    fn windows_of(&self, id: &str) -> Vec<isize> {
        self.st.tasks.iter().find(|t| t.id == id).map(|t| t.windows.clone()).unwrap_or_default()
    }
    /// A click on an app: start it, bring it forward, put it away, or go to its next window.
    fn app(&mut self, id: &str) {
        let click = self.click_on(&self.windows_of(id), self.in_use());
        self.clicked(id, click);
    }
    /// Bring an app forward. Other than `app`, this never puts it away: a message from the app in use was clicked, not its icon.
    fn bring(&mut self, id: &str) {
        let click = self.click_on(&self.windows_of(id), None);
        self.clicked(id, click);
    }
    fn clicked(&mut self, id: &str, click: Click) {
        if click == Click::Start {
            return self.launch(id.to_string(), false);
        }
        self.close(false);
        self.poke(id, if matches!(click, Click::PutAway(_)) { Poke::Dip } else { Poke::Hop(STEP) });
        match click {
            Click::PutAway(h) => wins::minimize(h),
            Click::Show(h) => wins::activate(h),
            Click::Start => {}
        }
    }
    /// Focus or restore the app behind the current media session (e.g. Spotify, Chrome).
    fn open_media_app(&mut self, at: At) {
        let Some(source) = self.st.track.as_ref().map(|t| t.app.clone()).filter(|s| !s.is_empty()) else {
            self.open(What::Home, Some(at.monitor), None);
            return;
        };
        match resolve_media_target(&source, &self.st.wins, &self.st.owner, &self.st.apps) {
            MediaTarget::Windows(hwnds, owner_id) => {
                // Bring the most recently used player window forward without cycling away or putting it away.
                let click = self.click_on(&hwnds, None);
                self.close(false);
                if let Some(id) = owner_id {
                    self.poke(&id, Poke::Hop(STEP));
                }
                if let Click::Show(h) | Click::PutAway(h) = click {
                    wins::activate(h);
                }
            }
            MediaTarget::LaunchApp(id) => self.launch(id, false),
            MediaTarget::LaunchRaw(raw) => {
                self.expect(Some(&raw));
                self.close(false);
                self.start(raw, false);
            }
        }
    }
    fn launch(&mut self, id: String, admin: bool) {
        self.expect(Some(&id));
        self.close(false);
        self.starts(&id);
        self.start(id, admin);
    }
    fn start(&self, id: String, admin: bool) {
        let (link, app) = (self.link.clone(), id.clone());
        util::aside(move || apps::launch(&app, admin), move |why| link.send(jobs::Msg::NotStarted(id, why)));
    }
    fn timer(&mut self, secs: i64, focus: bool) {
        self.st.timer = Some(Timer { total: secs, ends: Instant::now() + Duration::from_secs(secs.max(1) as u64), paused: None, focus });
        self.cancel(Tick::Second);
        self.dirty |= topic::TIMER;
        if self.panel() == Some(&What::Start) {
            self.close(true);
        }
    }
    fn dismiss(&mut self, id: u32) {
        if id != 0 {
            let _ = self.to.notes.send(notify::Cmd::Remove(id));
            self.st.notes.retain(|n| n.id != id);
        }
        if self.st.toast.as_ref().is_some_and(|t| t.note.id == id) {
            self.st.toast = None;
        }
        self.dirty |= topic::NOTES;
    }
    fn tray_icon(&mut self, i: usize, at: At, c: tray::Click) {
        // Keyboard users can have their pointer on an entirely different monitor.
        if let (Some(t), Some(screen)) = (self.st.tray.get(i), self.screen(at.monitor)) {
            let x = screen.m.x + (at.x * screen.scale).round() as i32;
            let y = screen.m.y + (at.y * screen.scale).round() as i32;
            let guest = (c == tray::Click::Right && self.shown.panel.is_some()).then(|| Guest::new(wins::popups()));
            tray::click(t, c, x, y);
            if guest.is_some() {
                self.guest = guest;
                self.later(Tick::Guest, 100);
            }
        }
    }
    pub fn copy(&self, t: &str) -> bool {
        // Automatic checks leave the user's clipboard alone.
        if self.run.hands_off {
            return true;
        }
        clipboard::write(self.link_host(), &clipboard::Clip::Text(t.into()))
    }
    fn todos_changed(&mut self) {
        self.unsaved.todos = true;
        self.after(Tick::Save, 500);
        self.dirty |= topic::LISTS;
    }
    fn events_changed(&mut self) {
        self.unsaved.own = true;
        self.after(Tick::Save, 500);
        self.dirty |= topic::AGENDA;
    }

    /// Enter in a field, or the button next to it.
    pub fn submit(&mut self, f: Field) {
        let text = self.st.draft(f).trim().to_string();
        let clear = |a: &mut App| {
            a.st.drafts.insert(f, TextBox::default());
            a.dirty |= topic::EDIT;
        };
        match f {
            Field::Search | Field::Filter | Field::Clips => {}
            Field::AiPrompt => {
                let provider = self.st.chat_agent();
                self.act(Act::AiChatStart { provider, resume: false }, self.keyboard());
            }
            Field::Todo | Field::Agenda => {
                let today = self.st.today();
                let Some(e) = quickadd::parse(&text, today) else { return };
                // On another day's page a day has to be named only to mean a different one.
                let day = if f == Field::Agenda && e.day == today { self.st.day } else { e.day };
                match (f, e.minutes) {
                    (Field::Todo, None) => {
                        self.st.todos.push(Todo { text: e.title, done: false, day });
                        self.todos_changed();
                    }
                    (_, m) => {
                        self.st.own.push(OwnEvent { title: e.title, start: day.at(m.unwrap_or(0)) });
                        self.events_changed();
                        if f == Field::Todo {
                            self.st.day = day;
                        }
                    }
                }
                clear(self);
            }
            Field::Timer => {
                if let Some(s) = quickadd::duration(&text) {
                    clear(self);
                    self.set_field(None);
                    self.timer(s, false);
                }
            }
            Field::WifiPassword => {
                if let Some(ssid) = self.st.wifi_ask.take() {
                    let _ = self.to.net.send(net::Cmd::Connect(ssid, Some(self.st.draft(f).to_string())));
                }
                clear(self);
                self.set_field(None);
                self.dirty |= topic::VIEW;
            }
            Field::Town => {
                if let Some(t) = self.st.towns.first().cloned() {
                    clear(self);
                    self.set_field(None);
                    self.set(|c| c.weather.town = Some(t));
                }
            }
            Field::Calendar => {
                let url = text.replacen("webcal://", "https://", 1);
                if url.starts_with("http://") {
                    self.say(tr("Only addresses that start with https:// work"), "");
                } else if url.starts_with("https://") {
                    clear(self);
                    self.set_field(None);
                    self.set(|c| {
                        if !c.feeds.calendars.contains(&url) {
                            c.feeds.calendars.push(url)
                        }
                    });
                }
            }
            Field::Limits => {
                // Explorer copies paths in quotes.
                let from = text.trim().trim_matches('"').to_string();
                if from.starts_with("http://") {
                    self.say(tr("Only addresses that start with https:// work"), "");
                } else if from.starts_with("https://") || std::path::Path::new(&from).is_file() {
                    clear(self);
                    self.set_field(None);
                    self.set(|c| {
                        if !c.ai.sources.contains(&from) {
                            c.ai.sources.push(from)
                        }
                    });
                } else if !from.is_empty() {
                    self.say(tr("There is no such file"), &from);
                }
            }
            Field::Name | Field::Font | Field::Github => self.set_field(None),
        }
    }
    /// Fields that hold a setting take effect when they are left.
    pub fn commit_field(&mut self) {
        let Some(f) = self.st.field else { return };
        let t = self.st.draft(f).trim().to_string();
        match f {
            Field::Name => self.set(|c| c.general.name = t),
            Field::Font => self.set(|c| c.look.font = t),
            Field::Github => {
                // A pasted address of the profile is fine too.
                let name = t.trim_end_matches('/').rsplit(['/', '@']).next().unwrap_or("").to_string();
                self.set(|c| c.feeds.github = name)
            }
            _ => {}
        }
    }

    /// The colour under the pointer, and the click that takes it.
    pub fn picked(&mut self, p: Option<(smooth_core::color::Color, i32, i32, bool)>) {
        self.shown.picker = None;
        self.dirty |= topic::VIEW;
        let Some((c, x, y, taken)) = p else { return };
        let hex = c.hex();
        if taken {
            self.copy(&hex);
            self.keep(StashKind::Text(hex.clone()));
            self.say(tr("Copied"), &hex);
        } else {
            self.cursor_tip(hex, x, y);
        }
    }

    /// To-dos ticked off before today have done their duty.
    pub fn tidy(&mut self) {
        let today = self.st.today();
        self.st.todos.retain(|t| !(t.done && t.day < today));
        let old = self.st.now - 90 * 86400;
        self.st.own.retain(|e| e.start > old);
    }
}

#[derive(Debug, PartialEq, Eq)]
enum MediaTarget {
    Windows(Vec<isize>, Option<String>),
    LaunchApp(String),
    LaunchRaw(String),
}

fn path_file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

fn path_stem_lower(path: &str) -> String {
    let name = path_file_name(path);
    name.strip_suffix(".exe")
        .or_else(|| name.strip_suffix(".EXE"))
        .or_else(|| name.rsplit_once('.').map(|(s, _)| s))
        .unwrap_or(name)
        .to_ascii_lowercase()
}

fn media_tokens(source: &str) -> Vec<String> {
    let mut out = Vec::new();
    let low = source.trim().to_ascii_lowercase();
    if low.is_empty() {
        return out;
    }
    let stem = path_stem_lower(&low);
    if !stem.is_empty() && !stem.contains('!') {
        out.push(stem);
    }
    if let Some((pkg, app_part)) = low.split_once('!') {
        let app_stem = path_stem_lower(app_part);
        if !app_stem.is_empty() && !matches!(app_stem.as_str(), "app" | "application" | "main") {
            out.push(app_stem);
        }
        let family = pkg.split('_').next().unwrap_or(pkg);
        if !family.is_empty() {
            out.push(family.to_string());
        }
        if let Some(short) = family.rsplit('.').next() {
            if short.len() >= 3 && !matches!(short, "app" | "desktop" | "windows") {
                out.push(short.to_string());
            }
        }
    }
    out.dedup();
    out
}

fn resolve_media_target(
    source: &str,
    wins_list: &[wins::Win],
    owner: &std::collections::HashMap<isize, String>,
    installed: &[apps::App],
) -> MediaTarget {
    let src_low = source.trim().to_ascii_lowercase();
    let tokens = media_tokens(source);
    let src_pkg = src_low.split('!').next().and_then(|p| p.split('_').next()).unwrap_or("");

    // 1. Exact match against open windows (AUMID, resolved task owner, or exe filename/stem).
    let mut matched: Vec<isize> = wins_list
        .iter()
        .filter(|w| {
            w.aumid.eq_ignore_ascii_case(&src_low)
                || owner.get(&w.hwnd).is_some_and(|o| o.eq_ignore_ascii_case(&src_low))
                || (!w.exe.is_empty() && path_file_name(&w.exe).eq_ignore_ascii_case(path_file_name(&src_low)))
        })
        .map(|w| w.hwnd)
        .collect();

    // 2. Token match against open windows (handles Store AUMID like "SpotifyAB.SpotifyMusic_...!Spotify" <-> Spotify.exe, "Chrome" <-> chrome.exe).
    if matched.is_empty() && !tokens.is_empty() {
        matched = wins_list
            .iter()
            .filter(|w| {
                let exe_stem = path_stem_lower(&w.exe);
                let aumid_low = w.aumid.to_ascii_lowercase();
                tokens.iter().any(|tok| {
                    (!exe_stem.is_empty() && (exe_stem == *tok || (tok.len() >= 4 && exe_stem.contains(tok.as_str()))))
                        || (!aumid_low.is_empty() && tok.len() >= 4 && aumid_low.contains(tok.as_str()))
                }) || (!src_pkg.is_empty() && src_pkg.len() >= 5 && !aumid_low.is_empty() && aumid_low.starts_with(src_pkg))
            })
            .map(|w| w.hwnd)
            .collect();
    }

    if !matched.is_empty() {
        let owner_id = owner.get(&matched[0]).cloned();
        return MediaTarget::Windows(matched, owner_id);
    }

    // 3. Match installed apps (brings tray-minimized Spotify back to foreground cleanly).
    if let Some(app) = installed.iter().find(|a| {
        a.id.eq_ignore_ascii_case(&src_low)
            || (!a.target.is_empty() && path_file_name(&a.target).eq_ignore_ascii_case(path_file_name(&src_low)))
    }) {
        return MediaTarget::LaunchApp(app.id.clone());
    }
    if !tokens.is_empty() {
        if let Some(app) = installed.iter().find(|a| {
            let t_stem = path_stem_lower(&a.target);
            let n_low = a.name.to_ascii_lowercase();
            let id_low = a.id.to_ascii_lowercase();
            tokens.iter().any(|tok| {
                (!t_stem.is_empty() && t_stem == *tok)
                    || n_low == *tok
                    || (tok.len() >= 4 && (n_low.contains(tok.as_str()) || id_low.contains(tok.as_str())))
            })
        }) {
            return MediaTarget::LaunchApp(app.id.clone());
        }
    }

    MediaTarget::LaunchRaw(source.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn win(hwnd: isize, aumid: &str, exe: &str) -> wins::Win {
        wins::Win { hwnd, title: "Spotify".into(), aumid: aumid.into(), exe: exe.into(), pid: 1, minimized: false, monitor: 1 }
    }

    fn app(id: &str, name: &str, target: &str) -> apps::App {
        apps::App { id: id.into(), name: name.into(), target: target.into(), ..Default::default() }
    }

    #[test]
    fn media_click_matches_win32_spotify_window() {
        let w = vec![win(42, "", r"C:\Users\Alex\AppData\Roaming\Spotify\Spotify.exe")];
        let mut owner = HashMap::new();
        owner.insert(42, "Spotify.exe".into());
        assert_eq!(
            resolve_media_target("Spotify.exe", &w, &owner, &[]),
            MediaTarget::Windows(vec![42], Some("Spotify.exe".into()))
        );
    }

    #[test]
    fn media_click_matches_store_spotify_to_win32_window() {
        let w = vec![win(77, "", r"C:\Program Files\WindowsApps\Spotify\Spotify.exe")];
        assert_eq!(
            resolve_media_target("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify", &w, &HashMap::new(), &[]),
            MediaTarget::Windows(vec![77], None)
        );
    }

    #[test]
    fn media_click_launches_installed_app_when_minimized_to_tray() {
        let apps = vec![app("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify", "Spotify", "")];
        assert_eq!(
            resolve_media_target("Spotify.exe", &[], &HashMap::new(), &apps),
            MediaTarget::LaunchApp("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify".into())
        );
    }

    #[test]
    fn media_click_matches_chrome_aumid_to_browser_window() {
        let w = vec![win(99, "Chrome", r"C:\Program Files\Google\Chrome\Application\chrome.exe")];
        assert_eq!(
            resolve_media_target("Chrome", &w, &HashMap::new(), &[]),
            MediaTarget::Windows(vec![99], None)
        );
    }
}
