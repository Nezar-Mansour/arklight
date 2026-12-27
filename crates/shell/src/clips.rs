//! What was copied: keeping it, choosing from it, putting it where the user was writing, and offering
//! a screenshot in the pill.
use crate::app::{file, App, Tick};
use crate::icons::BIG;
use crate::jobs::Copied;
use crate::overlay::Slot;
use crate::state::*;
use crate::surface::Place;
use crate::take::{self, Load};
use crate::ui::Ui;
use crate::views::{clips, topic};
use crate::win;
use smooth_compose::Bitmap;
use smooth_core::config::Island;
use smooth_core::edit::TextBox;
use smooth_core::i18n::tr;
use smooth_core::rect;
use smooth_core::stash::{is_shot, Picture, Sort, Stash, StashKind};
use smooth_core::store;
use smooth_platform::image::Pixels;
use smooth_platform::{apps, clipboard, keys, util, wins};
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};
use windows::Win32::UI::Input::KeyboardAndMouse::*;

/// The launcher had a list of its own before 1.0. It moves here once, and its file goes as soon as the
/// list is saved. Where there is a list already, versions up to 1.0.2 had taken it over: anything missing
/// was deleted by the user.
pub fn adopt(old: &Path, list: &Path) {
    let Ok(text) = std::fs::read_to_string(old) else { return };
    if !list.exists() {
        let Ok(items) = serde_json::from_str::<Vec<serde_json::Value>>(&text) else { return };
        let mut stash = Stash::default();
        // The newest is first in there, and here whatever comes last ends up on top.
        for i in items.iter().rev() {
            if let Some(t) = i["text"].as_str().filter(|t| !t.trim().is_empty()) {
                stash.push(StashKind::Text(t.into()), util::now(), None);
                stash.items[0].pinned = i["pinned"] == true;
            }
        }
        if store::save(list, &stash).is_err() {
            return;
        }
    }
    let _ = std::fs::remove_file(old);
}

/// On its way to where the user was writing.
pub struct Pasting {
    what: Option<StashKind>,
    to: isize,
    since: Instant,
    /// Since when that window has the keyboard.
    there: Option<Instant>,
}
/// On the pointer, on its way into another program.
pub struct Taking {
    id: u64,
    /// What hangs on the pointer, and how large.
    look: Rc<Bitmap>,
    pub size: (f32, f32),
    /// The picture itself, if it is one.
    face: Option<Rc<Bitmap>>,
    pub at: (i32, i32),
    when: Instant,
    /// How fast it goes to the right, in pixels a second, and how far it leans for that.
    speed: f32,
    lean: f32,
}
/// A picture that is about to fly into the pill, and from where.
pub struct Flight {
    pub picture: Rc<Bitmap>,
    pub at: (i32, i32),
    pub width: f32,
    /// It has not been seen yet.
    pub fresh: bool,
}
/// How long a screenshot stays after somebody looked at it, and after a drag that came to nothing.
const LINGER: Duration = Duration::from_millis(2500);
const AGAIN: Duration = Duration::from_secs(5);
/// The Snipping Tool tells about its screenshot too.
const SNIPPING: &str = "Microsoft.ScreenSketch_";
/// How many large pictures stay in memory while the list is open.
const LARGE: usize = 12;

