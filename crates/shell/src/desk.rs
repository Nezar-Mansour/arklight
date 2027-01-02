//! The icons on the desktop, as tiles of the same glass the bar is made of.
//!
//! Every screen with icons gets a pair of windows like the bar has, only that these lie on the
//! desktop itself: above the wallpaper, below every program. Where the icons are is still up to
//! Explorer, unless they are collected on one sheet of glass. Beside the tiles the desktop takes the clicks, as always.
use crate::app::App;
use crate::jobs::{Link, Msg};
use crate::state::State;
use crate::win::{self, Button, Ev};
use smooth_compose::glass::{fade, scale};
use smooth_compose::parts::Frame;
use smooth_compose::{Align, Backdrop, Bitmap, Gfx, Glass, GlassStyle, Layer, Painter, Shape, TextStyle};
use smooth_core::color::Color;
use smooth_core::{rect, Rect};
use smooth_motion::Motion;
use smooth_platform::desktop::{self, Icons, Item};
use smooth_platform::util::{self, Monitor};
use std::rc::Rc;
use std::time::{Duration, Instant};
use windows::core::*;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;
use windows_numerics::Vector3;

/// Sizes in parts of Explorer's cell, so nothing overlaps whatever size the icons are set to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub tile: Rect,
    pub icon: Rect,
    pub label: Rect,
    pub radius: f32,
}

/// Where the parts of one icon go, in pixels, seen from the corner of its cell.
pub fn place(cell: (i32, i32), size: i32, k: f32) -> Place {
    let (w, h) = (cell.0 as f32, cell.1 as f32);
    // Two lines of text below, and some air between one tile and the next.
    let text = (LABEL * 2.0 * 1.36 * k).ceil();
    let side = (size as f32 * 1.18).min(w - 8.0 * k).min(h - text - 7.0 * k).max(16.0).round();
    let tile = rect(((w - side) / 2.0).round(), 0.0, side, side);
    let icon = tile.center((side * 0.68).round(), (side * 0.68).round());
    let label = rect(0.0, (tile.bottom() + 3.0 * k).round(), w, text);
    Place { tile, icon, label, radius: (side * 0.27).round() }
}
const LABEL: f32 = 11.5;

/// The corners of the sheet, also while it is only a tile: the shadow is made for them.
const SHEET: f32 = 22.0;
/// The side of that tile.
const CLOSED: f32 = 68.0;
/// How long the sheet waits for the pointer to come back, in milliseconds.
pub const LINGER: u64 = 350;

/// All icons of a screen on one sheet of glass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sheet {
    pub r: Rect,
    pub cols: usize,
    cell: (f32, f32),
    pad: f32,
}
impl Sheet {
    /// `at`: where Explorer has its first icon, which keeps clear of a taskbar. All in pixels of the screen.
    pub fn new(n: usize, cell: (i32, i32), at: (f32, f32), screen: (f32, f32), k: f32) -> Sheet {
        let (pad, edge) = ((12.0 * k).round(), (16.0 * k).round());
        let cell = (cell.0 as f32 + (14.0 * k).round(), cell.1 as f32 + (6.0 * k).round());
        let size = |cols: usize| (cols as f32 * cell.0 + 2.0 * pad, n.div_ceil(cols) as f32 * cell.1 + 2.0 * pad);
        // As square as it gets, and wider when that is too high. Below, the bar needs its place.
        let (w, h) = (screen.0 - 2.0 * edge, screen.1 - 2.0 * edge - 80.0 * k);
        let mut cols = (1..=n.max(1)).find(|c| c * c >= n).unwrap_or(1);
        while size(cols).1 > h && size(cols + 1).0 <= w {
            cols += 1;
        }
        let (sw, sh) = size(cols);
        let x = at.0.min(screen.0 - edge - sw).max(edge);
        let y = at.1.min(edge + h - sh).max(edge);
        Sheet { r: rect(x.round(), y.round(), sw, sh), cols, cell, pad }
    }
    /// What is left of it while nobody points at it. It opens from there without moving its corner.
    pub fn closed(&self, k: f32) -> Rect {
        let side = (CLOSED * k).round();
        rect(self.r.x, self.r.y, side, side)
    }
    pub fn cell(&self, i: usize) -> Rect {
        rect(self.r.x + self.pad + (i % self.cols) as f32 * self.cell.0, self.r.y + self.pad + (i / self.cols) as f32 * self.cell.1, self.cell.0, self.cell.1)
    }
}

