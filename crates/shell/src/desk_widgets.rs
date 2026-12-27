//! Draggable Liquid Glass Desktop Widgets (Clock & Date, Now Playing + Lyrics,
//! System Vitals, and AI Quotas & Muse).
//!
//! Runs lazily on a single dedicated STA thread (zero threads/windows when all widgets are OFF).
//! Receives pushed snapshots from the shell thread on change (zero polling), remembers dragged
//! coordinates in `config.toml`, and supports resting on the desktop or pinning always-on-top.
//!
//! IMPORTANT: Win32 window calls (`CreateWindowExW`, `DestroyWindow`, `SetWindowPos`, `ShowWindow`)
//! synchronously re-enter `widget_proc`. Therefore EVERY `RefCell` borrow on `CTX` is strictly
//! scoped to pure Rust state access and dropped BEFORE any Win32 API call, and `WM_WINDOWPOSCHANGING`
//! reads a lock-free `AtomicBool` (`PIN_ON_TOP`).

use crate::bridge::ShellCmd;
use crate::jobs::{Link, Msg};
use smooth_core::color::{Color, Palette};
use smooth_core::config::Material;
use smooth_core::{rect, Rect};
use smooth_platform as os;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex, Once};
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_numerics::Vector2;

const CLASS_NAME: PCWSTR = w!("ArklightDeskWidget");
const MGR_CLASS: PCWSTR = w!("ArklightDeskWidgetMgr");
const WM_SYNC_WIDGETS: u32 = WM_APP + 41;
const WM_MOUSELEAVE: u32 = 0x02A3;
static CLASSES_ONCE: Once = Once::new();
static PIN_ON_TOP: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WidgetId {
    Clock,
    Media,
    Vitals,
    Ai,
}

impl WidgetId {
    pub const ALL: [WidgetId; 4] = [WidgetId::Clock, WidgetId::Media, WidgetId::Vitals, WidgetId::Ai];