impl App {
    /// Something was copied somewhere.
    pub fn copied(&mut self, c: Copied) {
        // A code that was just offered is already there.
        if let (StashKind::Text(t), Some(code)) = (&c.kind, &self.st.code) {
            if *t == code.digits {
                return;
            }
        }
        if !self.st.cfg.feeds.clipboard || !self.st.cfg.modules.rich_clipboard {
            return;
        }
        let shot = c.picture.is_some_and(|p| p.shot);
        // Its editor copies after every stroke. Only the last version is worth keeping.
        let front = wins::foreground();
        let editing = shot && self.st.wins.iter().any(|w| w.hwnd == front && is_shot(&w.exe, None));
        if let Some(old) = self.sketch.take().filter(|_| editing) {
            if self.st.stash.items.first().is_some_and(|i| i.id == old && !i.pinned && i.kind != c.kind) {
                let gone = self.st.stash.remove(old);
                self.forget_pictures(gone);
            }
        }
        self.keep_as(c.kind, c.picture);
        let Some(id) = self.st.stash.items.first().map(|i| i.id) else { return };
        if editing {
            self.sketch = Some(id);
        } else if let Some(p) = c.small.filter(|_| shot) {
            self.offer(id, p);
        }
    }
    pub fn keep(&mut self, k: StashKind) {
        self.keep_as(k, None);
    }
    fn keep_as(&mut self, k: StashKind, p: Option<Picture>) {
        let gone = self.st.stash.push(k, util::now(), p);
        self.forget_pictures(gone);
    }
    /// The list has changed, and these pictures are no longer in it.
    pub fn forget_pictures(&mut self, gone: Vec<String>) {
        let ours = file("stash");
        for p in gone {
            let path = std::path::Path::new(&p);
            if path.starts_with(&ours) {
                let mut icons = self.st.icons.borrow_mut();
                icons.remove(&format!("preview:{p}"));
                icons.remove(&format!("{BIG}{p}"));
                let _ = std::fs::remove_file(path);
                // Its folder goes with it; one that is not empty stays by itself.
                if let Some(dir) = path.parent().filter(|d| *d != ours) {
                    let _ = std::fs::remove_dir(dir);
                }
            }
        }
        if self.st.shot.is_some_and(|s| self.st.stash.get(s.id).is_none()) {
            self.drop_shot();
        }
        self.st.clip_picked.retain(|id| self.st.stash.get(*id).is_some());
        if self.panel() == Some(&What::Clips) {
            self.list_clips();
        }
        self.unsaved.stash = true;
        self.after(Tick::Save, 500);
        self.dirty |= topic::LISTS;
    }
    /// Large pictures come in one by one while somebody goes through the list.
    pub fn thin_out(&mut self) {
        let shot = self.st.shot.and_then(|s| Some(format!("{BIG}{}", self.st.stash.get(s.id)?.face()?)));
        let open = matches!(self.panel(), Some(What::Clips | What::Shot));
        let mut icons = self.st.icons.borrow_mut();
        let n = icons.keys().filter(|k| k.starts_with(BIG)).count();
        if !open && n > 0 || n > LARGE {
            icons.retain(|k, _| !k.starts_with(BIG) || shot.as_ref() == Some(k));
        }
    }

    // The list.

    /// Look up what the list shows, and stay with what was selected.
    pub fn list_clips(&mut self) {
        let st = &mut self.st;
        let on = st.clips.get(st.selected).copied();
        st.clips = st.stash.find(st.draft(Field::Clips), st.sort);
        let at = on.and_then(|o| st.clips.iter().position(|c| *c == o));
        st.selected = at.unwrap_or(st.selected.min(st.clips.len().saturating_sub(1)));
        self.dirty |= topic::LISTS;
    }
    pub fn open_clips(&mut self) {
        self.st.drafts.insert(Field::Clips, TextBox::default());
        self.st.clip_picked.clear();
        self.st.now = util::local_now();
        self.sort_clips(Sort::All);
        self.set_field(Some(Field::Clips));
    }

    pub fn toggle_clip_pick(&mut self, id: u64) {
        if let Some(pos) = self.st.clip_picked.iter().position(|x| *x == id) {
            self.st.clip_picked.remove(pos);
        } else if self.st.stash.get(id).is_some() {
            self.st.clip_picked.push(id);
        }
        self.dirty |= topic::VIEW;
    }