/// Shorten a name until it fits into two lines.
fn shorten(name: &str, fits: impl Fn(&str) -> bool) -> String {
    if fits(name) {
        return name.to_string();
    }
    let all: Vec<char> = name.chars().collect();
    let (mut lo, mut hi) = (0, all.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let t: String = all[..mid].iter().collect::<String>().trim_end().to_string() + "…";
        if fits(&t) {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    all[..lo].iter().collect::<String>().trim_end().to_string() + "…"
}

struct Tile {
    item: Item,
    /// The whole cell, in pixels of the window.
    cell: Rect,
    /// Its own piece of glass, or on a sheet only some light under the pointer.
    under: Under,
    picture: Layer,
    _label: Layer,
    /// Around the one that is selected.
    ring: Frame,
    /// What the ring goes around.
    shape: Shape,
    /// How large the picture is.
    art: f32,
    drawn: Option<Rc<Bitmap>>,
}

/// The sheet with everything on it, and the small pictures it shows while it is closed.
struct Folder {
    glass: Glass,
    at: Sheet,
    inside: ContainerVisual,
    rings: ContainerVisual,
    small: Layer,
}

enum Under {
    Glass(Box<Glass>),
    Light(Frame),
}

/// One screen.
struct Pane {
    m: Monitor,
    show: isize,
    input: isize,
    _target: DesktopWindowTarget,
    root: ContainerVisual,
    style: GlassStyle,
    sheet: Option<Folder>,
    tiles: Vec<Tile>,
}
impl Drop for Pane {
    fn drop(&mut self) {
        win::destroy(self.input);
        win::destroy(self.show);
    }
}

#[derive(Default)]
pub struct Desk {
    panes: Vec<Pane>,
    icons: Icons,
    /// What the tiles were made for: Explorer's window, and the screens.
    ground: isize,
    monitors: Vec<Monitor>,
    hover: Option<String>,
    selected: Option<String>,
    /// The last click, for the second one.
    clicked: Option<(String, Instant)>,
    down: Option<String>,
    /// The sheets are open, the pointer is on one, and a menu keeps them open.
    open: bool,
    inside: bool,
    pub menu: bool,
    reading: bool,
    again: bool,
}

impl Desk {
    pub fn on(&self) -> bool {
        !self.panes.is_empty()
    }
    fn at(&self, h: isize, x: i32, y: i32) -> Option<String> {
        let p = self.panes.iter().find(|p| p.input == h && (p.sheet.is_none() || self.open))?;
        p.tiles.iter().find(|t| t.cell.contains(x as f32, y as f32)).map(|t| t.item.id.clone())
    }
    fn owns(&self, h: isize) -> bool {
        self.panes.iter().any(|p| p.input == h || p.show == h)
    }
    fn tile(&self, id: &Option<String>) -> Option<&Tile> {
        let id = id.as_ref()?;
        self.panes.iter().flat_map(|p| &p.tiles).find(|t| t.item.id == *id)
    }

    /// Ask Explorer what there is. The answer comes as a message.
    pub fn read(&mut self, link: &Link) {
        if self.reading {
            self.again = true;
            return;
        }
        self.reading = true;
        let link = link.clone();
        util::thread("desktop-read", move || link.send(Msg::Desk(desktop::read().ok())));
    }

    fn build(&mut self, gfx: &Rc<Gfx>, st: &State, motion: Motion, solid: bool) -> Result<()> {
        self.panes.clear();
        let Some(ground) = desktop::ground() else { return Err(Error::empty()) };
        self.ground = ground;
        self.monitors = util::monitors();
        for m in self.monitors.clone() {
            let mine: Vec<&Item> = self.icons.items.iter().filter(|i| i.x >= m.x && i.x < m.x + m.w && i.y >= m.y && i.y < m.y + m.h).collect();
            if !mine.is_empty() {
                self.panes.push(Pane::new(gfx, st, motion, &m, ground, solid, &self.icons, &mine, self.open)?);
            }
        }
        Ok(())
    }

    /// Stay right above the wallpaper.
    pub fn settle(&self) {
        if self.on() {
            let all: Vec<isize> = self.panes.iter().flat_map(|p| [p.input, p.show]).collect();
            win::lay_on(self.ground, &all);
        }
    }
    /// Bring pictures up to date that have arrived in the meantime.
    pub fn pictures(&mut self, st: &State) {
        for p in &mut self.panes {
            let mut new = false;
            for t in &mut p.tiles {
                let now = st.icon(&key(&t.item.id));
                if now.as_ref().map(Rc::as_ptr) != t.drawn.as_ref().map(Rc::as_ptr) {
                    let _ = t.paint(st, now);
                    new = true;
                }
            }
            if new {
                let _ = p.preview(st);
            }
        }
    }

    /// Open or close the sheets.
    fn unfold(&mut self, open: bool, motion: Motion) {
        if std::mem::replace(&mut self.open, open) == open {
            return;
        }
        if !open {
            self.point(None, motion);
            self.select(None, motion);
        }
        for p in &self.panes {
            let _ = p.fold(open, motion, false);
        }
    }
    /// Close them, if the pointer has not come back.
    pub fn rest(&mut self, motion: Motion) {
        if !self.inside && !self.menu {
            self.unfold(false, motion);
        }
    }

    fn point(&mut self, id: Option<String>, motion: Motion) {
        if self.hover == id {
            return;
        }
        let was = std::mem::replace(&mut self.hover, id);
        for (id, on) in [(&was, false), (&self.hover, true)] {
            if let Some(t) = self.tile(id) {
                let _ = t.lift(on, motion);
            }
        }
    }
    fn select(&mut self, id: Option<String>, motion: Motion) {
        if self.selected == id {
            return;
        }
        let was = std::mem::replace(&mut self.selected, id);
        if let Some(t) = self.tile(&was) {
            let _ = t.ring.hide(motion.content_out());
        }
        if let Some(t) = self.tile(&self.selected) {
            let _ = t.mark(motion);
        }
    }
}

/// Icons of the desktop are looked up under a name of their own: a shortcut here is not the app of the same path.
fn key(id: &str) -> String {
    format!("{}{id}", crate::icons::DESK)
}

impl Pane {
    #[allow(clippy::too_many_arguments)]
    fn new(gfx: &Rc<Gfx>, st: &State, motion: Motion, m: &Monitor, ground: isize, solid: bool, icons: &Icons, items: &[&Item], open: bool) -> Result<Pane> {
        let k = m.scale;
        let panel = st.cfg.modules.desktop_panel;
        let (show, input) = win::grounded(m.x, m.y, m.w, m.h, ground)?;
        // From here on the windows go with the pane.
        let made = || -> Result<(DesktopWindowTarget, ContainerVisual, GlassStyle)> {
            let c = &gfx.compositor;
            let target = unsafe { c.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(util::hwnd(show), false)? };
            let root = c.CreateContainerVisual()?;
            target.SetRoot(&root)?;
            let backdrop = if solid { Backdrop::Solid } else { Backdrop::Live };
            let dark = if st.pal.dark { 0.8 } else { 0.5 };
            let (reach, corner) = if panel { (28.0 * k, SHEET * k) } else { (14.0 * k, place(icons.cell, icons.size, k).radius) };
            Ok((target, root, GlassStyle::fitted(gfx, backdrop, reach.round(), corner.round(), dark)?))
        };
        let (target, root, style) = made().inspect_err(|_| {
            win::destroy(input);
            win::destroy(show);
        })?;
        let mut p = Pane { m: m.clone(), show, input, _target: target, root, style, sheet: None, tiles: vec![] };
        let mut items = items.to_vec();
        if panel {
            // Read as Explorer fills the desktop: column after column.
            items.sort_by_key(|i| (i.x, i.y));
            let first = items.iter().fold((f32::MAX, f32::MAX), |a, i| (a.0.min((i.x - m.x) as f32), a.1.min((i.y - m.y) as f32)));
            let s = Sheet::new(items.len(), icons.cell, first, (m.w as f32, m.h as f32), k);
            let glass = Glass::new(gfx, (m.w as f32, m.h as f32))?;
            glass.style(&p.style, &st.pal)?;
            p.root.Children()?.InsertAtTop(&glass.root)?;
            let (inside, rings, small) = (gfx.compositor.CreateContainerVisual()?, gfx.compositor.CreateContainerVisual()?, gfx.layer()?);
            small.visual.SetOffset(Vector3 { X: s.r.x, Y: s.r.y, Z: 0.0 })?;
            glass.content.Children()?.InsertAtTop(&inside)?;
            glass.content.Children()?.InsertAtTop(&small.visual)?;
            glass.above.Children()?.InsertAtTop(&rings)?;
            p.sheet = Some(Folder { glass, at: s, inside, rings, small });
        }
        for (n, i) in items.into_iter().enumerate() {
            let t = Tile::new(gfx, st, &p, motion, icons, i, n)?;
            p.tiles.push(t);
        }
        if let Some(f) = &p.sheet {
            p.fold(open, motion, true)?;
            p.preview(st)?;
            f.glass.pop_in((f.at.r.x, f.at.r.y), motion.popover())?;
        } else {
            p.cells();
        }
        win::visible(show, true);
        win::visible(input, true);
        Ok(p)
    }
    /// Take clicks on the icons, and nowhere else.
    fn cells(&self) {
        let boxes: Vec<_> = self.tiles.iter().map(|t| (t.cell.x as i32, t.cell.y as i32, t.cell.right() as i32, t.cell.bottom() as i32, 0)).collect();
        win::region(self.input, &boxes);
    }
    /// Let the sheet grow out of its tile, or go back into it.
    fn fold(&self, open: bool, motion: Motion, at_once: bool) -> Result<()> {
        let Some(f) = &self.sheet else { return Ok(()) };
        let k = self.m.scale;
        let r = if open { f.at.r } else { f.at.closed(k) };
        let radius = (SHEET * k).round();
        // All of it counts, or the way from one icon to the next would close it.
        win::region(self.input, &[(r.x as i32, r.y as i32, r.right() as i32, r.bottom() as i32, radius as i32)]);
        let spring = if open { motion.panel() } else { motion.retreat() };
        f.glass.move_to(Shape { rect: r, radius }, spring.filter(|_| !at_once))?;
        let time = |t| if at_once { Duration::ZERO } else { t };
        let (full, small, t) = if open { (1.0, 0.0, motion.content_in()) } else { (0.0, 1.0, motion.content_out()) };
        fade(&f.inside, None, full, time(t), Duration::ZERO)?;
        fade(&f.rings, None, full, time(t), Duration::ZERO)?;
        fade(&f.small.visual, None, small, time(motion.content_in()), Duration::ZERO)
    }
    /// The first nine, small.
    fn preview(&self, st: &State) -> Result<()> {
        let Some(f) = &self.sheet else { return Ok(()) };
        let r = f.at.closed(self.m.scale);
        let n = self.tiles.len().min(9);
        let cols = if n > 4 { 3 } else { n.clamp(1, 2) };
        let (pad, gap) = ((r.w * 0.15).round(), (r.w * 0.05).round());
        let side = ((r.w - 2.0 * pad - gap * (cols as f32 - 1.0)) / cols as f32).floor();
        // One row alone goes to the middle.
        let high = n.div_ceil(cols) as f32 * (side + gap) - gap;
        f.small.paint(r.w, r.h, 1.0, |p| {
            for (i, t) in self.tiles.iter().take(n).enumerate() {
                let (x, y) = (pad + (i % cols) as f32 * (side + gap), (r.h - high) / 2.0 + (i / cols) as f32 * (side + gap));
                let a = rect(x, y.round(), side, side);
                match &t.drawn {
                    Some(b) => p.image_fit(b, a, 1.0),
                    None => p.fill(a, side * 0.25, st.pal.track),
                }
            }
        })
    }
}

impl Tile {
    fn new(gfx: &Rc<Gfx>, st: &State, pane: &Pane, motion: Motion, icons: &Icons, item: &Item, n: usize) -> Result<Tile> {
        let (m, k) = (&pane.m, pane.m.scale);
        let at = place(icons.cell, icons.size, k);
        let area = (m.w as f32, m.h as f32);
        // On a sheet the cells are a little larger; what is in them goes to the middle.
        let slot = pane.sheet.as_ref().map(|f| f.at.cell(n));
        let (x, y) = match slot {
            Some(c) => ((c.x + (c.w - icons.cell.0 as f32) / 2.0).round(), (c.y + 4.0 * k).round()),
            None => ((item.x - m.x) as f32, (item.y - m.y) as f32),
        };
        let tile = at.tile.offset(x, y);
        let icon = if slot.is_some() { tile.center((tile.w * 0.84).round(), (tile.w * 0.84).round()) } else { at.icon.offset(x, y) };
        let shape = match slot {
            Some(c) => Shape { rect: c.inset(2.0 * k, 1.0 * k), radius: (12.0 * k).round() },
            None => Shape { rect: tile, radius: at.radius },
        };
        let (picture, label) = (gfx.layer()?, gfx.layer()?);
        picture.visual.SetOffset(Vector3 { X: icon.x.round(), Y: icon.y.round(), Z: 0.0 })?;
        picture.visual.SetCenterPoint(Vector3 { X: icon.w / 2.0, Y: icon.h / 2.0, Z: 0.0 })?;
        let ring = Frame::new(gfx, area, (2.0 * k).round(), st.pal.accent)?;
        label.visual.SetOffset(Vector3 { X: x + at.label.x, Y: y + at.label.y, Z: 0.0 })?;
        label.paint(at.label.w / k, at.label.h / k, k, |p| name(p, &item.name, slot.map(|_| st.pal.text)))?;
        let under = if let Some(sheet) = &pane.sheet {
            let light = Frame::new(gfx, area, 0.0, st.pal.glow)?;
            let kids = sheet.inside.Children()?;
            kids.InsertAtTop(&light.visual)?;
            kids.InsertAtTop(&picture.visual)?;
            kids.InsertAtTop(&label.visual)?;
            sheet.rings.Children()?.InsertAtTop(&ring.visual)?;
            Under::Light(light)
        } else {
            let glass = Glass::new(gfx, area)?;
            glass.style(&pane.style, &st.pal)?;
            glass.move_to(shape, None)?;
            glass.content.Children()?.InsertAtTop(&picture.visual)?;
            glass.above.Children()?.InsertAtTop(&ring.visual)?;
            pane.root.Children()?.InsertAtTop(&glass.root)?;
            pane.root.Children()?.InsertAtTop(&label.visual)?;
            glass.pop_in((tile.cx(), tile.cy()), motion.popover())?;
            Under::Glass(Box::new(glass))
        };
        let cell = slot.unwrap_or(rect(x, y, icons.cell.0 as f32, at.label.bottom().min(icons.cell.1 as f32)));
        let mut t = Tile { item: item.clone(), cell, under, picture, _label: label, ring, shape, art: icon.w, drawn: None };
        t.paint(st, st.icon(&key(&item.id)))?;
        Ok(t)
    }
    fn paint(&mut self, st: &State, b: Option<Rc<Bitmap>>) -> Result<()> {
        let side = self.art;
        self.picture.paint(side, side, 1.0, |p| match &b {
            Some(b) => p.image_fit(b, p.area(), 1.0),
            // Until it is here, something that shows where it will be.
            None => p.fill(p.area().inset(side * 0.2, side * 0.2), side * 0.2, st.pal.track),
        })?;
        self.drawn = b;
        Ok(())
    }
    fn lift(&self, on: bool, motion: Motion) -> Result<()> {
        match &self.under {
            Under::Glass(g) => g.lift(if on { -(self.shape.rect.h * 0.06).round() } else { 0.0 }, motion.feedback()),
            Under::Light(l) if on => l.go(self.shape.rect, self.shape.radius, None, motion.content_in()),
            Under::Light(l) => l.hide(motion.content_out()),
        }
    }
    fn press(&self, down: bool, motion: Motion) -> Result<()> {
        match &self.under {
            Under::Glass(g) => g.press(down, motion.feedback()),
            Under::Light(_) => scale(&self.picture.visual, None, if down { 0.92 } else { 1.0 }, motion.feedback(), Duration::ZERO),
        }
    }
    fn mark(&self, motion: Motion) -> Result<()> {
        self.ring.go(self.shape.rect, self.shape.radius, None, motion.content_in())
    }
}

/// A name as it is written on a wallpaper: white, with a shadow that carries it over anything. Glass
/// brings its own colour and needs none.
fn name(p: &mut Painter, text: &str, on_glass: Option<Color>) {
    let a = p.area().inset(1.5, 0.0);
    let style = |color| TextStyle { size: LABEL, weight: 500, align: Align::Center, color, wrap: true };
    let two = p.height("X\nX", LABEL, 500, a.w) + 0.5;
    let text = shorten(text, |t| p.height(t, LABEL, 500, a.w) <= two);
    // Centred text is laid out from the middle; give it only the lines it needs, or it sinks.
    let a = rect(a.x, a.y, a.w, p.height(&text, LABEL, 500, a.w));
    if let Some(c) = on_glass {
        return p.text(&text, a, style(c));
    }
    for (dx, dy, k) in [(0.0, 1.0, 0.55), (0.0, 1.6, 0.25), (0.8, 0.6, 0.22), (-0.8, 0.6, 0.22), (0.0, -0.4, 0.16)] {
        p.text(&text, a.offset(dx, dy), style(Color::BLACK.alpha(k)));
    }
    p.text(&text, a, style(Color::WHITE));
}

impl App {
    /// Whatever the settings say about the icons on the desktop.
    pub fn desk(&mut self) {
        if self.st.cfg.modules.desktop_icons && !self.run.trial {
            desktop::watch(self.link.post(|()| Msg::DeskChanged));
            self.desk.read(&self.link);
        } else if self.desk.on() || desktop::hidden() {
            desktop::stop_watch();
            desktop::restore();
            self.desk = Desk { reading: self.desk.reading, ..Default::default() };
        }
    }
    /// Explorer has answered. `None`: it is not there, or not yet.
    pub fn desk_read(&mut self, now: Option<Icons>) {
        self.desk.reading = false;
        if !self.st.cfg.modules.desktop_icons || self.run.trial {
            return;
        }
        if std::mem::take(&mut self.desk.again) {
            return self.desk.read(&self.link);
        }
        let Some(now) = now else { return self.later(crate::app::Tick::Desk, 3000) };
        let same = now == self.desk.icons && desktop::ground() == Some(self.desk.ground) && util::monitors() == self.desk.monitors && self.desk.on();
        if !same {
            self.desk.icons = now;
            self.desk_build();
        }
        if self.desk.on() {
            // Only now that ours are there, and never without somebody who can give them back.
            crate::guard::start();
            desktop::hide();
        }
    }
    /// Make everything anew: other icons, other colours, other screens.
    pub fn desk_build(&mut self) {
        let solid = self.solid();
        let keep = self.desk.selected.take();
        self.desk.hover = None;
        if self.desk.build(&self.gfx, &self.st, self.motion, solid).is_err() {
            // Better the plain ones than none.
            self.desk.panes.clear();
            desktop::restore();
            return self.later(crate::app::Tick::Desk, 3000);
        }
        self.desk.select(keep, self.motion);
        // If the pointer was on the old one, nobody will say that it has left.
        self.desk.inside = false;
        self.later(crate::app::Tick::Fold, 1500);
        // The pictures that are missing are asked for with the next refresh.
        self.dirty |= crate::views::topic::ICONS;
    }

    /// Whether an event was meant for the desktop.
    pub fn desk_event(&mut self, e: &Ev) -> bool {
        let m = self.motion;
        match *e {
            Ev::Move(h, x, y) if self.desk.owns(h) => {
                self.desk.inside = true;
                self.desk.unfold(true, m);
                let at = self.desk.at(h, x, y);
                self.desk.point(at, m);
            }
            Ev::Leave(h) if self.desk.owns(h) => {
                self.desk.inside = false;
                self.desk.point(None, m);
                self.later(crate::app::Tick::Fold, LINGER);
            }
            Ev::Press(h, b, x, y) if self.desk.owns(h) => {
                let at = self.desk.at(h, x, y);
                self.desk.select(at.clone(), m);
                self.desk.down = at;
                if let (Button::Left, Some(t)) = (b, self.desk.tile(&self.desk.down)) {
                    let _ = t.press(true, m);
                }
                // Clicking the desktop closes what is open, like clicking anywhere else.
                self.close(false);
            }
            Ev::Release(h, b, x, y) if self.desk.owns(h) => {
                let down = self.desk.down.take();
                if let Some(t) = self.desk.tile(&down) {
                    let _ = t.press(false, m);
                }
                let at = self.desk.at(h, x, y);
                if let Some(id) = at.filter(|id| down.as_ref() == Some(id)) {
                    self.desk_click(id, b);
                }
            }
            Ev::Wheel(h, ..) if self.desk.owns(h) => {}
            _ => return false,
        }
        true
    }
    fn desk_click(&mut self, id: String, b: Button) {
        match b {
            Button::Left => {
                let twice = Duration::from_millis(unsafe { GetDoubleClickTime() } as u64);
                let second = self.desk.clicked.take().is_some_and(|(was, t)| was == id && t.elapsed() <= twice);
                if second {
                    desktop::open(&id);
                } else {
                    self.desk.clicked = Some((id, Instant::now()));
                }
            }
            Button::Right => {
                let (x, y) = util::cursor();
                let post = self.link.post(|()| Msg::DeskMenu);
                self.desk.menu = true;
                desktop::menu(&id, x, y, move || post(()));
            }
            Button::Middle => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_tile_stays_inside_its_cell() {
        // Small, medium and large icons, at several scales, with the spacing Explorer uses for them.
        for (cell, size, k) in [((75, 76), 32, 1.0), ((75, 98), 48, 1.0), ((113, 147), 72, 1.5), ((123, 146), 96, 1.0), ((150, 196), 96, 2.0)] {
            let p = place(cell, size, k);
            assert!(p.tile.x >= 0.0 && p.tile.right() <= cell.0 as f32, "{cell:?}: {p:?}");
            assert!(p.icon.x >= p.tile.x && p.icon.bottom() <= p.tile.bottom(), "{cell:?}: {p:?}");
            assert!(p.label.bottom() <= cell.1 as f32, "{cell:?}: the name would run into the icon below: {p:?}");
            assert!((p.tile.cx() - cell.0 as f32 / 2.0).abs() <= 1.0);
        }
    }
    #[test]
    fn the_sheet_fits_the_screen() {
        assert_eq!(Sheet::new(9, (75, 98), (0.0, 5.0), (2560.0, 1440.0), 1.0).cols, 3);
        for (n, screen, k) in [(1, (1920.0, 1080.0), 1.0), (9, (2560.0, 1440.0), 1.0), (10, (1366.0, 768.0), 1.0), (60, (1920.0, 1080.0), 1.0), (60, (3840.0, 2160.0), 2.0)] {
            let cell = ((75.0 * k) as i32, (98.0 * k) as i32);
            // Also when the first icon is far down on the right.
            for at in [(0.0, 5.0), (screen.0 - 80.0, screen.1 - 100.0)] {
                let s = Sheet::new(n, cell, at, screen, k);
                // Else opening would take it from under the pointer.
                let c = s.closed(k);
                assert!(c.right() <= s.r.right() && c.bottom() <= s.r.bottom(), "{n}: {s:?}");
                assert!(s.r.x >= 0.0 && s.r.y >= 0.0 && s.r.right() <= screen.0 && s.r.bottom() <= screen.1, "{n}: {s:?}");
                for i in 0..n {
                    let c = s.cell(i);
                    assert!(c.x >= s.r.x && c.right() <= s.r.right() && c.y >= s.r.y && c.bottom() <= s.r.bottom(), "{n}/{i}: {s:?}");
                }
            }
        }
    }
    #[test]
    fn long_names_end_with_dots() {
        assert_eq!(shorten("Firefox", |t| t.chars().count() <= 8), "Firefox");
        assert_eq!(shorten("Paper Planes", |t| t.chars().count() <= 8), "Paper P…");
        assert_eq!(shorten("Paper Planes", |t| t.chars().count() <= 7), "Paper…");
        assert_eq!(shorten("żółć żółć", |t| t.chars().count() <= 5), "żółć…");
        assert_eq!(shorten("wide", |_| false), "…");
    }
}