    pub fn key(self) -> &'static str {
        match self {
            WidgetId::Clock => "clock",
            WidgetId::Media => "media",
            WidgetId::Vitals => "vitals",
            WidgetId::Ai => "ai",
        }
    }

    pub fn size(self) -> (i32, i32) {
        match self {
            WidgetId::Clock => (272, 118),
            WidgetId::Media => (324, 128),
            WidgetId::Vitals => (284, 118),
            WidgetId::Ai => (304, 146),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AiBarItem {
    pub name: String,
    pub accent: Color,
    pub primary_pct: f32,
    pub primary_lbl: String,
    pub secondary_pct: Option<f32>,
    pub secondary_lbl: Option<String>,
}

/// Complete read-only snapshot pushed to desktop widgets whenever relevant shell state changes.
#[derive(Clone, Debug, PartialEq)]
pub struct WidgetModel {
    pub pal: Palette,
    pub material: Material,
    pub pin_on_top: bool,
    pub enabled: [bool; 4],
    pub positions: BTreeMap<String, (i32, i32)>,
    // Clock
    pub time_str: String,
    pub date_str: String,
    pub greeting: String,
    pub weather: Option<String>,
    // Media
    pub title: String,
    pub artist: String,
    pub lyric: Option<String>,
    pub playing: bool,
    pub has_track: bool,
    // Vitals
    pub cpu: f32,
    pub mem: f32,
    pub mem_text: String,
    pub down_text: String,
    pub up_text: String,
    // AI & Muse
    pub ai_items: Vec<AiBarItem>,
    pub muse_label: Option<String>,
}

impl WidgetModel {
    pub fn any_enabled(&self) -> bool {
        self.enabled.iter().any(|&on| on)
    }

    pub fn is_enabled(&self, id: WidgetId) -> bool {
        match id {
            WidgetId::Clock => self.enabled[0],
            WidgetId::Media => self.enabled[1],
            WidgetId::Vitals => self.enabled[2],
            WidgetId::Ai => self.enabled[3],
        }
    }
}

/// Lazy handle owned by `App` on the shell thread.
pub struct DeskWidgetManager {
    model: Arc<Mutex<Option<WidgetModel>>>,
    mgr_hwnd: Arc<AtomicIsize>,
    started: bool,
}

impl Default for DeskWidgetManager {
    fn default() -> Self {
        Self {
            model: Arc::new(Mutex::new(None)),
            mgr_hwnd: Arc::new(AtomicIsize::new(0)),
            started: false,
        }
    }
}

impl DeskWidgetManager {
    pub fn sync(&mut self, next: WidgetModel, link: &Link) {
        let want = next.any_enabled();
        if !want && !self.started {
            return;
        }
        if let Ok(mut guard) = self.model.lock() {
            if guard.as_ref() == Some(&next) {
                return;
            }
            *guard = Some(next);
        }
        if !self.started {
            self.started = true;
            let model = self.model.clone();
            let mgr_hwnd = self.mgr_hwnd.clone();
            let link = link.clone();
            let _ = std::thread::Builder::new()
                .name("arklight-widgets".into())
                .stack_size(2 * 1024 * 1024)
                .spawn(move || {
                    let _ = run_thread(model, mgr_hwnd, link);
                });
        } else {
            let h = self.mgr_hwnd.load(SeqCst);
            if h != 0 {
                unsafe {
                    let _ = PostMessageW(Some(HWND(h as _)), WM_SYNC_WIDGETS, WPARAM(0), LPARAM(0));
                }
            }
        }
    }

    pub fn stop(&mut self) {
        let h = self.mgr_hwnd.swap(0, SeqCst);
        if h != 0 {
            unsafe {
                let _ = PostMessageW(Some(HWND(h as _)), WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        self.started = false;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WidgetHit {
    Close,
    Prev,
    Toggle,
    Next,
}

struct WidgetWin {
    hwnd: HWND,
    w: i32,
    h: i32,
    rt: ID2D1HwndRenderTarget,
    hovered: bool,
    tracking: bool,
    hover_hit: Option<WidgetHit>,
    dragging: Option<((i32, i32), (i32, i32))>,
}

struct ThreadCtx {
    model_arc: Arc<Mutex<Option<WidgetModel>>>,
    model: Option<WidgetModel>,
    link: Link,
    factory: ID2D1Factory1,
    dwrite: IDWriteFactory,
    windows: BTreeMap<WidgetId, WidgetWin>,
}

thread_local! {
    static CTX: RefCell<Option<ThreadCtx>> = const { RefCell::new(None) };
}

fn d2d_rect(r: Rect) -> D2D_RECT_F {
    D2D_RECT_F { left: r.x, top: r.y, right: r.right(), bottom: r.bottom() }
}

fn close_rect(w: f32) -> Rect {
    rect(w - 28.0, 8.0, 20.0, 20.0)
}

fn media_btns(w: f32, h: f32) -> [(Rect, WidgetHit); 3] {
    let s = 28.0;
    let y = h - 38.0;
    let cx = w - 62.0;
    [
        (rect(cx - 34.0, y, s, s), WidgetHit::Prev),
        (rect(cx, y, s, s), WidgetHit::Toggle),
        (rect(cx + 34.0, y, s, s), WidgetHit::Next),
    ]
}

fn default_pos(id: WidgetId) -> (i32, i32) {
    let mon = os::util::monitors()
        .into_iter()
        .find(|m| m.primary)
        .or_else(|| os::util::monitors().into_iter().next())
        .map_or((0, 0, 1920, 1080), |m| (m.x, m.y, m.w, m.h));
    let right = mon.0 + mon.2 - 32;
    let top = mon.1 + 32;
    match id {
        WidgetId::Clock => (right - 272, top),
        WidgetId::Media => (right - 324, top + 132),
        WidgetId::Vitals => (right - 284, top + 274),
        WidgetId::Ai => (right - 304, top + 406),
    }
}

impl ThreadCtx {
    fn brush(rt: &ID2D1HwndRenderTarget, col: Color) -> Option<ID2D1SolidColorBrush> {
        unsafe {
            rt.CreateSolidColorBrush(&D2D1_COLOR_F { r: col.r, g: col.g, b: col.b, a: col.a }, None).ok()
        }
    }

    fn draw_text(
        &self,
        rt: &ID2D1HwndRenderTarget,
        text: &str,
        r: Rect,
        style: (f32, i32, Color),
        icon: bool,
        align: DWRITE_TEXT_ALIGNMENT,
    ) {
        let (size, weight, col) = style;
        let Some(br) = Self::brush(rt, col) else { return };
        unsafe {
            let family = if icon { w!("Segoe Fluent Icons") } else { w!("Segoe UI Variable Text") };
            let Ok(fmt) = self.dwrite.CreateTextFormat(
                family,
                None,
                DWRITE_FONT_WEIGHT(weight),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!(""),
            ) else {
                return;
            };
            let _ = fmt.SetTextAlignment(align);
            let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            if let Ok(dots) = self.dwrite.CreateEllipsisTrimmingSign(&fmt) {
                let _ = fmt.SetTrimming(
                    &DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() },
                    &dots,
                );
            }
            let wide: Vec<u16> = text.encode_utf16().collect();
            rt.DrawText(&wide, &fmt, &d2d_rect(r), &br, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
        }
    }

    fn draw_ring(rt: &ID2D1HwndRenderTarget, center: (f32, f32), rad: f32, stroke: f32, frac: f32, col: Color, track: Color) {
        let (cx, cy) = center;
        unsafe {
            let el = D2D1_ELLIPSE { point: Vector2 { X: cx, Y: cy }, radiusX: rad, radiusY: rad };
            if let Some(tb) = Self::brush(rt, track) {
                rt.DrawEllipse(&el, &tb, stroke, None);
            }
            let steps = (frac.clamp(0.0, 1.0) * 48.0).round() as usize;
            if steps == 0 {
                return;
            }
            if let Some(cb) = Self::brush(rt, col) {
                let mut prev = (cx, cy - rad);
                for i in 1..=steps {
                    let a = -std::f32::consts::FRAC_PI_2 + (i as f32 / 48.0) * std::f32::consts::TAU;
                    let pt = (cx + rad * a.cos(), cy + rad * a.sin());
                    rt.DrawLine(Vector2 { X: prev.0, Y: prev.1 }, Vector2 { X: pt.0, Y: pt.1 }, &cb, stroke, None);
                    prev = pt;
                }
            }
        }
    }

    fn paint_widget(&self, id: WidgetId) {
        let (Some(win), Some(m)) = (self.windows.get(&id), self.model.as_ref()) else { return };
        let rt = &win.rt;
        let (wf, hf) = (win.w as f32, win.h as f32);
        let c = m.pal;
        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&D2D1_COLOR_F { r: c.solid.r, g: c.solid.g, b: c.solid.b, a: 1.0 }));

            // Top subtle accent glow bar + crisp specular rim.
            if let Some(ab) = Self::brush(rt, c.accent.alpha(0.65)) {
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT { rect: d2d_rect(rect(14.0, 0.0, 44.0, 2.5)), radiusX: 1.2, radiusY: 1.2 },
                    &ab,
                );
            }
            let rim = if win.hovered { c.accent.alpha(0.55) } else { c.rim };
            if let Some(rb) = Self::brush(rt, rim) {
                rt.DrawRectangle(&d2d_rect(rect(0.5, 0.5, wf - 1.0, hf - 1.0)), &rb, 1.0, None);
            }

            match id {
                WidgetId::Clock => {
                    self.draw_text(rt, &m.time_str, rect(16.0, 14.0, wf - 36.0, 46.0), (36.0, 700, c.text), false, DWRITE_TEXT_ALIGNMENT_LEADING);
                    self.draw_text(rt, &m.date_str, rect(18.0, 62.0, wf - 36.0, 20.0), (13.0, 500, c.dim), false, DWRITE_TEXT_ALIGNMENT_LEADING);
                    let foot = match &m.weather {
                        Some(w) => format!("{}  ·  {w}", m.greeting),
                        None => m.greeting.clone(),
                    };
                    self.draw_text(rt, &foot, rect(18.0, 86.0, wf - 36.0, 20.0), (12.0, 500, c.accent), false, DWRITE_TEXT_ALIGNMENT_LEADING);
                }
                WidgetId::Media => {
                    self.draw_text(rt, "NOW PLAYING", rect(16.0, 10.0, 140.0, 16.0), (10.0, 700, c.accent), false, DWRITE_TEXT_ALIGNMENT_LEADING);
                    if m.has_track {
                        self.draw_text(rt, &m.title, rect(16.0, 28.0, wf - 36.0, 24.0), (15.0, 600, c.text), false, DWRITE_TEXT_ALIGNMENT_LEADING);
                        let sub = m.lyric.as_deref().map(|l| format!("♪ {l}")).unwrap_or_else(|| m.artist.clone());
                        let sub_col = if m.lyric.is_some() { c.accent.mix(c.text, 0.35) } else { c.dim };
                        self.draw_text(rt, &sub, rect(16.0, 52.0, wf - 36.0, 20.0), (12.0, 500, sub_col), false, DWRITE_TEXT_ALIGNMENT_LEADING);
                    } else {
                        self.draw_text(rt, "Nothing playing", rect(16.0, 34.0, wf - 36.0, 24.0), (14.5, 600, c.dim), false, DWRITE_TEXT_ALIGNMENT_LEADING);
                        self.draw_text(rt, "Start music to control it here", rect(16.0, 58.0, wf - 36.0, 18.0), (11.5, 400, c.faint), false, DWRITE_TEXT_ALIGNMENT_LEADING);
                    }
                    let status_lbl = if m.playing { "Playing" } else { "Paused" };
                    self.draw_text(rt, status_lbl, rect(16.0, hf - 38.0, 110.0, 28.0), (11.5, 500, c.faint), false, DWRITE_TEXT_ALIGNMENT_LEADING);
                    for (r, hit) in media_btns(wf, hf) {
                        let hot = win.hover_hit == Some(hit);
                        let bg = if hit == WidgetHit::Toggle {
                            if hot { c.accent.alpha(0.38) } else { c.accent.alpha(0.22) }
                        } else if hot {
                            c.raised
                        } else {
                            c.card
                        };
                        if let Some(bb) = Self::brush(rt, bg) {
                            rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: d2d_rect(r), radiusX: r.h / 2.0, radiusY: r.h / 2.0 }, &bb);
                        }
                        let glyph = match hit {
                            WidgetHit::Prev => "\u{F8AC}",
                            WidgetHit::Toggle => if m.playing { "\u{F8AE}" } else { "\u{F5B0}" },
                            WidgetHit::Next => "\u{F8AD}",
                            WidgetHit::Close => "\u{E711}",
                        };
                        self.draw_text(rt, glyph, r, (12.0, 400, c.text), true, DWRITE_TEXT_ALIGNMENT_CENTER);
                    }
                }
                WidgetId::Vitals => {
                    self.draw_text(rt, "SYSTEM VITALS", rect(16.0, 10.0, 160.0, 16.0), (10.0, 700, c.accent), false, DWRITE_TEXT_ALIGNMENT_LEADING);
                    let ring_col = |v: f32| if v > 0.92 { c.bad } else if v > 0.80 { c.warn } else { c.accent };
                    Self::draw_ring(rt, (46.0, 62.0), 24.0, 4.0, m.cpu, ring_col(m.cpu), c.track);
                    self.draw_text(rt, &format!("{}%", (m.cpu * 100.0).round() as u32), rect(18.0, 46.0, 56.0, 20.0), (12.5, 700, c.text), false, DWRITE_TEXT_ALIGNMENT_CENTER);
                    self.draw_text(rt, "CPU", rect(18.0, 66.0, 56.0, 14.0), (9.5, 600, c.dim), false, DWRITE_TEXT_ALIGNMENT_CENTER);
                    Self::draw_ring(rt, (114.0, 62.0), 24.0, 4.0, m.mem, ring_col(m.mem), c.track);
                    self.draw_text(rt, &format!("{}%", (m.mem * 100.0).round() as u32), rect(86.0, 46.0, 56.0, 20.0), (12.5, 700, c.text), false, DWRITE_TEXT_ALIGNMENT_CENTER);
                    self.draw_text(rt, "RAM", rect(86.0, 66.0, 56.0, 14.0), (9.5, 600, c.dim), false, DWRITE_TEXT_ALIGNMENT_CENTER);
                    self.draw_text(rt, &m.mem_text, rect(154.0, 34.0, wf - 168.0, 18.0), (11.5, 600, c.text), false, DWRITE_TEXT_ALIGNMENT_LEADING);
                    self.draw_text(rt, &format!("↓ {}", m.down_text), rect(154.0, 56.0, wf - 168.0, 18.0), (11.5, 500, c.dim), false, DWRITE_TEXT_ALIGNMENT_LEADING);
                    self.draw_text(rt, &format!("↑ {}", m.up_text), rect(154.0, 76.0, wf - 168.0, 18.0), (11.5, 500, c.dim), false, DWRITE_TEXT_ALIGNMENT_LEADING);
                }
                WidgetId::Ai => {
                    self.draw_text(rt, "AI QUOTAS & MUSE", rect(16.0, 10.0, 180.0, 16.0), (10.0, 700, c.accent), false, DWRITE_TEXT_ALIGNMENT_LEADING);
                    let mut y = 32.0;
                    if m.ai_items.is_empty() {
                        self.draw_text(rt, "No AI quotas detected yet", rect(16.0, 54.0, wf - 32.0, 22.0), (12.5, 500, c.dim), false, DWRITE_TEXT_ALIGNMENT_LEADING);
                    } else {
                        for item in m.ai_items.iter().take(3) {
                            self.draw_text(rt, &item.name, rect(16.0, y, 104.0, 16.0), (12.0, 600, c.text), false, DWRITE_TEXT_ALIGNMENT_LEADING);
                            let lbl = match &item.secondary_lbl {
                                Some(s) => format!("{} · {s}", item.primary_lbl),
                                None => item.primary_lbl.clone(),
                            };
                            self.draw_text(rt, &lbl, rect(120.0, y, wf - 136.0, 16.0), (11.0, 500, c.dim), false, DWRITE_TEXT_ALIGNMENT_TRAILING);
                            let bar = rect(16.0, y + 18.0, wf - 32.0, 5.0);
                            if let Some(tb) = Self::brush(rt, c.track) {
                                rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: d2d_rect(bar), radiusX: 2.5, radiusY: 2.5 }, &tb);
                            }
                            if let Some(fb) = Self::brush(rt, item.accent) {
                                let fw = (bar.w * item.primary_pct.clamp(0.0, 1.0)).max(3.0);
                                rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: d2d_rect(rect(bar.x, bar.y, fw, bar.h)), radiusX: 2.5, radiusY: 2.5 }, &fb);
                            }
                            if let Some(sp) = item.secondary_pct {
                                let bar2 = rect(16.0, y + 25.0, wf - 32.0, 3.0);
                                if let Some(tb) = Self::brush(rt, c.track) {
                                    rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: d2d_rect(bar2), radiusX: 1.5, radiusY: 1.5 }, &tb);
                                }
                                if let Some(fb) = Self::brush(rt, item.accent.alpha(0.65)) {
                                    let fw = (bar2.w * sp.clamp(0.0, 1.0)).max(3.0);
                                    rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: d2d_rect(rect(bar2.x, bar2.y, fw, bar2.h)), radiusX: 1.5, radiusY: 1.5 }, &fb);
                                }
                            }
                            y += 32.0;
                        }
                    }
                    if let Some(ref muse) = m.muse_label {
                        let mr = rect(16.0, hf - 22.0, wf - 32.0, 16.0);
                        self.draw_text(rt, muse, mr, (10.5, 600, c.good), false, DWRITE_TEXT_ALIGNMENT_LEADING);
                    }
                }
            }

            if win.hovered {
                let cr = close_rect(wf);
                if win.hover_hit == Some(WidgetHit::Close) {
                    if let Some(hb) = Self::brush(rt, c.bad.alpha(0.28)) {
                        rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: d2d_rect(cr), radiusX: 10.0, radiusY: 10.0 }, &hb);
                    }
                }
                let fg = if win.hover_hit == Some(WidgetHit::Close) { c.bad } else { c.dim };
                self.draw_text(rt, "\u{E711}", cr, (10.0, 400, fg), true, DWRITE_TEXT_ALIGNMENT_CENTER);
            }

            let _ = rt.EndDraw(None, None);
        }
    }

    fn find_by_hwnd(&self, hwnd: HWND) -> Option<WidgetId> {
        self.windows.iter().find(|(_, w)| w.hwnd == hwnd).map(|(id, _)| *id)
    }
}