    pub fn copy_picked_clips(&mut self) {
        let Some(load) = picked_load(&self.st.stash, &self.st.clip_picked) else { return };
        let n = self.st.clip_picked.len();
        let ok = if self.run.hands_off {
            true
        } else {
            match load {
                Load::Files(paths) => {
                    let existing: Vec<String> = paths.into_iter().filter(|p| std::path::Path::new(p).exists()).collect();
                    if existing.is_empty() {
                        self.say(tr("It is no longer there"), tr("The file was moved or deleted"));
                        false
                    } else if existing.len() == 1 && smooth_core::stash::is_picture(&existing[0]) {
                        std::fs::read(&existing[0])
                            .ok()
                            .is_some_and(|b| clipboard::write(self.link_host(), &clipboard::Clip::Png(b)))
                    } else {
                        clipboard::write(self.link_host(), &clipboard::Clip::Files(existing))
                    }
                }
                Load::Text(t) => clipboard::write(self.link_host(), &clipboard::Clip::Text(t)),
            }
        };
        if ok {
            self.st.clip_picked.clear();
            self.close(true);
            self.say(tr("Copied"), &if n == 1 { "1 item".into() } else { format!("{n} items") });
        }
    }
    pub fn sort_clips(&mut self, s: Sort) {
        self.st.sort = s;
        self.first_clip();
    }
    /// Another list: begin at its top.
    pub fn first_clip(&mut self) {
        self.st.clips.clear();
        self.list_clips();
        self.st.selected = self.st.newest();
        self.reveal = true;
        self.dirty |= topic::VIEW;
    }
    /// The pointer has moved: what it is on is selected.
    pub fn point_clip(&mut self) {
        if self.panel() != Some(&What::Clips) || self.shown.menu.is_some() {
            return;
        }
        let Some((h, slot, Some(place @ Place::Body(_)))) = self.hover else { return };
        let Some(Act::Paste(id)) = self.screens.iter().find(|s| s.input == h).and_then(|s| s.spot(slot, place)).map(|(s, _)| s.act.clone()) else { return };
        if let Some(i) = self.st.clips.iter().position(|c| *c == id).filter(|i| *i != self.st.selected) {
            self.st.selected = i;
            self.dirty |= topic::VIEW;
        }
    }
    /// The keyboard in the list; `false` when the key means nothing there.
    pub fn clips_key(&mut self, k: VIRTUAL_KEY, ctrl: bool) -> bool {
        if self.panel() != Some(&What::Clips) || self.focus.is_some() || self.shown.menu.is_some() {
            return false;
        }
        let (n, at) = (self.st.clips.len(), self.st.selected);
        let grid = self.st.sort == Sort::Pictures;
        let row = if grid { clips::COLS } else { 1 };
        let last = n.saturating_sub(1);
        let on = self.st.clips.get(at).copied();
        let to = match k {
            VK_UP if at >= row => at - row,
            // The last row may be a short one.
            VK_DOWN if at / row < last / row => (at + row).min(last),
            VK_UP | VK_DOWN => at,
            VK_LEFT if grid => at.saturating_sub(1),
            VK_RIGHT if grid => (at + 1).min(last),
            VK_PRIOR => at.saturating_sub(row * clips::PAGE),
            VK_NEXT => (at + row * clips::PAGE).min(last),
            VK_HOME if ctrl => 0,
            VK_END if ctrl => last,
            VK_TAB if ctrl => {
                let i = Sort::ALL.iter().position(|s| *s == self.st.sort).unwrap_or(0);
                self.sort_clips(Sort::ALL[(i + 1) % Sort::ALL.len()]);
                return true;
            }
            _ => {
                let Some(id) = on else { return false };
                let text = self.st.drafts.get(&Field::Clips);
                let act = match k {
                    VK_SPACE if ctrl => Act::StashPick(id),
                    VK_RETURN if !self.st.clip_picked.is_empty() => Act::StashCopyPicked,
                    VK_RETURN if ctrl => Act::StashCopy(id),
                    VK_RETURN => Act::Paste(id),
                    VK_P if ctrl => Act::StashPin(id),
                    VK_E if ctrl => Act::EditText(id),
                    // These belong to the text of the search as long as they can do something there.
                    VK_C if ctrl && !self.st.clip_picked.is_empty() && text.is_none_or(|t| t.selected().is_empty()) => Act::StashCopyPicked,
                    VK_C if ctrl && text.is_none_or(|t| t.selected().is_empty()) => Act::StashCopy(id),
                    VK_DELETE if text.is_none_or(|t| t.selected().is_empty() && t.caret == t.len()) => Act::StashDelete(id),
                    _ => return false,
                };
                self.act(act, self.keyboard());
                return true;
            }
        };
        self.st.selected = to;
        self.reveal = true;
        self.dirty |= topic::VIEW;
        true
    }

    // Using it.

    /// Put it on the clipboard, if it is still there.
    fn put(&mut self, k: &StashKind) -> bool {
        // Automatic checks leave the user's clipboard alone.
        if self.run.hands_off {
            return true;
        }
        let clip = match k {
            StashKind::Text(t) | StashKind::Code { code: t, .. } => Some(clipboard::Clip::Text(t.clone())),
            StashKind::Files(f) => Some(f.iter().filter(|f| std::path::Path::new(f).exists()).cloned().collect::<Vec<_>>()).filter(|f| !f.is_empty()).map(clipboard::Clip::Files),
            StashKind::Image(p) => std::fs::read(p).ok().map(clipboard::Clip::Png),
        };
        match clip {
            Some(c) => clipboard::write(self.link_host(), &c),
            None => {
                self.say(tr("It is no longer there"), tr("The file was moved or deleted"));
                false
            }
        }
    }
    pub fn copy_item(&mut self, id: u64) {
        let Some(k) = self.st.stash.get(id).map(|i| i.kind.clone()) else { return };
        if self.put(&k) {
            self.keep(k);
            self.close(true);
            self.say(tr("Copied"), "");
        }
    }
    /// Copy it, go back to the window the user was in, and press Ctrl+V there.
    pub fn paste(&mut self, id: u64) {
        let Some(k) = self.st.stash.get(id).map(|i| i.kind.clone()) else { return };
        let to = self.before();
        // Windows does not pass keys on to a program that may do more than we may.
        let blocked = to == 0 || !wins::exists(to) || wins::is_shell(wins::pid(util::hwnd(to))) || wins::elevated(wins::pid(util::hwnd(to))) && !wins::elevated(std::process::id());
        if blocked || self.run.hands_off {
            return self.copy_item(id);
        }
        // Moving up is for when nobody is looking any more.
        self.close(false);
        self.keep(k.clone());
        self.pasting = Some(Pasting { what: Some(k), to, since: Instant::now(), there: None });
        self.later(Tick::Paste, 0);
    }
    /// The next step on the way. It waits for the keys that chose it to be released: an Enter that is
    /// still down would repeat in the other window, and in a chat that sends the message.
    pub fn go_on_pasting(&mut self) {
        let Some(mut p) = self.pasting.take() else { return };
        if let Some(k) = p.what.take() {
            if !self.put(&k) {
                return;
            }
            wins::activate(p.to);
        }
        if p.since.elapsed() > Duration::from_secs(3) || !wins::exists(p.to) {
            return self.say(tr("Copied"), tr("Ctrl+V puts it where you want it"));
        }
        if wins::foreground() != p.to {
            p.there = None;
        } else if !keys::busy() {
            // The window needs a moment to give the keyboard to the field that had it.
            if p.there.get_or_insert_with(Instant::now).elapsed() >= Duration::from_millis(30) {
                return keys::paste();
            }
        }
        self.pasting = Some(p);
        self.after(Tick::Paste, 12);
    }

    // A screenshot on offer.

    fn offer(&mut self, id: u64, p: Pixels) {
        if !self.st.cfg.alerts.shots || !self.st.cfg.modules.screenshot_flyin || self.game {
            return;
        }
        let Some(path) = self.st.stash.get(id).and_then(|i| i.face()).map(str::to_string) else { return };
        let now = Instant::now();
        if !self.shots.accept(id, now) {
            return;
        }
        self.stop_flight();
        let b = Bitmap::new(p.w, p.h, p.bgra);
        self.st.icons.borrow_mut().insert(format!("{BIG}{path}"), Some(b.clone()));
        if self.st.toast.as_ref().is_some_and(|t| t.note.aumid.starts_with(SNIPPING)) {
            self.st.toast = None;
        }
        // The old one makes room.
        if self.panel() == Some(&What::Shot) {
            self.close(false);
        }
        let away = !self.motion.flight().is_zero();
        let until = now + Duration::from_secs(self.st.cfg.alerts.seconds as u64) + self.motion.flight();
        self.st.shot = Some(Shot { id, until, away, is_download: false });
        self.flight = away.then(|| Flight { picture: b, at: self.pointer(), width: 230.0, fresh: true });
        self.dirty |= topic::PILL | topic::NOTES;
    }

    /// Fly a newly finished `%USERPROFILE%\Downloads` file straight into the Dynamic Island Pill & Stash.
    pub fn offer_download(&mut self, path: String) {
        if !self.st.cfg.modules.downloads_flyin || self.game {
            return;
        }
        if !std::path::Path::new(&path).is_file() {
            return;
        }
        self.keep_as(StashKind::Files(vec![path]), None);
        let Some(id) = self.st.stash.items.first().map(|i| i.id) else { return };
        self.stop_flight();
        if self.panel() == Some(&What::Shot) {
            self.close(false);
        }
        let until = Instant::now() + Duration::from_secs(self.st.cfg.alerts.seconds.max(6) as u64);
        self.st.shot = Some(Shot { id, until, away: false, is_download: true });
        self.dirty |= topic::PILL | topic::NOTES | topic::LISTS;
    }