/// Synchronize live desktop widget HWNDs with the latest pushed `WidgetModel`.
/// Never holds a `CTX` borrow across any Win32 call that can re-enter `widget_proc`.
fn sync_windows() {
    struct Plan {
        model: WidgetModel,
        factory: ID2D1Factory1,
        pin_changed: bool,
        mat_changed: bool,
        to_destroy: Vec<HWND>,
        to_create: Vec<(WidgetId, i32, i32, i32, i32)>,
        existing: Vec<HWND>,
    }

    let plan = CTX.with(|cell| {
        let Ok(mut slot) = cell.try_borrow_mut() else { return None };
        let ctx = slot.as_mut()?;
        let m = ctx.model_arc.lock().ok().and_then(|g| g.clone())?;
        let pin_changed = ctx.model.as_ref().is_none_or(|old| old.pin_on_top != m.pin_on_top);
        let mat_changed = ctx.model.as_ref().is_none_or(|old| old.material != m.material || old.pal.dark != m.pal.dark);
        PIN_ON_TOP.store(m.pin_on_top, SeqCst);
        ctx.model = Some(m.clone());

        let mut to_destroy = Vec::new();
        let mut to_create = Vec::new();
        let mut existing = Vec::new();
        for id in WidgetId::ALL {
            if !m.is_enabled(id) {
                if let Some(old) = ctx.windows.remove(&id) {
                    to_destroy.push(old.hwnd);
                }
            } else if let Some(win) = ctx.windows.get(&id) {
                existing.push(win.hwnd);
            } else {
                let (w, h) = id.size();
                let (x, y) = m.positions.get(id.key()).copied().unwrap_or_else(|| default_pos(id));
                to_create.push((id, x, y, w, h));
            }
        }
        Some(Plan {
            model: m,
            factory: ctx.factory.clone(),
            pin_changed,
            mat_changed,
            to_destroy,
            to_create,
            existing,
        })
    });
    let Some(plan) = plan else { return };

    // 1. Destroy removed widgets with zero borrows held.
    for hwnd in plan.to_destroy {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }

    // 2. Create newly enabled widgets with zero borrows held.
    let Ok(hmod) = (unsafe { GetModuleHandleW(None) }) else { return };
    let hinst: HINSTANCE = hmod.into();
    let mut created = Vec::new();
    for (id, x, y, w, h) in plan.to_create {
        let ex = WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_NOACTIVATE | if plan.model.pin_on_top { WS_EX_TOPMOST } else { WINDOW_EX_STYLE(0) };
        let Ok(hwnd) = (unsafe {
            CreateWindowExW(ex, CLASS_NAME, w!("Arklight Widget"), WS_POPUP, x, y, w, h, None, None, Some(hinst), None)
        }) else {
            continue;
        };
        unsafe {
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 246, LWA_ALPHA);
            apply_window_chrome(hwnd, plan.model.material, plan.model.pal.dark);
            let z = if plan.model.pin_on_top { HWND_TOPMOST } else { HWND_BOTTOM };
            let _ = SetWindowPos(hwnd, Some(z), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd,
                pixelSize: D2D_SIZE_U { width: w as u32, height: h as u32 },
                presentOptions: D2D1_PRESENT_OPTIONS_NONE,
            };
            match plan.factory.CreateHwndRenderTarget(&rt_props, &hwnd_props) {
                Ok(rt) => {
                    created.push((id, hwnd, w, h, rt));
                }
                Err(_) => {
                    let _ = DestroyWindow(hwnd);
                }
            }
        }
    }

    // 3. Register new windows in CTX before showing/painting them.
    let mut newly_shown = Vec::new();
    if !created.is_empty() {
        CTX.with(|cell| {
            if let Ok(mut slot) = cell.try_borrow_mut() {
                if let Some(ctx) = slot.as_mut() {
                    for (id, hwnd, w, h, rt) in created {
                        newly_shown.push(hwnd);
                        ctx.windows.insert(
                            id,
                            WidgetWin { hwnd, w, h, rt, hovered: false, tracking: false, hover_hit: None, dragging: None },
                        );
                    }
                }
            }
        });
    }

    // 4. Show newly created widgets and update/repaint existing ones with zero borrows held.
    for hwnd in newly_shown {
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }
    for hwnd in plan.existing {
        unsafe {
            if plan.pin_changed {
                let z = if plan.model.pin_on_top { HWND_TOPMOST } else { HWND_BOTTOM };
                let _ = SetWindowPos(hwnd, Some(z), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
            if plan.mat_changed {
                apply_window_chrome(hwnd, plan.model.material, plan.model.pal.dark);
            }
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }
}

unsafe fn apply_window_chrome(hwnd: HWND, material: Material, dark: bool) {
    unsafe {
        let pref = if material == Material::CrispPixel { DWMWCP_ROUNDSMALL } else { DWMWCP_ROUND };
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &pref as *const _ as _, size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32);
        let d: BOOL = dark.into();
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &d as *const _ as _, size_of::<BOOL>() as u32);
    }
}

fn hit_test(id: WidgetId, w: f32, h: f32, x: f32, y: f32) -> Option<WidgetHit> {
    if close_rect(w).contains(x, y) {
        return Some(WidgetHit::Close);
    }
    if id == WidgetId::Media {
        for (r, hit) in media_btns(w, h) {
            if r.contains(x, y) {
                return Some(hit);
            }
        }
    }
    None
}

unsafe extern "system" fn mgr_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_SYNC_WIDGETS {
            sync_windows();
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, msg, w, l)
    }
}

unsafe extern "system" fn widget_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        let (x, y) = ((l.0 & 0xffff) as i16 as i32, ((l.0 >> 16) & 0xffff) as i16 as i32);
        match msg {
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let _ = BeginPaint(hwnd, &mut ps);
                CTX.with(|cell| {
                    if let Ok(slot) = cell.try_borrow() {
                        if let Some(ctx) = slot.as_ref() {
                            if let Some(id) = ctx.find_by_hwnd(hwnd) {
                                ctx.paint_widget(id);
                            }
                        }
                    }
                });
                let _ = EndPaint(hwnd, &ps);
                return LRESULT(0);
            }
            WM_SETCURSOR => {
                let cur = CTX.with(|cell| {
                    let Ok(slot) = cell.try_borrow() else { return IDC_ARROW };
                    let Some(ctx) = slot.as_ref() else { return IDC_ARROW };
                    let Some(id) = ctx.find_by_hwnd(hwnd) else { return IDC_ARROW };
                    if ctx.windows.get(&id).is_some_and(|w| w.hover_hit.is_some()) {
                        IDC_HAND
                    } else {
                        IDC_SIZEALL
                    }
                });
                if let Ok(c) = LoadCursorW(None, cur) {
                    SetCursor(Some(c));
                }
                return LRESULT(1);
            }
            WM_MOUSEMOVE => {
                let mut need_track = false;
                let mut move_to: Option<(i32, i32)> = None;
                CTX.with(|cell| {
                    let Ok(mut slot) = cell.try_borrow_mut() else { return };
                    let Some(ctx) = slot.as_mut() else { return };
                    let Some(id) = ctx.find_by_hwnd(hwnd) else { return };
                    let Some(win) = ctx.windows.get_mut(&id) else { return };
                    if !win.tracking {
                        win.tracking = true;
                        need_track = true;
                    }
                    win.hovered = true;
                    if let Some((start_cur, start_win)) = win.dragging {
                        let (cx, cy) = os::util::cursor();
                        move_to = Some((start_win.0 + (cx - start_cur.0), start_win.1 + (cy - start_cur.1)));
                    } else {
                        win.hover_hit = hit_test(id, win.w as f32, win.h as f32, x as f32, y as f32);
                    }
                });
                if let Some((nx, ny)) = move_to {
                    let _ = SetWindowPos(hwnd, None, nx, ny, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                }
                if need_track {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut tme);
                }
                let _ = InvalidateRect(Some(hwnd), None, false);
                return LRESULT(0);
            }
            WM_MOUSELEAVE => {
                CTX.with(|cell| {
                    if let Ok(mut slot) = cell.try_borrow_mut() {
                        if let Some(ctx) = slot.as_mut() {
                            if let Some(id) = ctx.find_by_hwnd(hwnd) {
                                if let Some(win) = ctx.windows.get_mut(&id) {
                                    win.hovered = false;
                                    win.tracking = false;
                                    win.hover_hit = None;
                                }
                            }
                        }
                    }
                });
                let _ = InvalidateRect(Some(hwnd), None, false);
                return LRESULT(0);
            }
            WM_LBUTTONDOWN => {
                let mut capture = false;
                let mut wr = RECT::default();
                let _ = GetWindowRect(hwnd, &mut wr);
                let start_cur = os::util::cursor();
                CTX.with(|cell| {
                    let Ok(mut slot) = cell.try_borrow_mut() else { return };
                    let Some(ctx) = slot.as_mut() else { return };
                    let Some(id) = ctx.find_by_hwnd(hwnd) else { return };
                    let (w, h) = ctx.windows.get(&id).map_or((0.0, 0.0), |w| (w.w as f32, w.h as f32));
                    if let Some(hit) = hit_test(id, w, h, x as f32, y as f32) {
                        match hit {
                            WidgetHit::Close => ctx.link.send(Msg::WidgetClosed(id.key().into())),
                            WidgetHit::Prev => ctx.link.send(Msg::Bridge(ShellCmd::MediaPrev)),
                            WidgetHit::Toggle => ctx.link.send(Msg::Bridge(ShellCmd::MediaToggle)),
                            WidgetHit::Next => ctx.link.send(Msg::Bridge(ShellCmd::MediaNext)),
                        }
                        return;
                    }
                    if let Some(win) = ctx.windows.get_mut(&id) {
                        win.dragging = Some((start_cur, (wr.left, wr.top)));
                        capture = true;
                    }
                });
                if capture {
                    SetCapture(hwnd);
                }
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                let _ = ReleaseCapture();
                let mut wr = RECT::default();
                let has_rect = GetWindowRect(hwnd, &mut wr).is_ok();
                CTX.with(|cell| {
                    if let Ok(mut slot) = cell.try_borrow_mut() {
                        if let Some(ctx) = slot.as_mut() {
                            if let Some(id) = ctx.find_by_hwnd(hwnd) {
                                let was_drag = ctx.windows.get_mut(&id).and_then(|w| w.dragging.take()).is_some();
                                if was_drag && has_rect {
                                    ctx.link.send(Msg::WidgetMoved { id: id.key().into(), x: wr.left, y: wr.top });
                                }
                            }
                        }
                    }
                });
                return LRESULT(0);
            }
            WM_RBUTTONUP => {
                CTX.with(|cell| {
                    if let Ok(slot) = cell.try_borrow() {
                        if let Some(ctx) = slot.as_ref() {
                            ctx.link.send(Msg::WidgetTogglePin);
                        }
                    }
                });
                return LRESULT(0);
            }
            WM_WINDOWPOSCHANGING => {
                // Lock-free atomic read: never borrows CTX during synchronous Win32 Z-order callbacks!
                if !PIN_ON_TOP.load(SeqCst) {
                    let wp = &mut *(l.0 as *mut WINDOWPOS);
                    wp.hwndInsertAfter = HWND_BOTTOM;
                }
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, w, l)
    }
}