    /// Copy every item currently staged on the Drop Shelf to the Windows clipboard.
    pub fn copy_shelf(&mut self) {
        let Some(load) = self.st.shelf.load() else { return };
        let n = self.st.shelf.len();
        let ok = if self.run.hands_off {
            true
        } else {
            match load {
                Load::Files(paths) => {
                    if paths.len() == 1 && smooth_core::stash::is_picture(&paths[0]) {
                        std::fs::read(&paths[0])
                            .ok()
                            .is_some_and(|b| clipboard::write(self.link_host(), &clipboard::Clip::Png(b)))
                    } else {
                        clipboard::write(self.link_host(), &clipboard::Clip::Files(paths))
                    }
                }
                Load::Text(t) => clipboard::write(self.link_host(), &clipboard::Clip::Text(t)),
            }
        };
        if ok {
            self.say("Copied from Drop Shelf", &if n == 1 { "1 item".into() } else { format!("{n} items") });
        }
    }

    /// Package all files on the Drop Shelf into a ZIP archive in `%USERPROFILE%\Downloads`.
    pub fn zip_shelf(&mut self) {
        match self.st.shelf.zip_to_downloads() {
            Ok(dest) => {
                let path_str = dest.to_string_lossy().into_owned();
                let name = dest.file_name().map_or_else(|| "bundle.zip".into(), |n| n.to_string_lossy().into_owned());
                self.say("Zipped Drop Shelf", &name);
                if self.st.cfg.modules.downloads_flyin {
                    self.offer_download(path_str);
                } else {
                    util::thread("reveal-zip", move || util::reveal(&path_str));
                }
            }
            Err(e) => self.say("Could not zip Drop Shelf", &e),
        }
    }
    /// The pill knows where the picture goes, so off it flies.
    pub fn take_off(&mut self) {
        let Some(f) = self.flight.take() else { return };
        let m = util::monitor_at(f.at.0, f.at.1);
        let (st, motion) = (&self.st, self.motion);
        let time = self.screens.iter_mut().find(|s| s.m.id == m).and_then(|s| s.fly(st, motion, &f));
        // Switch from the moving picture to the thumbnail in the same compositor update.
        self.at(Tick::Land, Instant::now() + time.unwrap_or_default());
    }
    pub fn land(&mut self) {
        let Some(s) = self.st.shot.as_mut().filter(|s| s.away) else { return };
        s.away = false;
        self.dirty |= topic::PILL;
        for screen in &mut self.screens {
            if screen.end_flight() {
                screen.land(Island::Pill, self.motion);
            }
        }
    }

    fn stop_flight(&mut self) {
        self.cancel(Tick::Land);
        self.flight = None;
        for screen in &mut self.screens {
            screen.end_flight();
        }
    }

    /// Its time is up, unless somebody is busy with it.
    pub fn shot_expires(&mut self) {
        let now = Instant::now();
        let Some(s) = self.st.shot.filter(|s| s.until <= now) else { return };
        let looking = self.panel() == Some(&What::Shot) || self.shown.menu.is_some() || self.taking.is_some() || matches!(self.hover, Some((_, Slot::Bar(Island::Pill), _)));
        if looking {
            self.st.shot = Some(Shot { until: now + LINGER, ..s });
        } else {
            self.drop_shot();
        }
    }
    pub fn drop_shot(&mut self) {
        if self.st.shot.take().is_some() {
            self.stop_flight();
            if self.panel() == Some(&What::Shot) {
                self.close(false);
            }
            self.dirty |= topic::PILL | topic::NOTES;
            self.thin_out();
        }
    }
    /// Is this the Snipping Tool telling what the pill already shows?
    pub fn told_by_shot(&self, aumid: &str) -> bool {
        aumid.starts_with(SNIPPING) && self.shots.recent(Instant::now())
    }
    pub fn draw_on(&mut self, path: String) {
        self.expect(None);
        self.close(false);
        self.drop_shot();
        util::thread("edit", move || {
            apps::draw_on(&path);
        });
    }

    /// Open a clipboard text entry in a floating Liquid Glass Text Pad.
    pub fn edit_text(&mut self, id: u64) {
        let Some(text) = self.st.stash.get(id).and_then(|i| match &i.kind {
            StashKind::Text(t) | StashKind::Code { code: t, .. } => Some(t.clone()),
            _ => None,
        }) else {
            return;
        };
        let to = self.before().max(0);
        let target = if to != 0 && wins::exists(to) { to } else { self.in_use().unwrap_or(0) };
        self.close(false);
        crate::text_pad::open(Some(id), text, self.st.pal, self.link.clone(), target);
    }

    /// Open a floating Liquid Glass Text Pad with arbitrary initial text (or blank).
    pub fn open_text_pad(&mut self, initial: String) {
        let to = self.before().max(0);
        let target = if to != 0 && wins::exists(to) { to } else { self.in_use().unwrap_or(0) };
        self.close(false);
        crate::text_pad::open(None, initial, self.st.pal, self.link.clone(), target);
    }

    /// Apply edits sent back from a Floating Clipboard Text Pad (update Stash, copy, optional paste).
    pub fn text_pad_done(&mut self, stash_id: Option<u64>, text: String, paste_to: Option<isize>) {
        if let Some(id) = stash_id {
            if let Some(item) = self.st.stash.items.iter_mut().find(|i| i.id == id) {
                item.kind = StashKind::Text(text.clone());
                item.at = util::now();
                self.unsaved.stash = true;
                self.after(Tick::Save, 500);
                self.dirty |= topic::LISTS;
            } else if !text.is_empty() {
                self.keep(StashKind::Text(text.clone()));
            }
        } else if !text.is_empty() {
            self.keep(StashKind::Text(text.clone()));
        }
        let kind = StashKind::Text(text);
        if let Some(to) = paste_to.filter(|h| *h != 0 && wins::exists(*h)) {
            let blocked = wins::is_shell(wins::pid(util::hwnd(to)))
                || wins::elevated(wins::pid(util::hwnd(to))) && !wins::elevated(std::process::id());
            if !blocked && !self.run.hands_off {
                self.pasting = Some(Pasting { what: Some(kind), to, since: Instant::now(), there: None });
                self.later(Tick::Paste, 0);
                return;
            }
        }
        let _ = self.put(&kind);
        self.say(tr("Copied"), "Updated from Text Pad");
    }

    // Dragging it into another program.