fn run_thread(model_arc: Arc<Mutex<Option<WidgetModel>>>, mgr_slot: Arc<AtomicIsize>, link: Link) -> Result<()> {
    let hinst: HINSTANCE = unsafe { GetModuleHandleW(None)? }.into();
    CLASSES_ONCE.call_once(|| unsafe {
        let wc1 = WNDCLASSW {
            lpfnWndProc: Some(mgr_proc),
            hInstance: hinst,
            lpszClassName: MGR_CLASS,
            ..Default::default()
        };
        RegisterClassW(&wc1);
        let wc2 = WNDCLASSW {
            lpfnWndProc: Some(widget_proc),
            hInstance: hinst,
            hCursor: LoadCursorW(None, IDC_SIZEALL).unwrap_or_default(),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        RegisterClassW(&wc2);
    });

    let mgr_hwnd = unsafe {
        CreateWindowExW(WINDOW_EX_STYLE(0), MGR_CLASS, w!(""), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(hinst), None)?
    };
    let factory: ID2D1Factory1 = unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
    let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };

    CTX.set(Some(ThreadCtx {
        model_arc,
        model: None,
        link,
        factory,
        dwrite,
        windows: BTreeMap::new(),
    }));
    mgr_slot.store(mgr_hwnd.0 as isize, SeqCst);

    unsafe {
        let _ = PostMessageW(Some(mgr_hwnd), WM_SYNC_WIDGETS, WPARAM(0), LPARAM(0));
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let hwnds: Vec<HWND> = CTX.with(|cell| {
            cell.try_borrow_mut()
                .ok()
                .and_then(|mut s| s.as_mut().map(|ctx| std::mem::take(&mut ctx.windows).into_values().map(|w| w.hwnd).collect()))
                .unwrap_or_default()
        });
        CTX.set(None);
        for h in hwnds {
            let _ = DestroyWindow(h);
        }
        let _ = DestroyWindow(mgr_hwnd);
    }
    mgr_slot.store(0, SeqCst);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widget_lifecycle_creates_toggles_and_destroys_without_reentrant_panic() {
        let (link, _rx) = Link::new(0);
        let mut mgr = DeskWidgetManager::default();
        let mut model = WidgetModel {
            pal: Palette::new(true, smooth_core::color::rgb(0x7aa2f7), 0.62),
            material: Material::LiquidGlass,
            pin_on_top: false,
            enabled: [true, true, true, true],
            positions: BTreeMap::new(),
            time_str: "15:05".into(),
            date_str: "Sun, Dec 27".into(),
            greeting: "Good afternoon".into(),
            weather: Some("21°".into()),
            title: "Song".into(),
            artist: "Artist".into(),
            lyric: Some("Lyric line".into()),
            playing: true,
            has_track: true,
            cpu: 0.25,
            mem: 0.48,
            mem_text: "16 GB / 32 GB".into(),
            down_text: "1.2 MB/s".into(),
            up_text: "120 KB/s".into(),
            ai_items: vec![],
            muse_label: Some("● Muse".into()),
        };

        // Enable all 4 widgets (exercises CreateWindowExW + SetWindowPos + ShowWindow + WM_WINDOWPOSCHANGING + WM_PAINT).
        mgr.sync(model.clone(), &link);
        std::thread::sleep(std::time::Duration::from_millis(250));

        // Toggle pin_on_top & material while live.
        model.pin_on_top = true;
        model.material = Material::CrispPixel;
        mgr.sync(model.clone(), &link);
        std::thread::sleep(std::time::Duration::from_millis(150));

        // Disable all 4 widgets (exercises DestroyWindow).
        model.enabled = [false, false, false, false];
        mgr.sync(model, &link);
        std::thread::sleep(std::time::Duration::from_millis(150));

        mgr.stop();
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}