    pub fn take_out(&mut self, id: u64, scale: f32) {
        if id == crate::shelf::TAKE_SHELF_ALL {
            let Some(load) = self.st.shelf.load() else { return };
            let n = self.st.shelf.len();
            let label = if n == 1 {
                self.st.shelf.items[0].label.clone()
            } else {
                format!("Drop Shelf · {n} items")
            };
            let w = (self.gfx.shared.measure(&label, 13.0, 600, None).0 + 54.0).clamp(120.0, 290.0);
            let h = 44.0;
            let (pw, ph) = ((w * scale).ceil() as u32, (h * scale).ceil() as u32);
            let (st, monitor) = (&self.st, self.st.monitor);
            let drawn = self.gfx.offscreen(pw, ph, scale, |p| {
                let a = p.area();
                let mut ui = Ui::new(p, st, crate::ui::Ctx { apps: 0, monitor, w, h });
                let c = ui.c;
                ui.p.fill(a, 14.0, if c.dark { smooth_core::color::rgb(0x22242c) } else { smooth_core::color::rgb(0xf6f6f8) });
                ui.p.stroke(a, 14.0, 1.4, c.accent);
                let mut r = a.inset(8.0, 7.0);
                let badge = r.cut_left(28.0).center(26.0, 26.0);
                ui.p.fill(badge, 13.0, c.accent);
                ui.center(&n.to_string(), badge, 12.0, 700, c.on_accent);
                r.cut_left(9.0);
                ui.text(&label, r, 13.0, 600, c.text);
                ui.out = Default::default();
            });
            let Ok(bgra) = drawn else { return };
            win::capture(None);
            self.close(true);
            self.taking = Some(Taking {
                id,
                look: Bitmap::new(pw, ph, bgra),
                size: (w, h),
                face: None,
                at: self.pointer(),
                when: Instant::now(),
                speed: 0.0,
                lean: 0.0,
            });
            self.aside();
            self.hang();
            if self.run.hands_off || !take::start(&self.link, load) {
                self.taken(false);
            }
            return;
        }
        let Some(item) = self.st.stash.get(id).cloned() else { return };
        let batch_n = if self.st.clip_picked.contains(&id) && self.st.clip_picked.len() > 1 {
            self.st.clip_picked.len()
        } else {
            1
        };
        let load = if batch_n > 1 {
            match picked_load(&self.st.stash, &self.st.clip_picked) {
                Some(l) => {
                    self.st.clip_picked.clear();
                    l
                }
                None => return,
            }
        } else {
            match &item.kind {
                StashKind::Text(t) | StashKind::Code { code: t, .. } => Load::Text(t.clone()),
                StashKind::Files(f) => Load::Files(f.clone()),
                StashKind::Image(p) => Load::Files(vec![p.clone()]),
            }
        };
        // What hangs on the pointer: the picture, or a scrap with the text or the name on it.
        let face = item.face().and_then(|p| [BIG, "preview:"].iter().find_map(|k| self.st.icons.borrow().get(&format!("{k}{p}")).cloned().flatten()));
        let (w, h) = match &face {
            Some(b) => {
                let k = (200.0 / b.w as f32).min(150.0 / b.h as f32).min(1.0);
                ((b.w as f32 * k).max(24.0), (b.h as f32 * k).max(24.0))
            }
            None => {
                let label = if batch_n > 1 { format!("{batch_n} items") } else { clips::title(&item) };
                ((self.gfx.shared.measure(&label, 13.0, 400, None).0 + 62.0).clamp(90.0, 280.0), 44.0)
            }
        };
        let (pw, ph) = ((w * scale).ceil() as u32, (h * scale).ceil() as u32);
        let (st, monitor) = (&self.st, self.st.monitor);
        let drawn = self.gfx.offscreen(pw, ph, scale, |p| {
            let a = p.area();
            match &face {
                Some(b) => {
                    p.image(b, a, 12.0, 1.0);
                    p.stroke(a, 12.0, 1.0, st.pal.line);
                    if batch_n > 1 {
                        let badge = rect(a.right() - 30.0, a.y + 6.0, 24.0, 24.0);
                        p.fill(badge, 12.0, st.pal.accent);
                        p.text(
                            &batch_n.to_string(),
                            badge,
                            smooth_compose::TextStyle { size: 12.0, weight: 700, align: smooth_compose::Align::Center, color: st.pal.on_accent, wrap: false },
                        );
                    }
                }
                None => {
                    let mut ui = Ui::new(p, st, crate::ui::Ctx { apps: 0, monitor, w, h });
                    let c = ui.c;
                    ui.p.fill(a, 13.0, if c.dark { smooth_core::color::rgb(0x26262b) } else { smooth_core::color::rgb(0xf6f6f8) });
                    let mut r = a.inset(7.0, 7.0);
                    clips::tile(&ui, &item, r.cut_left(30.0), 9.0);
                    r.cut_left(9.0);
                    let label = if batch_n > 1 { format!("{batch_n} items") } else { clips::title(&item) };
                    ui.text(&label, rect(r.x, r.y, r.w, r.h), 13.0, 400, c.text);
                    ui.out = Default::default();
                }
            }
        });
        let Ok(bgra) = drawn else { return };
        win::capture(None);
        // Back to the program the user came from, which is often where it goes.
        self.close(true);
        // It is on the pointer now, and no longer in the pill.
        if let Some(s) = self.st.shot.as_mut().filter(|s| s.id == id) {
            s.away = true;
            self.stop_flight();
            self.dirty |= topic::PILL;
        }
        self.taking = Some(Taking { id, look: Bitmap::new(pw, ph, bgra), size: (w, h), face, at: self.pointer(), when: Instant::now(), speed: 0.0, lean: 0.0 });
        self.aside();
        self.hang();
        if self.run.hands_off || !take::start(&self.link, load) {
            self.taken(false);
        }
    }
    /// The pointer goes somewhere with it.
    pub fn drag_on(&mut self) {
        let (at, calm) = (self.pointer(), self.motion.flight().is_zero());
        let Some(t) = self.taking.as_mut().filter(|t| t.at != at) else { return };
        let secs = t.when.elapsed().as_secs_f32().max(0.001);
        // Smoothed over some 50 ms, because single steps of a mouse say little.
        t.speed += ((at.0 - t.at.0) as f32 / secs - t.speed) * (secs / 0.05).min(1.0);
        let lean = if calm { 0.0 } else { (t.speed * -0.006).clamp(-10.0, 10.0) };
        // Small differences are not worth a new start of the spring.
        if (lean - t.lean).abs() > 1.0 {
            t.lean = lean;
        }
        let other = util::monitor_at(at.0, at.1) != util::monitor_at(t.at.0, t.at.1);
        (t.at, t.when) = (at, Instant::now());
        self.later(Tick::Level, 70);
        if other {
            self.aside();
        }
        self.hang();
    }
    /// The pointer has stopped.
    pub fn level(&mut self) {
        if let Some(t) = &mut self.taking {
            (t.speed, t.lean) = (0.0, 0.0);
            self.hang();
        }
    }
    fn hang(&mut self) {
        let Some(t) = &self.taking else { return };
        for s in &mut self.screens {
            let _ = s.hold(self.motion, &t.look, t.size, t.at, t.lean);
        }
    }
    /// It was let go of, over a program that took it or not.
    pub fn taken(&mut self, yes: bool) {
        let Some(t) = self.taking.take() else { return };
        self.cancel(Tick::Level);
        let shot = self.st.shot.filter(|s| s.id == t.id);
        // A screenshot nobody wanted returns to the pill.
        let back = t.face.filter(|_| shot.is_some() && !yes && !self.motion.flight().is_zero());
        for s in &mut self.screens {
            s.let_go(self.motion, back.is_none());
        }
        if let Some(s) = shot {
            if yes {
                self.drop_shot();
            } else {
                self.st.shot = Some(Shot { until: Instant::now() + AGAIN, away: back.is_some(), ..s });
                self.flight = back.map(|picture| Flight { picture, at: self.pointer(), width: t.size.0, fresh: false });
                self.dirty |= topic::PILL | topic::NOTES;
            }
        }
        self.aside();
    }
}

/// Build a combined multi-file or joined-text drag/copy payload from picked Stash IDs.
fn picked_load(stash: &Stash, ids: &[u64]) -> Option<Load> {
    let items: Vec<&smooth_core::stash::StashItem> = ids.iter().filter_map(|id| stash.get(*id)).collect();
    if items.is_empty() {
        return None;
    }
    let all_files = items.iter().all(|i| matches!(i.kind, StashKind::Image(_) | StashKind::Files(_)));
    if all_files {
        let mut paths = Vec::new();
        for i in items {
            match &i.kind {
                StashKind::Image(p) => {
                    if !paths.contains(p) {
                        paths.push(p.clone());
                    }
                }
                StashKind::Files(v) => {
                    for p in v {
                        if !paths.contains(p) {
                            paths.push(p.clone());
                        }
                    }
                }
                _ => {}
            }
        }
        return (!paths.is_empty()).then_some(Load::Files(paths));
    }
    let texts: Vec<String> = items
        .into_iter()
        .map(|i| match &i.kind {
            StashKind::Text(t) | StashKind::Code { code: t, .. } => t.clone(),
            StashKind::Image(p) => p.clone(),
            StashKind::Files(f) => f.join("\n"),
        })
        .collect();
    Some(Load::Text(texts.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picked_load_batches_multiple_images_as_files_and_texts_as_lines() {
        let mut s = Stash::default();
        s.push(StashKind::Image(r"C:\shots\1.png".into()), 1, None);
        s.push(StashKind::Image(r"C:\shots\2.png".into()), 2, None);
        s.push(StashKind::Text("hello".into()), 3, None);
        s.push(StashKind::Text("world".into()), 4, None);
        let id1 = s.items[3].id;
        let id2 = s.items[2].id;
        let id3 = s.items[1].id;
        let id4 = s.items[0].id;
        match picked_load(&s, &[id1, id2]) {
            Some(Load::Files(f)) => assert_eq!(f, vec![r"C:\shots\1.png", r"C:\shots\2.png"]),
            other => panic!("expected multi-file Load, got {other:?}"),
        }
        match picked_load(&s, &[id3, id4]) {
            Some(Load::Text(t)) => assert_eq!(t, "hello\nworld"),
            other => panic!("expected joined text Load, got {other:?}"),
        }
    }
    #[test]
    fn the_old_list_moves_over_once() {
        let dir = std::env::temp_dir().join(format!("arklight-adopt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (old, list) = (dir.join("clipboard.json"), dir.join("stash.json"));
        let json = r#"[{"text":"kept","pinned":true},{"text":"new"},{"text":"  "},{"text":"old","pinned":false}]"#;
        let texts = || {
            let s: Stash = store::load(&list);
            s.items.iter().map(|i| (i.kind.clone(), i.pinned)).collect::<Vec<_>>()
        };
        let clip = |t: &str, pinned| (StashKind::Text(t.into()), pinned);

        std::fs::write(&old, json).unwrap();
        adopt(&old, &list);
        assert_eq!(texts(), [clip("kept", true), clip("new", false), clip("old", false)]);
        assert!(!old.exists());

        // What the user has deleted since then stays deleted.
        store::save(&list, &Stash::default()).unwrap();
        std::fs::write(&old, json).unwrap();
        adopt(&old, &list);
        assert!(texts().is_empty() && !old.exists());

        // A file that makes no sense is left alone.
        std::fs::remove_file(&list).unwrap();
        std::fs::write(&old, "not json").unwrap();
        adopt(&old, &list);
        assert!(old.exists() && !list.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
