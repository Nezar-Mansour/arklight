//! Native Liquid Glass PrintScreen snipper & annotator overlay.
//!
//! Freezes the full virtual desktop into memory, renders a hardware/Direct2D topmost overlay
//! with window-hover snapping, precision region dragging + 8 resize handles, a frosted Liquid
//! Glass annotation toolbar (Arrow, Box, Pen, Highlight, Blur, Color Swatches, Undo/Redo),
//! auto-save to `Pictures\Screenshots`, an Arke-powered Liquid Glass Save popover (zero Windows
//! File Explorer dialogs), and clipboard PNG+DIB export that flies directly into Arklight's
//! Dynamic Island Pill.

use crate::jobs::{Link, Msg};
use smooth_core::color::{rgb, Color, Palette};
use smooth_core::{rect, Rect};
use smooth_platform as os;
use smooth_platform::clipboard::Clip;
use smooth_platform::image::Pixels;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_numerics::{Matrix3x2, Vector2};

static ACTIVE: AtomicBool = AtomicBool::new(false);
static CLASS_ONCE: Once = Once::new();

const CLASS_NAME: PCWSTR = w!("ArklightShellSnip");
const MIN_SEL: f32 = 12.0;
const WM_ARKE_TABS: u32 = WM_APP + 11;
const WM_ARKE_SEARCH: u32 = WM_APP + 12;
const SAVE_VISIBLE_ROWS: usize = 6;

/// Preset vibrant annotation ink colors (selected with keys 1–6).
pub const SWATCHES: [Color; 6] = [
    rgb(0xFF4D6A), // Coral Red
    rgb(0xFACC15), // Amber Gold
    rgb(0x34D399), // Emerald
    rgb(0x38BDF8), // Sky Blue
    rgb(0xA78BFA), // Violet
    rgb(0xFFFFFF), // White
];

/// Launch mode for the Liquid Glass snipper overlay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnipMode {
    /// Standard screenshot capture & annotation toolbar.
    Normal,
    /// Instant offline WinRT OCR mode: drag or click a window to extract text straight to clipboard.
    Ocr,
    /// Region MP4 / GIF screen recorder: drag or click a window to start recording immediately.
    Record(crate::recorder::Format),
}

/// Optional studio gradient & rounded-shadow mockup frame baked onto exported screenshots.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Beautify {
    #[default]
    None,
    Aurora,
    Sunset,
    Ocean,
    Carbon,
}

impl Beautify {
    pub fn next(self) -> Self {
        match self {
            Beautify::None => Beautify::Aurora,
            Beautify::Aurora => Beautify::Sunset,
            Beautify::Sunset => Beautify::Ocean,
            Beautify::Ocean => Beautify::Carbon,
            Beautify::Carbon => Beautify::None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Beautify::None => "",
            Beautify::Aurora => "Aurora",
            Beautify::Sunset => "Sunset",
            Beautify::Ocean => "Ocean",
            Beautify::Carbon => "Carbon",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Select,
    Arrow,
    Box,
    Pen,
    Highlight,
    Blur,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    Nw,
    N,
    Ne,
    E,
    Se,
    S,
    Sw,
    W,
    Move,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Annotation {
    Arrow { x0: f32, y0: f32, x1: f32, y1: f32, color: Color, width: f32 },
    Box { r: Rect, color: Color, width: f32 },
    Pen { pts: Vec<(f32, f32)>, color: Color, width: f32 },
    Highlight { pts: Vec<(f32, f32)>, color: Color, width: f32 },
    Blur { r: Rect },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Btn {
    Tool(Tool),
    Color(usize),
    Undo,
    Redo,
    Fullscreen,
    Ocr,
    Beautify,
    Pin,
    Record,
    SaveAs,
    Cancel,
    Copy,
}

#[derive(Clone, Copy, Debug)]
struct BtnSpot {
    r: Rect,
    btn: Btn,
}

#[derive(Clone, Copy, Debug)]
struct MonRect {
    r: Rect,
    scale: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum DragMode {
    None,
    /// Pending click-vs-drag on desktop (starts a new region if dragged >= 5px, else snaps window).
    SelectStart { x0: i32, y0: i32 },
    /// Live dragging out a new capture region.
    SelectDrag { x0: f32, y0: f32 },
    /// Resizing or moving an existing selection.
    Adjust { handle: Handle, x0: f32, y0: f32, orig: Rect },
    /// Drawing an annotation inside the selection.
    Annotate,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Outcome {
    Cancel,
    Copy,
    Ocr,
    Pin,
    Record,
    SaveTo { path: PathBuf, open_in_arke: bool },
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FolderChoice {
    name: String,
    path: PathBuf,
    tag: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SaveFocus {
    FolderSearch,
    FileName,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SaveSpotKind {
    Close,
    FileInput,
    SearchInput,
    UpDir,
    Row(usize),
    Drill(usize),
    Save,
    SaveAndArke,
}

#[derive(Clone, Copy, Debug)]
struct SaveSpot {
    r: Rect,
    kind: SaveSpotKind,
}

#[derive(Clone, Debug)]
struct SaveDialog {
    filename: String,
    folder_query: String,
    focus: SaveFocus,
    browse_dir: Option<PathBuf>,
    base_folders: Vec<FolderChoice>,
    listed: Vec<FolderChoice>,
    selected: usize,
    scroll: usize,
    user_picked: bool,
    search_gen: u64,
    arke_ready: bool,
    hover: Option<SaveSpotKind>,
    error: Option<String>,
}

impl SaveDialog {
    fn new(filename: String, base_folders: Vec<FolderChoice>, arke_ready: bool) -> Self {
        let listed = base_folders.clone();
        Self {
            filename,
            folder_query: String::new(),
            focus: SaveFocus::FolderSearch,
            browse_dir: None,
            base_folders,
            listed,
            selected: 0,
            scroll: 0,
            user_picked: false,
            search_gen: 0,
            arke_ready,
            hover: None,
            error: None,
        }
    }

    fn apply_arke_tabs(&mut self, tabs: Vec<FolderChoice>) {
        if tabs.is_empty() {
            return;
        }
        let mut merged = Vec::new();
        let mut push_unique = |item: FolderChoice| {
            let key = item.path.to_string_lossy().to_ascii_lowercase();
            if !merged.iter().any(|x: &FolderChoice| x.path.to_string_lossy().to_ascii_lowercase() == key) {
                merged.push(item);
            }
        };
        for t in tabs {
            push_unique(t);
        }
        for b in std::mem::take(&mut self.base_folders) {
            push_unique(b);
        }
        self.base_folders = merged;
        if self.browse_dir.is_none() && self.folder_query.trim().is_empty() {
            let cur_path = self.listed.get(self.selected).map(|c| c.path.clone());
            self.listed = self.base_folders.clone();
            if self.user_picked {
                if let Some(p) = cur_path {
                    self.selected = self.listed.iter().position(|c| c.path == p).unwrap_or(0);
                }
            } else {
                self.selected = 0;
            }
            self.ensure_visible();
        }
    }

    fn refresh_local(&mut self) {
        self.error = None;
        let q = self.folder_query.trim();
        if let Some(dir) = &self.browse_dir {
            let ql = q.to_lowercase();
            let mut items = vec![FolderChoice {
                name: format!("Save in {}", folder_display_name(dir)),
                path: dir.clone(),
                tag: "Here",
            }];
            let mut kids = list_subfolders(dir);
            if !ql.is_empty() {
                kids.retain(|c| c.name.to_lowercase().contains(&ql));
            }
            items.extend(kids);
            self.listed = items;
            self.selected = 0;
            self.scroll = 0;
            return;
        }
        if q.is_empty() {
            self.listed = self.base_folders.clone();
            self.selected = self.selected.min(self.listed.len().saturating_sub(1));
            self.ensure_visible();
            return;
        }
        let ql = q.to_lowercase();
        let mut out = Vec::new();
        let typed = PathBuf::from(q.trim_matches('"'));
        if typed.is_dir() {
            out.push(FolderChoice { name: folder_display_name(&typed), path: typed, tag: "Path" });
        }
        for b in &self.base_folders {
            let hay = format!("{} {}", b.name, b.path.display()).to_lowercase();
            if hay.contains(&ql) && !out.iter().any(|x| x.path == b.path) {
                out.push(b.clone());
            }
        }
        self.listed = out;
        self.selected = 0;
        self.scroll = 0;
    }

    fn merge_arke_search(&mut self, gen: u64, hits: Vec<FolderChoice>) {
        if gen != self.search_gen || self.browse_dir.is_some() || self.folder_query.trim().len() < 2 {
            return;
        }
        for h in hits {
            let key = h.path.to_string_lossy().to_ascii_lowercase();
            if !self.listed.iter().any(|x| x.path.to_string_lossy().to_ascii_lowercase() == key) {
                self.listed.push(h);
            }
        }
        self.listed.truncate(30);
        self.selected = self.selected.min(self.listed.len().saturating_sub(1));
        self.ensure_visible();
    }

    fn drill_into(&mut self, idx: usize) {
        let Some(target) = self.listed.get(idx).map(|c| c.path.clone()) else { return };
        if !target.is_dir() {
            return;
        }
        // Clicking drill on "Here" is a no-op.
        if self.browse_dir.as_ref() == Some(&target) {
            return;
        }
        self.browse_dir = Some(target);
        self.folder_query.clear();
        self.user_picked = true;
        self.refresh_local();
    }

    fn go_up(&mut self) {
        let Some(cur) = self.browse_dir.clone() else { return };
        let is_base = self.base_folders.iter().any(|b| b.path == cur);
        if is_base {
            self.browse_dir = None;
        } else {
            self.browse_dir = cur.parent().map(Path::to_path_buf);
        }
        self.folder_query.clear();
        self.refresh_local();
    }

    fn ensure_visible(&mut self) {
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + SAVE_VISIBLE_ROWS {
            self.scroll = self.selected + 1 - SAVE_VISIBLE_ROWS;
        }
        let max_scroll = self.listed.len().saturating_sub(SAVE_VISIBLE_ROWS);
        self.scroll = self.scroll.min(max_scroll);
    }

    fn move_sel(&mut self, delta: isize) {
        if self.listed.is_empty() {
            return;
        }
        let n = self.listed.len() as isize;
        self.selected = (self.selected as isize + delta).rem_euclid(n) as usize;
        self.user_picked = true;
        self.ensure_visible();
    }

    fn scroll_by(&mut self, delta: isize) {
        let max_scroll = self.listed.len().saturating_sub(SAVE_VISIBLE_ROWS);
        let next = (self.scroll as isize + delta).clamp(0, max_scroll as isize) as usize;
        self.scroll = next;
    }

    fn resolve_target(&self) -> std::result::Result<PathBuf, &'static str> {
        let clean = sanitize_stem(&self.filename)?;
        let dir = self
            .listed
            .get(self.selected)
            .map(|c| c.path.clone())
            .or_else(|| self.browse_dir.clone())
            .unwrap_or_else(screenshots_dir);
        if !dir.is_dir() && std::fs::create_dir_all(&dir).is_err() {
            return Err("Could not access or create selected folder");
        }
        Ok(unique_path(&dir, &format!("{clean}.png")))
    }
}

struct SaveLayout {
    panel: Rect,
    sc: f32,
    title_r: Rect,
    arke_badge_r: Option<Rect>,
    close_r: Rect,
    file_lbl_r: Rect,
    file_box_r: Rect,
    search_box_r: Rect,
    up_r: Option<Rect>,
    list_r: Rect,
    rows: Vec<(usize, Rect, Option<Rect>)>,
    hint_r: Rect,
    save_arke_r: Option<Rect>,
    save_r: Rect,
    spots: Vec<SaveSpot>,
}

/// Pure-Rust snipper geometry & interaction state (fully unit-tested without Win32).
#[derive(Clone, Debug)]
struct SnipState {
    mode: SnipMode,
    beautify: Beautify,
    w: f32,
    h: f32,
    monitors: Vec<MonRect>,
    windows: Vec<Rect>,
    sel: Option<Rect>,
    hover_win: Option<Rect>,
    cursor: (f32, f32),
    tool: Tool,
    color_idx: usize,
    annotations: Vec<Annotation>,
    redo: Vec<Annotation>,
    active_ann: Option<Annotation>,
    drag: DragMode,
    hover_btn: Option<Btn>,
    save: Option<SaveDialog>,
    outcome: Option<Outcome>,
}

impl SnipState {
    fn new(w: f32, h: f32, monitors: Vec<MonRect>, windows: Vec<Rect>, cursor: (f32, f32), mode: SnipMode) -> Self {
        let mut s = Self {
            mode,
            beautify: Beautify::None,
            w,
            h,
            monitors,
            windows,
            sel: None,
            hover_win: None,
            cursor,
            tool: Tool::Select,
            color_idx: 0,
            annotations: Vec::new(),
            redo: Vec::new(),
            active_ann: None,
            drag: DragMode::None,
            hover_btn: None,
            save: None,
            outcome: None,
        };
        s.update_hover_win();
        s
    }

    fn open_save_dialog(&mut self, base_folders: Vec<FolderChoice>, arke_ready: bool) {
        if self.sel.is_none() {
            return;
        }
        self.drag = DragMode::None;
        self.active_ann = None;
        self.hover_btn = None;
        self.save = Some(SaveDialog::new(default_stem(), base_folders, arke_ready));
    }

    fn save_layout(&self) -> Option<SaveLayout> {
        let dlg = self.save.as_ref()?;
        let mon = self.active_monitor();
        let sc = mon.scale.clamp(1.0, 2.25);
        let pw = (470.0 * sc).min(mon.r.w - 32.0 * sc).round();
        let pad = (16.0 * sc).round();
        let head_h = (32.0 * sc).round();
        let field_h = (34.0 * sc).round();
        let gap = (10.0 * sc).round();
        let row_h = (38.0 * sc).round();
        let list_h = row_h * SAVE_VISIBLE_ROWS as f32;
        let foot_h = (36.0 * sc).round();
        let ph = (pad * 2.0 + head_h + gap + field_h + gap + field_h + gap + list_h + gap + foot_h).round();
        let px = (mon.r.cx() - pw / 2.0).clamp(mon.r.x + 12.0 * sc, (mon.r.right() - pw - 12.0 * sc).max(mon.r.x + 12.0 * sc)).round();
        let py = (mon.r.cy() - ph / 2.0).clamp(mon.r.y + 12.0 * sc, (mon.r.bottom() - ph - 12.0 * sc).max(mon.r.y + 12.0 * sc)).round();
        let panel = rect(px, py, pw, ph);

        let mut y = panel.y + pad;
        let inner_x = panel.x + pad;
        let inner_w = panel.w - pad * 2.0;

        let close_s = (28.0 * sc).round();
        let close_r = rect(inner_x + inner_w - close_s, y + (head_h - close_s) / 2.0, close_s, close_s);
        let title_r = rect(inner_x, y, (140.0 * sc).round(), head_h);
        let arke_badge_r = dlg.arke_ready.then(|| {
            rect(title_r.right() + 6.0 * sc, y + (head_h - 22.0 * sc) / 2.0, (112.0 * sc).round(), (22.0 * sc).round())
        });
        y += head_h + gap;

        let lbl_w = (44.0 * sc).round();
        let file_lbl_r = rect(inner_x, y, lbl_w, field_h);
        let file_box_r = rect(inner_x + lbl_w, y, inner_w - lbl_w, field_h);
        y += field_h + gap;

        let (up_r, search_box_r) = if dlg.browse_dir.is_some() {
            let uw = (64.0 * sc).round();
            (Some(rect(inner_x, y, uw, field_h)), rect(inner_x + uw + 6.0 * sc, y, inner_w - uw - 6.0 * sc, field_h))
        } else {
            (None, rect(inner_x, y, inner_w, field_h))
        };
        y += field_h + gap;

        let list_r = rect(inner_x, y, inner_w, list_h);
        let mut rows = Vec::new();
        let mut spots = vec![
            SaveSpot { r: close_r, kind: SaveSpotKind::Close },
            SaveSpot { r: file_box_r, kind: SaveSpotKind::FileInput },
            SaveSpot { r: search_box_r, kind: SaveSpotKind::SearchInput },
        ];
        if let Some(ur) = up_r {
            spots.push(SaveSpot { r: ur, kind: SaveSpotKind::UpDir });
        }

        let end = (dlg.scroll + SAVE_VISIBLE_ROWS).min(dlg.listed.len());
        let drill_w = (28.0 * sc).round();
        for (vis_i, idx) in (dlg.scroll..end).enumerate() {
            let rr = rect(list_r.x, list_r.y + vis_i as f32 * row_h, list_r.w, row_h - 2.0 * sc);
            let can_drill = dlg.listed.get(idx).is_some_and(|c| c.tag != "Here");
            let dr = can_drill.then(|| rect(rr.right() - drill_w - 4.0 * sc, rr.y + (rr.h - drill_w) / 2.0, drill_w, drill_w));
            if let Some(d) = dr {
                spots.push(SaveSpot { r: d, kind: SaveSpotKind::Drill(idx) });
            }
            spots.push(SaveSpot { r: rr, kind: SaveSpotKind::Row(idx) });
            rows.push((idx, rr, dr));
        }
        y += list_h + gap;

        let save_w = (76.0 * sc).round();
        let save_r = rect(inner_x + inner_w - save_w, y, save_w, foot_h);
        let save_arke_r = dlg.arke_ready.then(|| {
            let aw = (108.0 * sc).round();
            rect(save_r.x - aw - 8.0 * sc, y, aw, foot_h)
        });
        let right_edge = save_arke_r.map_or(save_r.x, |r| r.x) - 8.0 * sc;
        let hint_r = rect(inner_x, y, (right_edge - inner_x).max(0.0), foot_h);

        spots.push(SaveSpot { r: save_r, kind: SaveSpotKind::Save });
        if let Some(ar) = save_arke_r {
            spots.push(SaveSpot { r: ar, kind: SaveSpotKind::SaveAndArke });
        }

        Some(SaveLayout {
            panel,
            sc,
            title_r,
            arke_badge_r,
            close_r,
            file_lbl_r,
            file_box_r,
            search_box_r,
            up_r,
            list_r,
            rows,
            hint_r,
            save_arke_r,
            save_r,
            spots,
        })
    }

    fn finish_save(&mut self, open_in_arke: bool) {
        let Some(dlg) = self.save.as_mut() else { return };
        match dlg.resolve_target() {
            Ok(path) => {
                self.outcome = Some(Outcome::SaveTo { path, open_in_arke });
            }
            Err(msg) => {
                dlg.error = Some(msg.to_string());
            }
        }
    }

    fn color(&self) -> Color {
        SWATCHES[self.color_idx.min(SWATCHES.len() - 1)]
    }

    fn monitor_at(&self, x: f32, y: f32) -> MonRect {
        self.monitors
            .iter()
            .copied()
            .find(|m| m.r.contains(x, y))
            .or_else(|| self.monitors.first().copied())
            .unwrap_or(MonRect { r: rect(0.0, 0.0, self.w, self.h), scale: 1.0 })
    }

    fn active_monitor(&self) -> MonRect {
        if let Some(sel) = self.sel {
            self.monitor_at(sel.cx(), sel.cy())
        } else {
            self.monitor_at(self.cursor.0, self.cursor.1)
        }
    }

    fn update_hover_win(&mut self) {
        if self.sel.is_some() {
            self.hover_win = None;
            return;
        }
        let (cx, cy) = self.cursor;
        self.hover_win = self.windows.iter().copied().find(|r| r.contains(cx, cy));
    }

    fn clamp_rect(&self, r: Rect) -> Rect {
        let x0 = r.x.clamp(0.0, (self.w - 1.0).max(0.0));
        let y0 = r.y.clamp(0.0, (self.h - 1.0).max(0.0));
        let x1 = r.right().clamp(x0 + 1.0, self.w);
        let y1 = r.bottom().clamp(y0 + 1.0, self.h);
        rect(x0, y0, (x1 - x0).max(1.0), (y1 - y0).max(1.0))
    }

    fn set_fullscreen(&mut self) {
        let m = self.monitor_at(self.cursor.0, self.cursor.1);
        self.sel = Some(self.clamp_rect(m.r));
        self.hover_win = None;
        self.drag = DragMode::None;
    }

    fn undo(&mut self) {
        if let Some(a) = self.annotations.pop() {
            self.redo.push(a);
        }
    }

    fn redo(&mut self) {
        if let Some(a) = self.redo.pop() {
            self.annotations.push(a);
        }
    }

    fn push_annotation(&mut self, a: Annotation) {
        self.annotations.push(a);
        self.redo.clear();
    }

    fn hit_handle(&self, x: f32, y: f32) -> Option<Handle> {
        let sel = self.sel?;
        let mon = self.active_monitor();
        let pad = (9.0 * mon.scale).max(8.0);
        let corners = [
            (Handle::Nw, sel.x, sel.y),
            (Handle::Ne, sel.right(), sel.y),
            (Handle::Se, sel.right(), sel.bottom()),
            (Handle::Sw, sel.x, sel.bottom()),
            (Handle::N, sel.cx(), sel.y),
            (Handle::S, sel.cx(), sel.bottom()),
            (Handle::W, sel.x, sel.cy()),
            (Handle::E, sel.right(), sel.cy()),
        ];
        for (h, hx, hy) in corners {
            if (x - hx).abs() <= pad && (y - hy).abs() <= pad {
                return Some(h);
            }
        }
        // Edge strip hits make resizing effortless even away from the center dot.
        let edge = (6.0 * mon.scale).max(5.0);
        if (x - sel.x).abs() <= edge && y >= sel.y && y <= sel.bottom() {
            return Some(Handle::W);
        }
        if (x - sel.right()).abs() <= edge && y >= sel.y && y <= sel.bottom() {
            return Some(Handle::E);
        }
        if (y - sel.y).abs() <= edge && x >= sel.x && x <= sel.right() {
            return Some(Handle::N);
        }
        if (y - sel.bottom()).abs() <= edge && x >= sel.x && x <= sel.right() {
            return Some(Handle::S);
        }
        if sel.contains(x, y) {
            return Some(Handle::Move);
        }
        None
    }

    fn apply_resize(&self, orig: Rect, handle: Handle, dx: f32, dy: f32) -> Rect {
        if handle == Handle::Move {
            let nx = (orig.x + dx).clamp(0.0, (self.w - orig.w).max(0.0));
            let ny = (orig.y + dy).clamp(0.0, (self.h - orig.h).max(0.0));
            return rect(nx, ny, orig.w, orig.h);
        }
        let (mut l, mut t, mut r, mut b) = (orig.x, orig.y, orig.right(), orig.bottom());
        match handle {
            Handle::Nw => {
                l = (l + dx).clamp(0.0, r - MIN_SEL);
                t = (t + dy).clamp(0.0, b - MIN_SEL);
            }
            Handle::N => {
                t = (t + dy).clamp(0.0, b - MIN_SEL);
            }
            Handle::Ne => {
                r = (r + dx).clamp(l + MIN_SEL, self.w);
                t = (t + dy).clamp(0.0, b - MIN_SEL);
            }
            Handle::E => {
                r = (r + dx).clamp(l + MIN_SEL, self.w);
            }
            Handle::Se => {
                r = (r + dx).clamp(l + MIN_SEL, self.w);
                b = (b + dy).clamp(t + MIN_SEL, self.h);
            }
            Handle::S => {
                b = (b + dy).clamp(t + MIN_SEL, self.h);
            }
            Handle::Sw => {
                l = (l + dx).clamp(0.0, r - MIN_SEL);
                b = (b + dy).clamp(t + MIN_SEL, self.h);
            }
            Handle::W => {
                l = (l + dx).clamp(0.0, r - MIN_SEL);
            }
            Handle::Move => {}
        }
        rect(l, t, (r - l).max(MIN_SEL), (b - t).max(MIN_SEL))
    }

    /// Compute toolbar outer pill rect and interactive button spots for the active selection.
    fn toolbar_layout(&self) -> Option<(Rect, Vec<BtnSpot>, f32)> {
        let sel = self.sel?;
        if matches!(self.drag, DragMode::SelectDrag { .. }) {
            return None;
        }
        let mon = self.active_monitor();
        let sc = mon.scale.clamp(1.0, 2.25);
        let pad_x = 10.0 * sc;
        let btn_s = 32.0 * sc;
        let gap = 4.0 * sc;
        let div_w = 11.0 * sc;
        let swatch_s = 18.0 * sc;
        let swatch_gap = 6.0 * sc;
        let copy_w = 72.0 * sc;
        let bar_h = 46.0 * sc;

        let tools = [Tool::Select, Tool::Arrow, Tool::Box, Tool::Pen, Tool::Highlight, Tool::Blur];
        let tools_w = tools.len() as f32 * btn_s + (tools.len() - 1) as f32 * gap;
        let swatches_w = SWATCHES.len() as f32 * swatch_s + (SWATCHES.len() - 1) as f32 * swatch_gap;
        let edit_w = 3.0 * btn_s + 2.0 * gap; // Undo, Redo, Fullscreen
        let pro_w = 4.0 * btn_s + 3.0 * gap; // OCR, Beautify, Pin, Record
        let actions_w = btn_s + gap + btn_s + gap + copy_w; // Save, Cancel, Copy
        let total_w = pad_x * 2.0 + tools_w + div_w + swatches_w + div_w + edit_w + div_w + pro_w + div_w + actions_w;

        let margin = 12.0 * sc;
        let x = (sel.cx() - total_w / 2.0).clamp(mon.r.x + margin, (mon.r.right() - total_w - margin).max(mon.r.x + margin));
        let y = if sel.bottom() + margin + bar_h <= mon.r.bottom() - margin {
            sel.bottom() + margin
        } else if sel.y - margin - bar_h >= mon.r.y + margin {
            sel.y - margin - bar_h
        } else {
            (sel.bottom() - bar_h - margin).clamp(mon.r.y + margin, mon.r.bottom() - bar_h - margin)
        };
        let bar = rect(x.round(), y.round(), total_w.round(), bar_h.round());
        let cy = bar.cy();

        let mut spots = Vec::with_capacity(22);
        let mut cur = bar.x + pad_x;
        for t in tools {
            spots.push(BtnSpot { r: rect(cur, cy - btn_s / 2.0, btn_s, btn_s), btn: Btn::Tool(t) });
            cur += btn_s + gap;
        }
        cur -= gap;
        cur += div_w;
        for i in 0..SWATCHES.len() {
            spots.push(BtnSpot { r: rect(cur, cy - swatch_s / 2.0, swatch_s, swatch_s), btn: Btn::Color(i) });
            cur += swatch_s + swatch_gap;
        }
        cur -= swatch_gap;
        cur += div_w;
        for b in [Btn::Undo, Btn::Redo, Btn::Fullscreen] {
            spots.push(BtnSpot { r: rect(cur, cy - btn_s / 2.0, btn_s, btn_s), btn: b });
            cur += btn_s + gap;
        }
        cur -= gap;
        cur += div_w;
        for b in [Btn::Ocr, Btn::Beautify, Btn::Pin, Btn::Record] {
            spots.push(BtnSpot { r: rect(cur, cy - btn_s / 2.0, btn_s, btn_s), btn: b });
            cur += btn_s + gap;
        }
        cur -= gap;
        cur += div_w;
        for b in [Btn::SaveAs, Btn::Cancel] {
            spots.push(BtnSpot { r: rect(cur, cy - btn_s / 2.0, btn_s, btn_s), btn: b });
            cur += btn_s + gap;
        }
        spots.push(BtnSpot { r: rect(cur, cy - btn_s / 2.0, copy_w, btn_s), btn: Btn::Copy });

        Some((bar, spots, sc))
    }

    fn click_button(&mut self, btn: Btn) {
        match btn {
            Btn::Tool(t) => self.tool = t,
            Btn::Color(i) => {
                self.color_idx = i.min(SWATCHES.len() - 1);
                if self.tool == Tool::Select || self.tool == Tool::Blur {
                    self.tool = Tool::Arrow;
                }
            }
            Btn::Undo => self.undo(),
            Btn::Redo => self.redo(),
            Btn::Fullscreen => self.set_fullscreen(),
            Btn::Ocr => self.outcome = Some(Outcome::Ocr),
            Btn::Beautify => self.beautify = self.beautify.next(),
            Btn::Pin => self.outcome = Some(Outcome::Pin),
            Btn::Record => self.outcome = Some(Outcome::Record),
            Btn::SaveAs => self.open_save_dialog(initial_save_folders(), os::util::arke_exe().is_some()),
            Btn::Cancel => self.outcome = Some(Outcome::Cancel),
            Btn::Copy => self.outcome = Some(Outcome::Copy),
        }
    }

    fn on_mouse_down(&mut self, x: i32, y: i32) {
        let (fx, fy) = (x as f32, y as f32);
        self.cursor = (fx, fy);

        // 0. If Save popover is open, route clicks exclusively to it (click outside closes it).
        if let Some(lay) = self.save_layout() {
            if let Some(hit) = lay.spots.iter().find(|s| s.r.contains(fx, fy)) {
                match hit.kind {
                    SaveSpotKind::Close => self.save = None,
                    SaveSpotKind::FileInput => {
                        if let Some(d) = &mut self.save {
                            d.focus = SaveFocus::FileName;
                        }
                    }
                    SaveSpotKind::SearchInput => {
                        if let Some(d) = &mut self.save {
                            d.focus = SaveFocus::FolderSearch;
                        }
                    }
                    SaveSpotKind::UpDir => {
                        if let Some(d) = &mut self.save {
                            d.go_up();
                        }
                    }
                    SaveSpotKind::Drill(idx) => {
                        if let Some(d) = &mut self.save {
                            d.drill_into(idx);
                        }
                    }
                    SaveSpotKind::Row(idx) => {
                        if let Some(d) = &mut self.save {
                            d.selected = idx;
                            d.user_picked = true;
                            d.error = None;
                        }
                    }
                    SaveSpotKind::Save => self.finish_save(false),
                    SaveSpotKind::SaveAndArke => self.finish_save(true),
                }
            } else if !lay.panel.contains(fx, fy) {
                self.save = None;
            }
            return;
        }

        // 1. Toolbar click takes priority over everything else.
        if let Some((bar, spots, _)) = self.toolbar_layout() {
            if let Some(hit) = spots.iter().find(|s| s.r.contains(fx, fy)) {
                self.click_button(hit.btn);
                return;
            }
            if bar.contains(fx, fy) {
                return;
            }
        }

        // 2. If a selection exists, handle annotation or resize/move or starting a fresh selection.
        if let Some(sel) = self.sel {
            if self.tool != Tool::Select && sel.contains(fx, fy) {
                let sc = self.active_monitor().scale.clamp(1.0, 2.25);
                let col = self.color();
                let ann = match self.tool {
                    Tool::Arrow => Annotation::Arrow { x0: fx, y0: fy, x1: fx, y1: fy, color: col, width: (3.6 * sc).round().max(3.0) },
                    Tool::Box => Annotation::Box { r: rect(fx, fy, 1.0, 1.0), color: col, width: (3.0 * sc).round().max(2.0) },
                    Tool::Pen => Annotation::Pen { pts: vec![(fx, fy)], color: col, width: (3.2 * sc).round().max(3.0) },
                    Tool::Highlight => Annotation::Highlight { pts: vec![(fx, fy)], color: col, width: (20.0 * sc).round().max(16.0) },
                    Tool::Blur => Annotation::Blur { r: rect(fx, fy, 1.0, 1.0) },
                    Tool::Select => unreachable!(),
                };
                self.active_ann = Some(ann);
                self.drag = DragMode::Annotate;
                return;
            }
            if let Some(handle) = self.hit_handle(fx, fy) {
                self.drag = DragMode::Adjust { handle, x0: fx, y0: fy, orig: sel };
                return;
            }
            // Clicked outside existing selection: start fresh region selection.
            self.annotations.clear();
            self.redo.clear();
            self.sel = None;
            self.tool = Tool::Select;
        }

        self.drag = DragMode::SelectStart { x0: x, y0: y };
    }

    fn on_mouse_move(&mut self, x: i32, y: i32) {
        let (fx, fy) = (x as f32, y as f32);
        self.cursor = (fx, fy);

        if let Some(lay) = self.save_layout() {
            let hit = lay.spots.iter().find(|s| s.r.contains(fx, fy)).map(|s| s.kind);
            if let Some(d) = &mut self.save {
                d.hover = hit;
            }
            return;
        }

        match self.drag {
            DragMode::None => {
                self.hover_btn = self.toolbar_layout().and_then(|(_, spots, _)| spots.into_iter().find(|s| s.r.contains(fx, fy)).map(|s| s.btn));
                self.update_hover_win();
            }
            DragMode::SelectStart { x0, y0 } => {
                if ((x - x0) as f32).hypot((y - y0) as f32) >= 5.0 {
                    self.drag = DragMode::SelectDrag { x0: x0 as f32, y0: y0 as f32 };
                    self.sel = Some(rect_from_points(x0 as f32, y0 as f32, fx, fy));
                    self.hover_win = None;
                }
            }
            DragMode::SelectDrag { x0, y0 } => {
                self.sel = Some(self.clamp_rect(rect_from_points(x0, y0, fx, fy)));
            }
            DragMode::Adjust { handle, x0, y0, orig } => {
                self.sel = Some(self.apply_resize(orig, handle, fx - x0, fy - y0));
            }
            DragMode::Annotate => {
                let clamp_pt = |px: f32, py: f32| match self.sel {
                    Some(s) => (px.clamp(s.x, s.right()), py.clamp(s.y, s.bottom())),
                    None => (px, py),
                };
                let (cx, cy) = clamp_pt(fx, fy);
                if let Some(ann) = &mut self.active_ann {
                    match ann {
                        Annotation::Arrow { x1, y1, .. } => {
                            *x1 = cx;
                            *y1 = cy;
                        }
                        Annotation::Box { r, .. } | Annotation::Blur { r } => {
                            // Keep origin anchored at first point via drag start stored in r if needed;
                            // track exact drag anchor in separate helper below? No: use start point!
                            let _ = r;
                        }
                        Annotation::Pen { pts, .. } | Annotation::Highlight { pts, .. } => {
                            if pts.last().is_none_or(|&(lx, ly)| (cx - lx).hypot(cy - ly) >= 2.0) {
                                pts.push((cx, cy));
                            }
                        }
                    }
                }
            }
        }
    }

    fn on_mouse_up(&mut self, x: i32, y: i32) {
        let (fx, fy) = (x as f32, y as f32);
        self.cursor = (fx, fy);
        let drag = std::mem::replace(&mut self.drag, DragMode::None);
        match drag {
            DragMode::SelectStart { .. } => {
                // Quick click without dragging snaps to the hovered window!
                if let Some(w) = self.hover_win {
                    self.sel = Some(self.clamp_rect(w));
                    self.hover_win = None;
                    match self.mode {
                        SnipMode::Ocr => self.outcome = Some(Outcome::Ocr),
                        SnipMode::Record(_) => self.outcome = Some(Outcome::Record),
                        SnipMode::Normal => {}
                    }
                }
            }
            DragMode::SelectDrag { x0, y0 } => {
                let r = self.clamp_rect(rect_from_points(x0, y0, fx, fy));
                if r.w >= MIN_SEL && r.h >= MIN_SEL {
                    self.sel = Some(r);
                    match self.mode {
                        SnipMode::Ocr => self.outcome = Some(Outcome::Ocr),
                        SnipMode::Record(_) => self.outcome = Some(Outcome::Record),
                        SnipMode::Normal => {}
                    }
                } else {
                    self.sel = None;
                    self.update_hover_win();
                }
            }
            DragMode::Annotate => {
                if let Some(ann) = self.active_ann.take() {
                    let valid = match &ann {
                        Annotation::Arrow { x0, y0, x1, y1, .. } => (*x1 - *x0).hypot(*y1 - *y0) >= 6.0,
                        Annotation::Box { r, .. } | Annotation::Blur { r } => r.w >= 4.0 && r.h >= 4.0,
                        Annotation::Pen { pts, .. } | Annotation::Highlight { pts, .. } => !pts.is_empty(),
                    };
                    if valid {
                        self.push_annotation(ann);
                    }
                }
            }
            DragMode::Adjust { .. } | DragMode::None => {}
        }
    }

    fn on_double_click(&mut self, x: i32, y: i32) {
        let (fx, fy) = (x as f32, y as f32);
        if let Some(lay) = self.save_layout() {
            if let Some(hit) = lay.spots.iter().find(|s| s.r.contains(fx, fy)) {
                if let SaveSpotKind::Row(idx) = hit.kind {
                    if let Some(d) = &mut self.save {
                        if d.listed.get(idx).is_some_and(|c| c.tag == "Here") {
                            self.finish_save(false);
                        } else {
                            d.drill_into(idx);
                        }
                    }
                }
            }
            return;
        }
        if self.toolbar_layout().is_some_and(|(bar, _, _)| bar.contains(fx, fy)) {
            return;
        }
        if self.tool == Tool::Select && self.sel.is_some_and(|s| s.contains(fx, fy)) {
            self.outcome = Some(Outcome::Copy);
        }
    }

    fn on_right_click(&mut self) {
        if self.save.is_some() {
            self.save = None;
            return;
        }
        if self.sel.is_none() {
            self.outcome = Some(Outcome::Cancel);
        } else if !self.annotations.is_empty() {
            self.undo();
        } else if self.tool != Tool::Select {
            self.tool = Tool::Select;
        } else {
            self.sel = None;
            self.update_hover_win();
        }
    }

    /// Returns `Some(query)` when the folder search changed and an async Arke folder search should run.
    fn on_char(&mut self, ch: char) -> Option<(u64, String)> {
        if ch.is_control() {
            return None;
        }
        let dlg = self.save.as_mut()?;
        dlg.error = None;
        match dlg.focus {
            SaveFocus::FileName => {
                if !is_bad_filename_char(ch) && dlg.filename.chars().count() < 120 {
                    dlg.filename.push(ch);
                }
                None
            }
            SaveFocus::FolderSearch => {
                if dlg.folder_query.chars().count() < 160 {
                    dlg.folder_query.push(ch);
                    dlg.refresh_local();
                    if dlg.browse_dir.is_none() && dlg.folder_query.trim().len() >= 2 && dlg.arke_ready {
                        dlg.search_gen += 1;
                        return Some((dlg.search_gen, dlg.folder_query.trim().to_string()));
                    }
                }
                None
            }
        }
    }

    /// Returns `(opened_save, async_search)` flags for the window loop to kick off background Arke queries.
    fn on_key(&mut self, vk: VIRTUAL_KEY, ctrl: bool, shift: bool) -> (bool, Option<(u64, String)>) {
        if self.save.is_some() {
            let mut async_q = None;
            match vk {
                VK_ESCAPE => {
                    let has_q = self.save.as_ref().is_some_and(|d| !d.folder_query.is_empty());
                    if has_q {
                        if let Some(d) = &mut self.save {
                            d.folder_query.clear();
                            d.refresh_local();
                        }
                    } else {
                        self.save = None;
                    }
                }
                VK_TAB => {
                    if let Some(d) = &mut self.save {
                        d.focus = match d.focus {
                            SaveFocus::FolderSearch => SaveFocus::FileName,
                            SaveFocus::FileName => SaveFocus::FolderSearch,
                        };
                    }
                }
                VK_UP => {
                    if let Some(d) = &mut self.save {
                        d.move_sel(-1);
                    }
                }
                VK_DOWN => {
                    if let Some(d) = &mut self.save {
                        d.move_sel(1);
                    }
                }
                VK_RIGHT if !ctrl => {
                    if let Some(d) = &mut self.save {
                        if d.focus == SaveFocus::FolderSearch && d.folder_query.is_empty() {
                            let idx = d.selected;
                            d.drill_into(idx);
                        }
                    }
                }
                VK_LEFT if !ctrl => {
                    if let Some(d) = &mut self.save {
                        if d.focus == SaveFocus::FolderSearch && d.folder_query.is_empty() && d.browse_dir.is_some() {
                            d.go_up();
                        }
                    }
                }
                VK_BACK => {
                    if let Some(d) = &mut self.save {
                        d.error = None;
                        match d.focus {
                            SaveFocus::FileName => {
                                if ctrl {
                                    d.filename.clear();
                                } else {
                                    d.filename.pop();
                                }
                            }
                            SaveFocus::FolderSearch => {
                                if ctrl {
                                    d.folder_query.clear();
                                } else {
                                    d.folder_query.pop();
                                }
                                d.refresh_local();
                                if d.browse_dir.is_none() && d.folder_query.trim().len() >= 2 && d.arke_ready {
                                    d.search_gen += 1;
                                    async_q = Some((d.search_gen, d.folder_query.trim().to_string()));
                                }
                            }
                        }
                    }
                }
                VK_RETURN if ctrl => self.finish_save(true),
                VK_RETURN => self.finish_save(false),
                _ => {}
            }
            return (false, async_q);
        }

        let mut opened_save = false;
        match vk {
            VK_ESCAPE => self.outcome = Some(Outcome::Cancel),
            VK_RETURN if self.sel.is_some() => self.outcome = Some(Outcome::Copy),
            VK_C if ctrl && self.sel.is_some() => self.outcome = Some(Outcome::Copy),
            VK_P if ctrl && self.sel.is_some() => self.outcome = Some(Outcome::Pin),
            VK_T if !ctrl && self.sel.is_some() => self.outcome = Some(Outcome::Ocr),
            VK_M if !ctrl && self.sel.is_some() => self.beautify = self.beautify.next(),
            VK_S if ctrl && self.sel.is_some() => {
                self.open_save_dialog(initial_save_folders(), os::util::arke_exe().is_some());
                opened_save = true;
            }
            VK_Z if ctrl && shift => self.redo(),
            VK_Z if ctrl => self.undo(),
            VK_Y if ctrl => self.redo(),
            VK_F if !ctrl => {
                if self.sel.is_some() && self.sel == Some(self.clamp_rect(self.active_monitor().r)) {
                    self.outcome = Some(Outcome::Copy);
                } else {
                    self.set_fullscreen();
                }
            }
            VK_V if !ctrl => self.tool = Tool::Select,
            VK_A if !ctrl => self.tool = Tool::Arrow,
            VK_R if !ctrl => self.tool = Tool::Box,
            VK_P if !ctrl => self.tool = Tool::Pen,
            VK_H if !ctrl => self.tool = Tool::Highlight,
            VK_B if !ctrl => self.tool = Tool::Blur,
            VK_BACK | VK_DELETE if !ctrl && self.sel.is_some() => {
                self.sel = None;
                self.annotations.clear();
                self.redo.clear();
                self.tool = Tool::Select;
                self.update_hover_win();
            }
            VIRTUAL_KEY(k) if !ctrl && (0x31..=0x36).contains(&k) => {
                self.click_button(Btn::Color((k - 0x31) as usize));
            }
            _ => {}
        }
        (opened_save, None)
    }
}

fn rect_from_points(x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
    let l = x0.min(x1);
    let t = y0.min(y1);
    rect(l, t, (x0.max(x1) - l).max(1.0), (y0.max(y1) - t).max(1.0))
}

/// Open Arklight's native Liquid Glass snipper on a dedicated thread.
/// `delay_ms` gives panels/launchers time to close before freezing the screen (`0` for PrintScreen).
pub fn open(pal: Palette, link: Link, delay_ms: u64, mode: SnipMode) {
    if ACTIVE.swap(true, SeqCst) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("arklight-snip".into())
        .stack_size(2 * 1024 * 1024)
        .spawn(move || {
            struct Guard;
            impl Drop for Guard {
                fn drop(&mut self) {
                    ACTIVE.store(false, SeqCst);
                }
            }
            let _guard = Guard;
            if delay_ms > 0 {
                std::thread::sleep(Duration::from_millis(delay_ms));
            }
            unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            }
            let _ = run_session(pal, link, mode);
            unsafe {
                CoUninitialize();
            }
        });
    if spawned.is_err() {
        ACTIVE.store(false, SeqCst);
    }
}

struct Capture {
    vx: i32,
    vy: i32,
    desktop: Pixels,
    blurred: Pixels,
    monitors: Vec<MonRect>,
    windows: Vec<Rect>,
    cursor: (f32, f32),
}

fn capture_desktop() -> Result<Capture> {
    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if vw <= 0 || vh <= 0 {
            return Err(E_FAIL.into());
        }

        let windows = visible_window_rects(vx, vy, vw, vh);
        let monitors = os::util::monitors()
            .into_iter()
            .map(|m| MonRect {
                r: rect((m.x - vx) as f32, (m.y - vy) as f32, m.w as f32, m.h as f32),
                scale: m.scale,
            })
            .collect();
        let (cx, cy) = os::util::cursor();

        let screen_dc = GetDC(None);
        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: vw,
                biHeight: -vh, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let hbm = CreateDIBSection(Some(mem_dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0)?;
        let old = SelectObject(mem_dc, hbm.into());
        let ok = BitBlt(mem_dc, 0, 0, vw, vh, Some(screen_dc), vx, vy, SRCCOPY | CAPTUREBLT).is_ok();
        let len = vw as usize * vh as usize * 4;
        let mut bgra = if ok && !bits.is_null() {
            std::slice::from_raw_parts(bits as *const u8, len).to_vec()
        } else {
            vec![0u8; len]
        };
        SelectObject(mem_dc, old);
        let _ = DeleteObject(hbm.into());
        let _ = DeleteDC(mem_dc);
        ReleaseDC(None, screen_dc);

        if !ok {
            return Err(E_FAIL.into());
        }
        // GDI BitBlt can leave alpha=0; D2D premultiplied bitmaps require opaque alpha=255.
        for p in bgra.as_chunks_mut::<4>().0 {
            p[3] = 255;
        }
        let desktop = Pixels { w: vw as u32, h: vh as u32, bgra };
        let blurred = blurred(&desktop);

        Ok(Capture {
            vx,
            vy,
            desktop,
            blurred,
            monitors,
            windows,
            cursor: ((cx - vx) as f32, (cy - vy) as f32),
        })
    }
}

/// The whole desktop behind frosted glass, at a quarter of its size. The blur tool shows and saves this.
fn blurred(desktop: &Pixels) -> Pixels {
    let mut p = desktop.shrink((desktop.w / 4).max(1), (desktop.h / 4).max(1));
    p.blur(7);
    p
}

fn visible_window_rects(vx: i32, vy: i32, vw: i32, vh: i32) -> Vec<Rect> {
    struct Ctx {
        vx: i32,
        vy: i32,
        vw: f32,
        vh: f32,
        my_pid: u32,
        out: Vec<Rect>,
    }
    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        unsafe {
            let ctx = &mut *(lparam.0 as *mut Ctx);
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                return true.into();
            }
            let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            if ex & WS_EX_TOOLWINDOW.0 != 0 {
                return true.into();
            }
            let mut cloaked = 0u32;
            if DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut cloaked as *mut _ as _, 4).is_ok() && cloaked != 0 {
                return true.into();
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == ctx.my_pid {
                return true.into();
            }
            let mut cls = [0u16; 64];
            let len = GetClassNameW(hwnd, &mut cls).max(0) as usize;
            let name = String::from_utf16_lossy(&cls[..len]);
            if matches!(name.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
                return true.into();
            }
            let mut wr = RECT::default();
            if DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, &mut wr as *mut _ as _, size_of::<RECT>() as u32).is_err()
                && GetWindowRect(hwnd, &mut wr).is_err()
            {
                return true.into();
            }
            let l = (wr.left - ctx.vx) as f32;
            let t = (wr.top - ctx.vy) as f32;
            let r = (wr.right - ctx.vx) as f32;
            let b = (wr.bottom - ctx.vy) as f32;
            let cl = l.clamp(0.0, ctx.vw);
            let ct = t.clamp(0.0, ctx.vh);
            let cr = r.clamp(0.0, ctx.vw);
            let cb = b.clamp(0.0, ctx.vh);
            if cr - cl >= 40.0 && cb - ct >= 40.0 {
                ctx.out.push(rect(cl, ct, cr - cl, cb - ct));
            }
            true.into()
        }
    }
    let mut ctx = Ctx { vx, vy, vw: vw as f32, vh: vh as f32, my_pid: std::process::id(), out: Vec::new() };
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut ctx as *mut _ as isize));
    }
    ctx.out
}

struct Renderer {
    factory: ID2D1Factory1,
    rt: ID2D1HwndRenderTarget,
    dwrite: IDWriteFactory,
    round_stroke: ID2D1StrokeStyle,
    bmp_sharp: ID2D1Bitmap,
    blur_brush: ID2D1BitmapBrush,
}

impl Renderer {
    fn new(hwnd: HWND, desktop: &Pixels, blurred: &Pixels) -> Result<Self> {
        unsafe {
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let cap = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                miterLimit: 1.0,
                ..Default::default()
            };
            let round_stroke = factory.cast::<ID2D1Factory>()?.CreateStrokeStyle(&cap, None)?;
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
                pixelSize: D2D_SIZE_U { width: desktop.w, height: desktop.h },
                presentOptions: D2D1_PRESENT_OPTIONS_NONE,
            };
            let rt = factory.CreateHwndRenderTarget(&rt_props, &hwnd_props)?;
            let bp = D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
            };
            let bmp_sharp = rt.CreateBitmap(
                D2D_SIZE_U { width: desktop.w, height: desktop.h },
                Some(desktop.bgra.as_ptr() as _),
                desktop.w * 4,
                &bp,
            )?;
            let bmp_blur = rt.CreateBitmap(
                D2D_SIZE_U { width: blurred.w, height: blurred.h },
                Some(blurred.bgra.as_ptr() as _),
                blurred.w * 4,
                &bp,
            )?;
            let sx = desktop.w as f32 / blurred.w.max(1) as f32;
            let sy = desktop.h as f32 / blurred.h.max(1) as f32;
            let brush_props = D2D1_BITMAP_BRUSH_PROPERTIES {
                extendModeX: D2D1_EXTEND_MODE_CLAMP,
                extendModeY: D2D1_EXTEND_MODE_CLAMP,
                interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
            };
            let bp2 = D2D1_BRUSH_PROPERTIES {
                opacity: 1.0,
                transform: Matrix3x2 { M11: sx, M12: 0.0, M21: 0.0, M22: sy, M31: 0.0, M32: 0.0 },
            };
            let blur_brush = rt.CreateBitmapBrush(&bmp_blur, Some(&brush_props), Some(&bp2))?;
            Ok(Self { factory, rt, dwrite, round_stroke, bmp_sharp, blur_brush })
        }
    }

    fn brush(&self, col: Color) -> Option<ID2D1SolidColorBrush> {
        unsafe {
            self.rt
                .CreateSolidColorBrush(&D2D1_COLOR_F { r: col.r, g: col.g, b: col.b, a: col.a }, None)
                .ok()
        }
    }

    fn fill_glass_pill(&self, r: Rect, radius: f32, pal: &Palette) {
        let rr = D2D1_ROUNDED_RECT { rect: d2d_rect(r), radiusX: radius, radiusY: radius };
        unsafe {
            // 1. Soft outer drop halo.
            let shadow = r.inset(-2.0, -2.0).offset(0.0, 3.0);
            if let Some(sb) = self.brush(Color::BLACK.alpha(if pal.dark { 0.36 } else { 0.16 })) {
                self.rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT { rect: d2d_rect(shadow), radiusX: radius + 2.0, radiusY: radius + 2.0 },
                    &sb,
                );
            }
            // 2. Real blurred desktop pixels behind the pill (Liquid Glass frost).
            self.rt.FillRoundedRectangle(&rr, &self.blur_brush);
            // 3. Translucent tint layer matching Arklight's theme.
            let tint = if pal.dark {
                rgb(0x13151C).alpha(0.72)
            } else {
                rgb(0xF6F7FB).alpha(0.78)
            };
            if let Some(tb) = self.brush(tint) {
                self.rt.FillRoundedRectangle(&rr, &tb);
            }
            // 4. Crisp specular glass rim.
            if let Some(rb) = self.brush(pal.rim) {
                self.rt.DrawRoundedRectangle(&rr, &rb, 1.0, None);
            }
        }
    }

    fn draw_text_left(&self, text: &str, r: Rect, size: f32, weight: i32, color: Color) {
        let Some(br) = self.brush(color) else { return };
        unsafe {
            let Ok(fmt) = self.dwrite.CreateTextFormat(
                w!("Segoe UI Variable Text"),
                None,
                DWRITE_FONT_WEIGHT(weight),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!(""),
            ) else {
                return;
            };
            let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            if let Ok(dots) = self.dwrite.CreateEllipsisTrimmingSign(&fmt) {
                let _ = fmt.SetTrimming(
                    &DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() },
                    &dots,
                );
            }
            let wide: Vec<u16> = text.encode_utf16().collect();
            self.rt.DrawText(&wide, &fmt, &d2d_rect(r), &br, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
        }
    }

    fn paint_save_dialog(&self, st: &SnipState, pal: &Palette) {
        let (Some(dlg), Some(lay)) = (&st.save, st.save_layout()) else { return };
        let sc = lay.sc;
        unsafe {
            // Subtle backdrop scrim behind the popover so the glass card stands out crisply.
            if let Some(sb) = self.brush(Color::BLACK.alpha(0.30)) {
                self.rt.FillRectangle(&d2d_rect(rect(0.0, 0.0, st.w, st.h)), &sb);
            }
            self.fill_glass_pill(lay.panel, 18.0 * sc, pal);

            // Header: title + "Powered by Arke" pill + Close button.
            self.draw_text_left("Save Screenshot", lay.title_r, 14.5 * sc, 600, pal.text);
            if let Some(br) = lay.arke_badge_r {
                if let Some(b) = self.brush(pal.accent.alpha(0.18)) {
                    self.rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT { rect: d2d_rect(br), radiusX: br.h / 2.0, radiusY: br.h / 2.0 },
                        &b,
                    );
                }
                self.draw_text("Arke folders", br, 11.0 * sc, 600, pal.accent, false);
            }
            if dlg.hover == Some(SaveSpotKind::Close) {
                if let Some(b) = self.brush(pal.glow) {
                    self.rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT { rect: d2d_rect(lay.close_r), radiusX: lay.close_r.h / 2.0, radiusY: lay.close_r.h / 2.0 },
                        &b,
                    );
                }
            }
            self.draw_text("\u{E711}", lay.close_r, 12.5 * sc, 400, pal.dim, true);

            // Filename input row.
            self.draw_text_left("Name", lay.file_lbl_r, 12.0 * sc, 500, pal.dim);
            let file_focused = dlg.focus == SaveFocus::FileName;
            if let Some(wb) = self.brush(pal.well) {
                self.rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT { rect: d2d_rect(lay.file_box_r), radiusX: 10.0 * sc, radiusY: 10.0 * sc },
                    &wb,
                );
            }
            let file_border = if file_focused { pal.accent } else { pal.line };
            if let Some(rb) = self.brush(file_border) {
                self.rt.DrawRoundedRectangle(
                    &D2D1_ROUNDED_RECT { rect: d2d_rect(lay.file_box_r), radiusX: 10.0 * sc, radiusY: 10.0 * sc },
                    &rb,
                    if file_focused { 1.6 * sc } else { 1.0 },
                    None,
                );
            }
            let ext_w = 40.0 * sc;
            let file_txt_r = rect(lay.file_box_r.x + 10.0 * sc, lay.file_box_r.y, (lay.file_box_r.w - ext_w - 14.0 * sc).max(10.0), lay.file_box_r.h);
            let file_ext_r = rect(lay.file_box_r.right() - ext_w - 4.0 * sc, lay.file_box_r.y, ext_w, lay.file_box_r.h);
            let shown_name = if file_focused { format!("{}|", dlg.filename) } else { dlg.filename.clone() };
            self.draw_text_left(
                if shown_name.is_empty() { "Enter filename" } else { &shown_name },
                file_txt_r,
                12.5 * sc,
                500,
                if dlg.filename.is_empty() && !file_focused { pal.faint } else { pal.text },
            );
            self.draw_text(".png", file_ext_r, 11.5 * sc, 500, pal.faint, false);

            // Folder search / Up navigation row.
            if let Some(ur) = lay.up_r {
                let bg = if dlg.hover == Some(SaveSpotKind::UpDir) { pal.glow } else { pal.card };
                if let Some(b) = self.brush(bg) {
                    self.rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT { rect: d2d_rect(ur), radiusX: 10.0 * sc, radiusY: 10.0 * sc },
                        &b,
                    );
                }
                if let Some(rb) = self.brush(pal.line) {
                    self.rt.DrawRoundedRectangle(
                        &D2D1_ROUNDED_RECT { rect: d2d_rect(ur), radiusX: 10.0 * sc, radiusY: 10.0 * sc },
                        &rb,
                        1.0,
                        None,
                    );
                }
                self.draw_text("‹ Back", ur, 12.0 * sc, 600, pal.text, false);
            }
            let search_focused = dlg.focus == SaveFocus::FolderSearch;
            if let Some(wb) = self.brush(pal.well) {
                self.rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT { rect: d2d_rect(lay.search_box_r), radiusX: 10.0 * sc, radiusY: 10.0 * sc },
                    &wb,
                );
            }
            let search_border = if search_focused { pal.accent } else { pal.line };
            if let Some(rb) = self.brush(search_border) {
                self.rt.DrawRoundedRectangle(
                    &D2D1_ROUNDED_RECT { rect: d2d_rect(lay.search_box_r), radiusX: 10.0 * sc, radiusY: 10.0 * sc },
                    &rb,
                    if search_focused { 1.6 * sc } else { 1.0 },
                    None,
                );
            }
            let ico_r = rect(lay.search_box_r.x + 8.0 * sc, lay.search_box_r.y, 20.0 * sc, lay.search_box_r.h);
            self.draw_text("\u{E721}", ico_r, 12.5 * sc, 400, pal.dim, true);
            let sq_r = rect(ico_r.right() + 4.0 * sc, lay.search_box_r.y, (lay.search_box_r.w - 38.0 * sc).max(10.0), lay.search_box_r.h);
            let placeholder = if let Some(dir) = &dlg.browse_dir {
                format!("Filter inside {}…", folder_display_name(dir))
            } else if dlg.arke_ready {
                "Search any folder via Arke or type a path…".to_string()
            } else {
                "Filter folders or type a path…".to_string()
            };
            let (sq_text, sq_col) = if dlg.folder_query.is_empty() {
                (if search_focused { format!("|  {placeholder}") } else { placeholder }, pal.faint)
            } else {
                (if search_focused { format!("{}|", dlg.folder_query) } else { dlg.folder_query.clone() }, pal.text)
            };
            self.draw_text_left(&sq_text, sq_r, 12.2 * sc, 400, sq_col);

            // Folder rows.
            if lay.rows.is_empty() {
                self.draw_text("No matching folders", lay.list_r, 12.5 * sc, 400, pal.faint, false);
            }
            for &(idx, rr, dr) in &lay.rows {
                let Some(item) = dlg.listed.get(idx) else { continue };
                let selected = idx == dlg.selected;
                let hovered = dlg.hover == Some(SaveSpotKind::Row(idx)) || dlg.hover == Some(SaveSpotKind::Drill(idx));
                if selected {
                    if let Some(b) = self.brush(pal.accent.alpha(0.20)) {
                        self.rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT { rect: d2d_rect(rr), radiusX: 10.0 * sc, radiusY: 10.0 * sc },
                            &b,
                        );
                    }
                    if let Some(rb) = self.brush(pal.accent.alpha(0.65)) {
                        self.rt.DrawRoundedRectangle(
                            &D2D1_ROUNDED_RECT { rect: d2d_rect(rr), radiusX: 10.0 * sc, radiusY: 10.0 * sc },
                            &rb,
                            1.0,
                            None,
                        );
                    }
                } else if hovered {
                    if let Some(b) = self.brush(pal.glow) {
                        self.rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT { rect: d2d_rect(rr), radiusX: 10.0 * sc, radiusY: 10.0 * sc },
                            &b,
                        );
                    }
                }

                let f_ico = rect(rr.x + 8.0 * sc, rr.y, 22.0 * sc, rr.h);
                let ico_col = if selected || item.tag == "Arke" || item.tag == "Here" { pal.accent } else { pal.dim };
                self.draw_text("\u{E8B7}", f_ico, 14.5 * sc, 400, ico_col, true);

                let tag_w = 54.0 * sc;
                let right_bound = dr.map_or(rr.right() - 8.0 * sc, |d| d.x - 4.0 * sc);
                let tag_r = rect(right_bound - tag_w, rr.y + (rr.h - 20.0 * sc) / 2.0, tag_w, 20.0 * sc);
                let tag_bg = if item.tag == "Arke" || item.tag == "Here" { pal.accent.alpha(0.18) } else { pal.track };
                let tag_fg = if item.tag == "Arke" || item.tag == "Here" { pal.accent } else { pal.dim };
                if let Some(tb) = self.brush(tag_bg) {
                    self.rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT { rect: d2d_rect(tag_r), radiusX: 10.0 * sc, radiusY: 10.0 * sc },
                        &tb,
                    );
                }
                self.draw_text(item.tag, tag_r, 10.5 * sc, 600, tag_fg, false);

                let tx = f_ico.right() + 6.0 * sc;
                let tw = (tag_r.x - tx - 8.0 * sc).max(20.0);
                let name_r = rect(tx, rr.y + 2.0 * sc, tw, rr.h * 0.52);
                let path_r = rect(tx, rr.y + rr.h * 0.50, tw, rr.h * 0.44);
                self.draw_text_left(&item.name, name_r, 12.5 * sc, 600, pal.text);
                let path_str = item.path.display().to_string();
                self.draw_text_left(&path_str, path_r, 10.5 * sc, 400, pal.faint);

                if let Some(d_r) = dr {
                    if dlg.hover == Some(SaveSpotKind::Drill(idx)) {
                        if let Some(hb) = self.brush(pal.glow) {
                            self.rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT { rect: d2d_rect(d_r), radiusX: d_r.h / 2.0, radiusY: d_r.h / 2.0 },
                                &hb,
                            );
                        }
                    }
                    self.draw_text("\u{E76C}", d_r, 11.0 * sc, 400, pal.dim, true);
                }
            }

            // Footer: inline error or hints + "Save & Arke" + "Save" buttons.
            if let Some(err) = &dlg.error {
                self.draw_text_left(err, lay.hint_r, 11.5 * sc, 600, pal.bad);
            } else {
                self.draw_text_left("Tab name · → browse · ↵ save", lay.hint_r, 11.0 * sc, 400, pal.faint);
            }
            if let Some(ar) = lay.save_arke_r {
                let bg = if dlg.hover == Some(SaveSpotKind::SaveAndArke) { pal.glow } else { pal.card };
                if let Some(b) = self.brush(bg) {
                    self.rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT { rect: d2d_rect(ar), radiusX: ar.h / 2.0, radiusY: ar.h / 2.0 },
                        &b,
                    );
                }
                if let Some(rb) = self.brush(pal.line) {
                    self.rt.DrawRoundedRectangle(
                        &D2D1_ROUNDED_RECT { rect: d2d_rect(ar), radiusX: ar.h / 2.0, radiusY: ar.h / 2.0 },
                        &rb,
                        1.0,
                        None,
                    );
                }
                self.draw_text("Save & Arke", ar, 12.0 * sc, 600, pal.text, false);
            }
            let save_bg = if dlg.hover == Some(SaveSpotKind::Save) { pal.accent.mix(Color::WHITE, 0.14) } else { pal.accent };
            if let Some(b) = self.brush(save_bg) {
                self.rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT { rect: d2d_rect(lay.save_r), radiusX: lay.save_r.h / 2.0, radiusY: lay.save_r.h / 2.0 },
                    &b,
                );
            }
            self.draw_text("Save", lay.save_r, 12.5 * sc, 600, pal.on_accent, false);
        }
    }

    fn draw_text(&self, text: &str, r: Rect, size: f32, weight: i32, color: Color, icon: bool) {
        let Some(br) = self.brush(color) else { return };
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
            let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let wide: Vec<u16> = text.encode_utf16().collect();
            self.rt.DrawText(&wide, &fmt, &d2d_rect(r), &br, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
        }
    }

    fn draw_annotation(&self, ann: &Annotation) {
        unsafe {
            match ann {
                Annotation::Blur { r } => {
                    let rr = D2D1_ROUNDED_RECT { rect: d2d_rect(*r), radiusX: 4.0, radiusY: 4.0 };
                    self.rt.FillRoundedRectangle(&rr, &self.blur_brush);
                    if let Some(b) = self.brush(Color::WHITE.alpha(0.28)) {
                        self.rt.DrawRoundedRectangle(&rr, &b, 1.0, None);
                    }
                }
                Annotation::Box { r, color, width } => {
                    if let Some(b) = self.brush(*color) {
                        let rr = D2D1_ROUNDED_RECT { rect: d2d_rect(*r), radiusX: 6.0, radiusY: 6.0 };
                        self.rt.DrawRoundedRectangle(&rr, &b, *width, &self.round_stroke);
                    }
                }
                Annotation::Pen { pts, color, width } => {
                    self.draw_polyline(pts, *color, *width);
                }
                Annotation::Highlight { pts, color, width } => {
                    self.draw_polyline(pts, color.alpha(0.38), *width);
                }
                Annotation::Arrow { x0, y0, x1, y1, color, width } => {
                    let dx = x1 - x0;
                    let dy = y1 - y0;
                    let len = dx.hypot(dy);
                    if len < 1.0 {
                        return;
                    }
                    let (ux, uy) = (dx / len, dy / len);
                    let head_len = (width * 4.4).max(14.0).min(len * 0.65);
                    let head_w = head_len * 0.62;
                    let bx = x1 - ux * head_len;
                    let by = y1 - uy * head_len;
                    let sx = x1 - ux * (head_len * 0.65);
                    let sy = y1 - uy * (head_len * 0.65);
                    let Some(br) = self.brush(*color) else { return };
                    self.rt.DrawLine(v2(*x0, *y0), v2(sx, sy), &br, *width, &self.round_stroke);
                    if let Ok(geo) = self.factory.CreatePathGeometry() {
                        if let Ok(sink) = geo.Open() {
                            let (px, py) = (-uy * head_w, ux * head_w);
                            sink.BeginFigure(v2(*x1, *y1), D2D1_FIGURE_BEGIN_FILLED);
                            sink.AddLine(v2(bx + px, by + py));
                            sink.AddLine(v2(bx - px, by - py));
                            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                            if sink.Close().is_ok() {
                                self.rt.FillGeometry(&geo, &br, None);
                            }
                        }
                    }
                }
            }
        }
    }

    fn draw_polyline(&self, pts: &[(f32, f32)], color: Color, width: f32) {
        if pts.is_empty() {
            return;
        }
        let Some(br) = self.brush(color) else { return };
        unsafe {
            if pts.len() == 1 {
                let r = width / 2.0;
                self.rt.FillEllipse(&D2D1_ELLIPSE { point: v2(pts[0].0, pts[0].1), radiusX: r, radiusY: r }, &br);
                return;
            }
            if let Ok(geo) = self.factory.CreatePathGeometry() {
                if let Ok(sink) = geo.Open() {
                    sink.BeginFigure(v2(pts[0].0, pts[0].1), D2D1_FIGURE_BEGIN_HOLLOW);
                    for &(x, y) in &pts[1..] {
                        sink.AddLine(v2(x, y));
                    }
                    sink.EndFigure(D2D1_FIGURE_END_OPEN);
                    if sink.Close().is_ok() {
                        self.rt.DrawGeometry(&geo, &br, width, &self.round_stroke);
                    }
                }
            }
        }
    }

    fn paint(&self, st: &SnipState, pal: &Palette) {
        unsafe {
            self.rt.BeginDraw();
            let full = rect(0.0, 0.0, st.w, st.h);
            self.rt.DrawBitmap(&self.bmp_sharp, Some(&d2d_rect(full)), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None);

            // Dim everything outside the active selection (or hovered window).
            let hole = st.sel.or(st.hover_win);
            let scrim_alpha = if st.sel.is_some() { 0.54 } else { 0.42 };
            if let Some(scrim) = self.brush(Color::BLACK.alpha(scrim_alpha)) {
                match hole {
                    Some(h) => {
                        // Four rectangles around the un-dimmed capture zone.
                        let top = rect(0.0, 0.0, st.w, h.y);
                        let bot = rect(0.0, h.bottom(), st.w, (st.h - h.bottom()).max(0.0));
                        let left = rect(0.0, h.y, h.x, h.h);
                        let right = rect(h.right(), h.y, (st.w - h.right()).max(0.0), h.h);
                        for r in [top, bot, left, right] {
                            if r.w > 0.0 && r.h > 0.0 {
                                self.rt.FillRectangle(&d2d_rect(r), &scrim);
                            }
                        }
                    }
                    None => self.rt.FillRectangle(&d2d_rect(full), &scrim),
                }
            }

            // Draw annotations clipped strictly to the selection.
            if let Some(sel) = st.sel {
                self.rt.PushAxisAlignedClip(&d2d_rect(sel), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                for ann in &st.annotations {
                    self.draw_annotation(ann);
                }
                if let Some(ann) = &st.active_ann {
                    self.draw_annotation(ann);
                }
                self.rt.PopAxisAlignedClip();

                // Crisp selection outline + inner specular rim.
                let sc = st.active_monitor().scale.clamp(1.0, 2.25);
                if let Some(b) = self.brush(pal.accent) {
                    self.rt.DrawRectangle(&d2d_rect(sel), &b, (2.0 * sc).max(1.5), None);
                }
                if let Some(w) = self.brush(Color::WHITE.alpha(0.65)) {
                    let inner = sel.inset(1.5, 1.5);
                    if inner.w > 2.0 && inner.h > 2.0 {
                        self.rt.DrawRectangle(&d2d_rect(inner), &w, 1.0, None);
                    }
                }

                // 8 circular Liquid Glass resize handles when ready.
                if !matches!(st.drag, DragMode::SelectDrag { .. }) {
                    let hr = 5.0 * sc;
                    let fill_br = self.brush(Color::WHITE);
                    let ring_br = self.brush(pal.accent);
                    let pts = [
                        (sel.x, sel.y),
                        (sel.cx(), sel.y),
                        (sel.right(), sel.y),
                        (sel.right(), sel.cy()),
                        (sel.right(), sel.bottom()),
                        (sel.cx(), sel.bottom()),
                        (sel.x, sel.bottom()),
                        (sel.x, sel.cy()),
                    ];
                    if let (Some(fb), Some(rb)) = (fill_br, ring_br) {
                        for (hx, hy) in pts {
                            let el = D2D1_ELLIPSE { point: v2(hx, hy), radiusX: hr, radiusY: hr };
                            self.rt.FillEllipse(&el, &fb);
                            self.rt.DrawEllipse(&el, &rb, (1.8 * sc).max(1.5), None);
                        }
                    }
                }

                // Floating frosted-glass dimension badge (`W × H` + optional Beautify frame preset).
                let sc = st.active_monitor().scale.clamp(1.0, 2.25);
                let mon = st.active_monitor();
                let dim_text = if st.beautify != Beautify::None {
                    format!("{} × {}  ·  {} Frame", sel.w.round() as u32, sel.h.round() as u32, st.beautify.label())
                } else {
                    format!("{} × {}", sel.w.round() as u32, sel.h.round() as u32)
                };
                if st.beautify != Beautify::None {
                    let frame_col = beautify_preview_color(st.beautify, pal.accent);
                    if let Some(fb) = self.brush(frame_col.alpha(0.55)) {
                        let outer = sel.inset(-6.0 * sc, -6.0 * sc);
                        self.rt.DrawRoundedRectangle(
                            &D2D1_ROUNDED_RECT { rect: d2d_rect(outer), radiusX: 12.0 * sc, radiusY: 12.0 * sc },
                            &fb,
                            4.5 * sc,
                            None,
                        );
                    }
                }
                let pill_w = (dim_text.len() as f32 * 7.6 + 22.0) * sc;
                let pill_h = 26.0 * sc;
                let px = sel.x.clamp(mon.r.x + 8.0 * sc, (mon.r.right() - pill_w - 8.0 * sc).max(mon.r.x + 8.0 * sc));
                let py = if sel.y - pill_h - 8.0 * sc >= mon.r.y + 8.0 * sc {
                    sel.y - pill_h - 8.0 * sc
                } else {
                    sel.y + 8.0 * sc
                };
                let dim_r = rect(px.round(), py.round(), pill_w.round(), pill_h.round());
                self.fill_glass_pill(dim_r, pill_h / 2.0, pal);
                self.draw_text(&dim_text, dim_r, 12.0 * sc, 600, pal.text, false);
            } else {
                // Hovered window frame preview.
                if let Some(hw) = st.hover_win {
                    let sc = st.monitor_at(hw.cx(), hw.cy()).scale.clamp(1.0, 2.25);
                    if let Some(b) = self.brush(pal.accent) {
                        self.rt.DrawRoundedRectangle(
                            &D2D1_ROUNDED_RECT { rect: d2d_rect(hw), radiusX: 6.0 * sc, radiusY: 6.0 * sc },
                            &b,
                            (2.2 * sc).max(2.0),
                            None,
                        );
                    }
                }
                // Crosshair guides & top frosted glass hint pill on the cursor's monitor.
                let mon = st.active_monitor();
                let sc = mon.scale.clamp(1.0, 2.25);
                if let Some(g) = self.brush(Color::WHITE.alpha(0.28)) {
                    self.rt.DrawLine(v2(st.cursor.0, mon.r.y), v2(st.cursor.0, mon.r.bottom()), &g, 1.0, None);
                    self.rt.DrawLine(v2(mon.r.x, st.cursor.1), v2(mon.r.right(), st.cursor.1), &g, 1.0, None);
                }
                let hint = match st.mode {
                    SnipMode::Ocr => "Drag over any text to extract (OCR)  ·  Click a window  ·  Esc Cancel",
                    SnipMode::Record(crate::recorder::Format::Gif) => "Drag a region or click a window to record Animated GIF  ·  Esc Cancel",
                    SnipMode::Record(_) => "Drag a region or click a window to record MP4 / GIF  ·  Esc Cancel",
                    SnipMode::Normal => "Click a window or drag to capture  ·  F Full screen  ·  T OCR  ·  Esc Cancel",
                };
                let hw = (470.0 * sc).min(mon.r.w - 32.0 * sc);
                let hh = 36.0 * sc;
                let hr = rect((mon.r.cx() - hw / 2.0).round(), (mon.r.y + 24.0 * sc).round(), hw.round(), hh.round());
                self.fill_glass_pill(hr, hh / 2.0, pal);
                self.draw_text(hint, hr, 12.5 * sc, 500, pal.text, false);
            }

            // Floating Liquid Glass toolbar when selection is ready (and Save popover is closed).
            if st.save.is_none() {
                if let Some((bar, spots, sc)) = st.toolbar_layout() {
                self.fill_glass_pill(bar, bar.h / 2.0, pal);

                // Subtle vertical dividers between groups.
                if let Some(db) = self.brush(pal.line) {
                    for idx in [5usize, 11, 14, 18] {
                        if let (Some(a), Some(b)) = (spots.get(idx), spots.get(idx + 1)) {
                            let dx = (a.r.right() + b.r.x) / 2.0;
                            self.rt.DrawLine(v2(dx, bar.y + 10.0 * sc), v2(dx, bar.bottom() - 10.0 * sc), &db, 1.0, None);
                        }
                    }
                }

                for spot in &spots {
                    let hovered = st.hover_btn == Some(spot.btn);
                    match spot.btn {
                        Btn::Tool(t) => {
                            let active = st.tool == t;
                            let bg = if active {
                                Some(pal.accent)
                            } else if hovered {
                                Some(pal.glow)
                            } else {
                                None
                            };
                            if let Some(c) = bg.and_then(|c| self.brush(c)) {
                                self.rt.FillRoundedRectangle(
                                    &D2D1_ROUNDED_RECT { rect: d2d_rect(spot.r), radiusX: 10.0 * sc, radiusY: 10.0 * sc },
                                    &c,
                                );
                            }
                            let glyph = match t {
                                Tool::Select => "\u{E8B0}",    // Pointer / Select
                                Tool::Arrow => "\u{E72A}",     // Forward arrow
                                Tool::Box => "\u{E739}",       // Square / Box
                                Tool::Pen => "\u{E70F}",       // Edit / Pen
                                Tool::Highlight => "\u{E7E6}", // Highlight
                                Tool::Blur => "\u{F0E2}",      // Grid / Mosaic Blur
                            };
                            let fg = if active { pal.on_accent } else { pal.text };
                            self.draw_text(glyph, spot.r, 14.5 * sc, 400, fg, true);
                        }
                        Btn::Color(i) => {
                            let col = SWATCHES[i];
                            let rad = (spot.r.w * 0.42).max(5.0);
                            if let Some(b) = self.brush(col) {
                                self.rt.FillEllipse(&D2D1_ELLIPSE { point: v2(spot.r.cx(), spot.r.cy()), radiusX: rad, radiusY: rad }, &b);
                            }
                            let selected = st.color_idx == i;
                            if selected || hovered {
                                let ring_col = if selected { pal.text } else { pal.dim };
                                if let Some(rb) = self.brush(ring_col) {
                                    self.rt.DrawEllipse(
                                        &D2D1_ELLIPSE { point: v2(spot.r.cx(), spot.r.cy()), radiusX: rad + 2.5 * sc, radiusY: rad + 2.5 * sc },
                                        &rb,
                                        1.6 * sc,
                                        None,
                                    );
                                }
                            }
                        }
                        Btn::Undo | Btn::Redo | Btn::Fullscreen | Btn::Ocr | Btn::Beautify | Btn::Pin | Btn::Record | Btn::SaveAs | Btn::Cancel => {
                            let enabled = match spot.btn {
                                Btn::Undo => !st.annotations.is_empty(),
                                Btn::Redo => !st.redo.is_empty(),
                                _ => true,
                            };
                            let active = spot.btn == Btn::Beautify && st.beautify != Beautify::None;
                            if active {
                                if let Some(b) = self.brush(pal.accent) {
                                    self.rt.FillRoundedRectangle(
                                        &D2D1_ROUNDED_RECT { rect: d2d_rect(spot.r), radiusX: 10.0 * sc, radiusY: 10.0 * sc },
                                        &b,
                                    );
                                }
                            } else if hovered && enabled {
                                if let Some(b) = self.brush(pal.glow) {
                                    self.rt.FillRoundedRectangle(
                                        &D2D1_ROUNDED_RECT { rect: d2d_rect(spot.r), radiusX: 10.0 * sc, radiusY: 10.0 * sc },
                                        &b,
                                    );
                                }
                            }
                            let glyph = match spot.btn {
                                Btn::Undo => "\u{E7A7}",
                                Btn::Redo => "\u{E7A6}",
                                Btn::Fullscreen => "\u{E740}",
                                Btn::Ocr => "\u{E8C1}",
                                Btn::Beautify => "\u{E734}",
                                Btn::Pin => "\u{E718}",
                                Btn::Record => "\u{E714}",
                                Btn::SaveAs => "\u{E74E}",
                                Btn::Cancel => "\u{E711}",
                                _ => "",
                            };
                            let fg = if active {
                                pal.on_accent
                            } else if !enabled {
                                pal.faint
                            } else if spot.btn == Btn::Record || (spot.btn == Btn::Cancel && hovered) {
                                pal.bad
                            } else {
                                pal.text
                            };
                            self.draw_text(glyph, spot.r, 14.5 * sc, 400, fg, true);
                        }
                        Btn::Copy => {
                            let bg = if hovered { pal.accent.mix(Color::WHITE, 0.14) } else { pal.accent };
                            if let Some(b) = self.brush(bg) {
                                self.rt.FillRoundedRectangle(
                                    &D2D1_ROUNDED_RECT { rect: d2d_rect(spot.r), radiusX: spot.r.h / 2.0, radiusY: spot.r.h / 2.0 },
                                    &b,
                                );
                            }
                            self.draw_text("Copy", spot.r, 12.5 * sc, 600, pal.on_accent, false);
                        }
                    }
                }
            }
            }

            self.paint_save_dialog(st, pal);

            let _ = self.rt.EndDraw(None, None);
        }
    }
}

fn d2d_rect(r: Rect) -> D2D_RECT_F {
    D2D_RECT_F { left: r.x, top: r.y, right: r.right(), bottom: r.bottom() }
}
fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

struct ArkeInbox {
    tabs: Mutex<Option<Vec<FolderChoice>>>,
    search: Mutex<Option<(u64, Vec<FolderChoice>)>>,
}

struct Session {
    pal: Palette,
    st: SnipState,
    ann_anchor: (f32, f32),
    renderer: Option<Renderer>,
    inbox: Arc<ArkeInbox>,
}

thread_local! {
    static SESSION: RefCell<Option<Session>> = const { RefCell::new(None) };
}

fn update_box_annotation(sess: &mut Session, x: f32, y: f32) {
    let clamp = |px: f32, py: f32| match sess.st.sel {
        Some(s) => (px.clamp(s.x, s.right()), py.clamp(s.y, s.bottom())),
        None => (px, py),
    };
    let (ax, ay) = sess.ann_anchor;
    let (cx, cy) = clamp(x, y);
    if let Some(Annotation::Box { r, .. } | Annotation::Blur { r }) = &mut sess.st.active_ann {
        *r = rect_from_points(ax, ay, cx, cy);
    }
}

fn cursor_for_state(st: &SnipState) -> PCWSTR {
    if let Some(dlg) = &st.save {
        return match dlg.hover {
            Some(SaveSpotKind::FileInput | SaveSpotKind::SearchInput) => IDC_IBEAM,
            Some(_) => IDC_HAND,
            None => IDC_ARROW,
        };
    }
    if st.hover_btn.is_some() {
        return IDC_HAND;
    }
    if st.tool == Tool::Select {
        if let Some(h) = st.hit_handle(st.cursor.0, st.cursor.1) {
            return match h {
                Handle::Nw | Handle::Se => IDC_SIZENWSE,
                Handle::Ne | Handle::Sw => IDC_SIZENESW,
                Handle::N | Handle::S => IDC_SIZENS,
                Handle::E | Handle::W => IDC_SIZEWE,
                Handle::Move => IDC_SIZEALL,
            };
        }
    }
    IDC_CROSS
}

fn spawn_arke_tabs_fetch(hwnd: HWND, inbox: Arc<ArkeInbox>) {
    if os::util::arke_exe().is_none() {
        return;
    }
    let hwnd_raw = hwnd.0 as isize;
    let _ = std::thread::Builder::new().name("snip-arke-tabs".into()).spawn(move || {
        if let Some(raw) = os::util::arke_api_raw(r#"{"v":1,"cmd":"state","selection":false}"#) {
            let tabs = parse_arke_state_folders(&raw);
            if !tabs.is_empty() {
                if let Ok(mut slot) = inbox.tabs.lock() {
                    *slot = Some(tabs);
                }
                unsafe {
                    let _ = PostMessageW(Some(HWND(hwnd_raw as _)), WM_ARKE_TABS, WPARAM(0), LPARAM(0));
                }
            }
        }
    });
}

fn spawn_arke_folder_search(hwnd: HWND, inbox: Arc<ArkeInbox>, gen: u64, query: String) {
    if os::util::arke_exe().is_none() {
        return;
    }
    let hwnd_raw = hwnd.0 as isize;
    let _ = std::thread::Builder::new().name("snip-arke-search".into()).spawn(move || {
        let req = serde_json::json!({"v": 1, "cmd": "search", "query": query, "limit": 45, "scope": "computer"}).to_string();
        if let Some(raw) = os::util::arke_api_raw(&req) {
            let hits = parse_arke_search_folders(&raw);
            if let Ok(mut slot) = inbox.search.lock() {
                *slot = Some((gen, hits));
            }
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd_raw as _)), WM_ARKE_SEARCH, WPARAM(0), LPARAM(0));
            }
        }
    });
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        let (x, y) = ((l.0 & 0xffff) as i16 as i32, ((l.0 >> 16) & 0xffff) as i16 as i32);
        match msg {
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let _ = BeginPaint(hwnd, &mut ps);
                SESSION.with_borrow(|s| {
                    if let Some(sess) = s.as_ref() {
                        if let Some(r) = sess.renderer.as_ref() {
                            r.paint(&sess.st, &sess.pal);
                        }
                    }
                });
                let _ = EndPaint(hwnd, &ps);
                return LRESULT(0);
            }
            WM_ARKE_TABS => {
                SESSION.with_borrow_mut(|s| {
                    if let Some(sess) = s.as_mut() {
                        let tabs = sess.inbox.tabs.lock().ok().and_then(|mut g| g.take());
                        if let (Some(tabs), Some(dlg)) = (tabs, sess.st.save.as_mut()) {
                            dlg.apply_arke_tabs(tabs);
                        }
                    }
                });
                let _ = InvalidateRect(Some(hwnd), None, false);
                return LRESULT(0);
            }
            WM_ARKE_SEARCH => {
                SESSION.with_borrow_mut(|s| {
                    if let Some(sess) = s.as_mut() {
                        let found = sess.inbox.search.lock().ok().and_then(|mut g| g.take());
                        if let (Some((gen, hits)), Some(dlg)) = (found, sess.st.save.as_mut()) {
                            dlg.merge_arke_search(gen, hits);
                        }
                    }
                });
                let _ = InvalidateRect(Some(hwnd), None, false);
                return LRESULT(0);
            }
            WM_SETCURSOR => {
                let cur = SESSION.with_borrow(|s| s.as_ref().map_or(IDC_CROSS, |sess| cursor_for_state(&sess.st)));
                if let Ok(c) = LoadCursorW(None, cur) {
                    SetCursor(Some(c));
                }
                return LRESULT(1);
            }
            WM_MOUSEMOVE => {
                SESSION.with_borrow_mut(|s| {
                    if let Some(sess) = s.as_mut() {
                        sess.st.on_mouse_move(x, y);
                        if sess.st.drag == DragMode::Annotate {
                            update_box_annotation(sess, x as f32, y as f32);
                        }
                        if let Ok(c) = LoadCursorW(None, cursor_for_state(&sess.st)) {
                            SetCursor(Some(c));
                        }
                    }
                });
                let _ = InvalidateRect(Some(hwnd), None, false);
                return LRESULT(0);
            }
            WM_MOUSEWHEEL => {
                let delta = (w.0 >> 16) as i16;
                SESSION.with_borrow_mut(|s| {
                    if let Some(sess) = s.as_mut() {
                        if let Some(dlg) = sess.st.save.as_mut() {
                            dlg.scroll_by(if delta > 0 { -1 } else { 1 });
                        }
                    }
                });
                let _ = InvalidateRect(Some(hwnd), None, false);
                return LRESULT(0);
            }
            WM_LBUTTONDOWN => {
                SetCapture(hwnd);
                let (done, fetch_tabs) = SESSION.with_borrow_mut(|s| {
                    let Some(sess) = s.as_mut() else { return (false, None) };
                    let had_save = sess.st.save.is_some();
                    sess.ann_anchor = (x as f32, y as f32);
                    sess.st.on_mouse_down(x, y);
                    let opened = !had_save && sess.st.save.is_some();
                    (sess.st.outcome.is_some(), opened.then(|| sess.inbox.clone()))
                });
                if let Some(inbox) = fetch_tabs {
                    spawn_arke_tabs_fetch(hwnd, inbox);
                }
                let _ = InvalidateRect(Some(hwnd), None, false);
                if done {
                    let _ = ReleaseCapture();
                    PostQuitMessage(0);
                }
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                let _ = ReleaseCapture();
                let done = SESSION.with_borrow_mut(|s| {
                    let Some(sess) = s.as_mut() else { return false };
                    if sess.st.drag == DragMode::Annotate {
                        update_box_annotation(sess, x as f32, y as f32);
                    }
                    sess.st.on_mouse_up(x, y);
                    sess.st.outcome.is_some()
                });
                let _ = InvalidateRect(Some(hwnd), None, false);
                if done {
                    PostQuitMessage(0);
                }
                return LRESULT(0);
            }
            WM_LBUTTONDBLCLK => {
                let done = SESSION.with_borrow_mut(|s| {
                    let Some(sess) = s.as_mut() else { return false };
                    sess.st.on_double_click(x, y);
                    sess.st.outcome.is_some()
                });
                let _ = InvalidateRect(Some(hwnd), None, false);
                if done {
                    PostQuitMessage(0);
                }
                return LRESULT(0);
            }
            WM_RBUTTONUP => {
                let done = SESSION.with_borrow_mut(|s| {
                    let Some(sess) = s.as_mut() else { return false };
                    sess.st.on_right_click();
                    sess.st.outcome.is_some()
                });
                let _ = InvalidateRect(Some(hwnd), None, false);
                if done {
                    PostQuitMessage(0);
                }
                return LRESULT(0);
            }
            WM_CHAR => {
                if let Some(ch) = char::from_u32(w.0 as u32) {
                    let search = SESSION.with_borrow_mut(|s| {
                        let sess = s.as_mut()?;
                        sess.st.on_char(ch).map(|(gen, q)| (sess.inbox.clone(), gen, q))
                    });
                    if let Some((inbox, gen, q)) = search {
                        spawn_arke_folder_search(hwnd, inbox, gen, q);
                    }
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                return LRESULT(0);
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
                let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                let (done, fetch_tabs, search) = SESSION.with_borrow_mut(|s| {
                    let Some(sess) = s.as_mut() else { return (false, None, None) };
                    let (opened, async_q) = sess.st.on_key(VIRTUAL_KEY(w.0 as u16), ctrl, shift);
                    (
                        sess.st.outcome.is_some(),
                        opened.then(|| sess.inbox.clone()),
                        async_q.map(|(gen, q)| (sess.inbox.clone(), gen, q)),
                    )
                });
                if let Some(inbox) = fetch_tabs {
                    spawn_arke_tabs_fetch(hwnd, inbox);
                }
                if let Some((inbox, gen, q)) = search {
                    spawn_arke_folder_search(hwnd, inbox, gen, q);
                }
                let _ = InvalidateRect(Some(hwnd), None, false);
                if done {
                    PostQuitMessage(0);
                }
                return LRESULT(0);
            }
            WM_CLOSE => {
                PostQuitMessage(0);
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, w, l)
    }
}

fn run_session(pal: Palette, link: Link, mode: SnipMode) -> Result<()> {
    let cap = capture_desktop()?;
    let hinst: HINSTANCE = unsafe { GetModuleHandleW(None)? }.into();
    CLASS_ONCE.call_once(|| unsafe {
        let wc = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst,
            hCursor: LoadCursorW(None, IDC_CROSS).unwrap_or_default(),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        RegisterClassW(&wc);
    });

    let st = SnipState::new(cap.desktop.w as f32, cap.desktop.h as f32, cap.monitors, cap.windows, cap.cursor, mode);
    let inbox = Arc::new(ArkeInbox { tabs: Mutex::new(None), search: Mutex::new(None) });
    SESSION.set(Some(Session { pal, st, ann_anchor: (0.0, 0.0), renderer: None, inbox }));

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            CLASS_NAME,
            w!("Arklight Snipper"),
            WS_POPUP,
            cap.vx,
            cap.vy,
            cap.desktop.w as i32,
            cap.desktop.h as i32,
            None,
            None,
            Some(hinst),
            None,
        )?
    };

    let renderer = Renderer::new(hwnd, &cap.desktop, &cap.blurred)?;
    SESSION.with_borrow_mut(|s| {
        if let Some(sess) = s.as_mut() {
            sess.renderer = Some(renderer);
        }
    });

    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(hwnd));
        let _ = InvalidateRect(Some(hwnd), None, false);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = DestroyWindow(hwnd);
    }

    let finished = SESSION.take();
    let Some(sess) = finished else { return Ok(()) };
    let Some(outcome) = sess.st.outcome else { return Ok(()) };
    if outcome == Outcome::Cancel {
        return Ok(());
    }
    let Some(sel) = sess.st.sel else { return Ok(()) };

    if outcome == Outcome::Record {
        let screen_rect = (
            cap.vx + sel.x.round() as i32,
            cap.vy + sel.y.round() as i32,
            sel.w.round() as i32,
            sel.h.round() as i32,
        );
        let fmt = match sess.st.mode {
            SnipMode::Record(f) => f,
            _ => crate::recorder::Format::Auto,
        };
        crate::recorder::start(screen_rect, link, fmt);
        return Ok(());
    }

    let raw_baked = bake_crop(&cap.desktop, &cap.blurred, sel, &sess.st.annotations);
    if outcome == Outcome::Ocr {
        let link = link.clone();
        let _ = std::thread::Builder::new().name("arklight-ocr".into()).spawn(move || {
            let res = os::ocr::recognize(&raw_baked);
            if let Ok(ref text) = res {
                os::clipboard::write(0, &Clip::Text(text.clone()));
            }
            link.send(Msg::OcrDone(res));
        });
        return Ok(());
    }

    let baked = if sess.st.beautify != Beautify::None {
        beautify_pixels(&raw_baked, sess.st.beautify, pal.accent)
    } else {
        raw_baked
    };
    match outcome {
        Outcome::Copy => {
            let (_, saved) = copy_and_keep(&baked);
            link.send(Msg::Snipped { path: saved.map(|p| p.to_string_lossy().into_owned()), saved_as: false });
        }
        Outcome::Pin => {
            let screen_rect = (
                cap.vx + sel.x.round() as i32,
                cap.vy + sel.y.round() as i32,
                baked.w as i32,
                baked.h as i32,
            );
            crate::pin_shot::open(baked, screen_rect, pal, link);
        }
        Outcome::SaveTo { path: dest, open_in_arke } => {
            if let Some(parent) = dest.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if os::image::save_png(&dest, &baked).is_ok() {
                if let Some(parent) = dest.parent() {
                    save_last_snip_dir(parent);
                }
                if let Ok(bytes) = std::fs::read(&dest) {
                    os::keys::mark_snip();
                    os::clipboard::write(0, &Clip::Png(bytes));
                }
                let path_str = dest.to_string_lossy().into_owned();
                if open_in_arke {
                    os::util::reveal(&path_str);
                }
                link.send(Msg::Snipped { path: Some(path_str), saved_as: true });
            } else {
                let (copied, kept) = copy_and_keep(&baked);
                link.send(Msg::SnipNotSaved { copied, kept: kept.is_some() });
            }
        }
        Outcome::Cancel | Outcome::Ocr | Outcome::Record => {}
    }
    Ok(())
}

/// Default `Pictures\Screenshots` folder.
fn screenshots_dir() -> PathBuf {
    known_dir(&FOLDERID_Screenshots, KF_FLAG_CREATE).unwrap_or_else(|| {
        user_home().join("Pictures").join("Screenshots")
    })
}

fn known_dir(id: &GUID, flags: KNOWN_FOLDER_FLAG) -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(id, flags, None).ok()?;
        let s = os::util::take(p);
        (!s.is_empty()).then(|| PathBuf::from(s))
    }
}

fn user_home() -> PathBuf {
    std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_else(std::env::temp_dir)
}

fn default_stem() -> String {
    let st = unsafe { GetLocalTime() };
    format!(
        "Screenshot {:04}-{:02}-{:02} {:02}{:02}{:02}",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
    )
}

fn default_filename() -> String {
    format!("{}.png", default_stem())
}

fn is_bad_filename_char(c: char) -> bool {
    matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
}

fn sanitize_stem(raw: &str) -> std::result::Result<String, &'static str> {
    let mut s = raw.trim().to_string();
    if let Some(stripped) = s.strip_suffix(".png").or_else(|| s.strip_suffix(".PNG")) {
        s = stripped.trim().to_string();
    }
    if s.is_empty() {
        return Err("Filename cannot be empty");
    }
    if s.chars().any(is_bad_filename_char) || s.ends_with('.') {
        return Err("Filename contains invalid characters");
    }
    Ok(s)
}

fn folder_display_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| path.display().to_string())
}

fn last_snip_dir_file() -> PathBuf {
    os::util::data_dir().join("last_snip_dir.txt")
}

fn load_last_snip_dir() -> Option<PathBuf> {
    let text = std::fs::read_to_string(last_snip_dir_file()).ok()?;
    let p = PathBuf::from(text.trim());
    p.is_dir().then_some(p)
}

fn save_last_snip_dir(dir: &Path) {
    let _ = std::fs::create_dir_all(os::util::data_dir());
    let _ = std::fs::write(last_snip_dir_file(), dir.display().to_string());
}

fn initial_save_folders() -> Vec<FolderChoice> {
    let mut out = Vec::new();
    let mut push = |name: String, path: PathBuf, tag: &'static str| {
        let key = path.to_string_lossy().to_ascii_lowercase();
        if !out.iter().any(|x: &FolderChoice| x.path.to_string_lossy().to_ascii_lowercase() == key) {
            out.push(FolderChoice { name, path, tag });
        }
    };
    if let Some(last) = load_last_snip_dir() {
        push(folder_display_name(&last), last, "Recent");
    }
    push("Screenshots".into(), screenshots_dir(), "Default");
    let home = user_home();
    for (name, dir) in [
        ("Desktop", known_dir(&FOLDERID_Desktop, KF_FLAG_DEFAULT).unwrap_or_else(|| home.join("Desktop"))),
        ("Downloads", known_dir(&FOLDERID_Downloads, KF_FLAG_DEFAULT).unwrap_or_else(|| home.join("Downloads"))),
        ("Pictures", known_dir(&FOLDERID_Pictures, KF_FLAG_DEFAULT).unwrap_or_else(|| home.join("Pictures"))),
        ("Documents", known_dir(&FOLDERID_Documents, KF_FLAG_DEFAULT).unwrap_or_else(|| home.join("Documents"))),
    ] {
        if dir.is_dir() {
            push(name.into(), dir, "Quick");
        }
    }
    out
}

fn list_subfolders(dir: &Path) -> Vec<FolderChoice> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut dirs: Vec<FolderChoice> = entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            p.is_dir().then(|| FolderChoice { name: folder_display_name(&p), path: p, tag: "Folder" })
        })
        .collect();
    dirs.sort_by_key(|c| (c.name.starts_with('.'), c.name.to_lowercase()));
    dirs.truncate(200);
    dirs
}

fn parse_arke_state_folders(json: &str) -> Vec<FolderChoice> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else { return Vec::new() };
    let mut out = Vec::new();
    let Some(windows) = v["windows"].as_array() else { return out };
    // Active window/tab/pane first, then remaining open tabs.
    let mut ranked: Vec<(bool, PathBuf)> = Vec::new();
    for win in windows {
        let wa = win["active"].as_bool() == Some(true);
        for tab in win["tabs"].as_array().into_iter().flatten() {
            let ta = tab["active"].as_bool() == Some(true);
            for pane in tab["panes"].as_array().into_iter().flatten() {
                let pa = pane["active"].as_bool() == Some(true);
                let loc = &pane["location"];
                if loc["kind"].as_str() == Some("folder") {
                    if let Some(p) = loc["path"].as_str() {
                        let pb = PathBuf::from(p);
                        if pb.is_dir() {
                            ranked.push((wa && ta && pa, pb));
                        }
                    }
                }
            }
        }
    }
    ranked.sort_by_key(|(active, _)| !*active);
    for (_, pb) in ranked {
        let key = pb.to_string_lossy().to_ascii_lowercase();
        if !out.iter().any(|x: &FolderChoice| x.path.to_string_lossy().to_ascii_lowercase() == key) {
            out.push(FolderChoice { name: folder_display_name(&pb), path: pb, tag: "Arke" });
        }
    }
    out
}

fn parse_arke_search_folders(json: &str) -> Vec<FolderChoice> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else { return Vec::new() };
    let mut out = Vec::new();
    for hit in v["hits"].as_array().into_iter().flatten() {
        if hit["is_dir"].as_bool() != Some(true) {
            continue;
        }
        let Some(p) = hit["path"].as_str() else { continue };
        let lower = p.to_ascii_lowercase();
        if lower.contains(r"\appdata\") || lower.contains(r"\node_modules\") || lower.contains(r"\target\") || lower.contains(r"\.git") {
            continue;
        }
        let pb = PathBuf::from(p);
        if pb.is_dir() {
            out.push(FolderChoice { name: folder_display_name(&pb), path: pb, tag: "Arke" });
        }
    }
    out
}

fn unique_path(dir: &Path, filename: &str) -> PathBuf {
    let first = dir.join(filename);
    if !first.exists() {
        return first;
    }
    let stem = filename.strip_suffix(".png").unwrap_or(filename);
    for n in 1..=999 {
        let cand = dir.join(format!("{stem} ({n}).png"));
        if !cand.exists() {
            return cand;
        }
    }
    first
}

pub fn save_to_screenshots(p: &Pixels) -> Option<PathBuf> {
    auto_save_png(p)
}

fn auto_save_png(p: &Pixels) -> Option<PathBuf> {
    let dir = screenshots_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = unique_path(&dir, &default_filename());
    os::image::save_png(&path, p).ok()?;
    Some(path)
}

/// Puts a screenshot on the clipboard and in the Screenshots folder. Whether it was copied, and its file.
fn copy_and_keep(p: &Pixels) -> (bool, Option<PathBuf>) {
    let saved = auto_save_png(p);
    let png_bytes = saved.as_ref().and_then(|p| std::fs::read(p).ok()).or_else(|| encode_png_bytes(p));
    let copied = png_bytes.is_some_and(|bytes| {
        os::keys::mark_snip();
        os::clipboard::write(0, &Clip::Png(bytes))
    });
    (copied, saved)
}

fn encode_png_bytes(p: &Pixels) -> Option<Vec<u8>> {
    let tmp = std::env::temp_dir().join(format!("arklight-snip-{}.png", std::process::id()));
    os::image::save_png(&tmp, p).ok()?;
    let bytes = std::fs::read(&tmp).ok();
    let _ = std::fs::remove_file(&tmp);
    bytes
}

fn beautify_preview_color(style: Beautify, accent: Color) -> Color {
    match style {
        Beautify::None => accent,
        Beautify::Aurora => rgb(0x38BDF8),
        Beautify::Sunset => rgb(0xF43F5E),
        Beautify::Ocean => rgb(0x14B8A6),
        Beautify::Carbon => rgb(0x94A3B8),
    }
}

/// Wrap a screenshot in a studio gradient canvas with rounded corners, specular rim, and smooth SDF drop shadow.
pub fn beautify_pixels(src: &Pixels, style: Beautify, accent: Color) -> Pixels {
    if style == Beautify::None || src.w < 4 || src.h < 4 {
        return src.clone();
    }
    let pad = (src.w.min(src.h) as f32 * 0.085).clamp(28.0, 72.0).round() as u32;
    let cw = src.w + pad * 2;
    let ch = src.h + pad * 2;
    let mut bgra = vec![0u8; (cw * ch * 4) as usize];

    let (c0, c1, c2) = match style {
        Beautify::Aurora => (rgb(0x1E1B4B), rgb(0x0EA5E9).mix(accent, 0.28), rgb(0x8B5CF6)),
        Beautify::Sunset => (rgb(0x3B0764), rgb(0xF43F5E), rgb(0xF59E0B)),
        Beautify::Ocean => (rgb(0x0F172A), rgb(0x0D9488), rgb(0x38BDF8)),
        Beautify::Carbon => (rgb(0x111318), rgb(0x1F2633), rgb(0x334155)),
        Beautify::None => (accent, accent, accent),
    };

    let rad = (src.w.min(src.h) as f32 * 0.035).clamp(10.0, 18.0);
    let sx0 = pad as f32;
    let sy0 = pad as f32;
    let hx = src.w as f32 / 2.0 - rad;
    let hy = src.h as f32 / 2.0 - rad;
    let cx = sx0 + src.w as f32 / 2.0;
    let cy = sy0 + src.h as f32 / 2.0;
    let sh_y = cy + (pad as f32 * 0.16);
    let sh_blur = (pad as f32 * 0.52).max(12.0);
    let inv_w = 1.0 / cw.max(1) as f32;
    let inv_h = 1.0 / ch.max(1) as f32;

    let sdf = |px: f32, py: f32, center_y: f32| -> f32 {
        let qx = (px - cx).abs() - hx;
        let qy = (py - center_y).abs() - hy;
        qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - rad
    };

    for y in 0..ch {
        let fy = y as f32 + 0.5;
        let v = y as f32 * inv_h;
        for x in 0..cw {
            let fx = x as f32 + 0.5;
            let u = x as f32 * inv_w;

            // Smooth 3-stop diagonal mesh gradient background.
            let t = (u * 0.65 + v * 0.55).clamp(0.0, 1.0);
            let mut bg = if t < 0.5 {
                c0.mix(c1, t * 2.0)
            } else {
                c1.mix(c2, (t - 0.5) * 2.0)
            };
            // Subtle warm/bright top-left studio highlight.
            let glow = (1.0 - ((u - 0.22).hypot(v - 0.18) * 1.45).clamp(0.0, 1.0)).powi(2) * 0.14;
            bg = bg.mix(Color::WHITE, glow);

            let d_sh = sdf(fx, fy, sh_y);
            let mut r = bg.r;
            let mut g = bg.g;
            let mut b = bg.b;

            if d_sh < sh_blur * 1.9 {
                let sh_alpha = if d_sh <= 0.0 {
                    0.46
                } else {
                    let k = d_sh / sh_blur;
                    0.46 * (-k * k * 1.65).exp()
                };
                let inv = 1.0 - sh_alpha;
                r *= inv;
                g *= inv;
                b *= inv;
            }

            let d = sdf(fx, fy, cy);
            if d < 0.75 {
                let cov = (0.5 - d).clamp(0.0, 1.0);
                let ix = ((x as i32) - pad as i32).clamp(0, src.w.saturating_sub(1) as i32) as u32;
                let iy = ((y as i32) - pad as i32).clamp(0, src.h.saturating_sub(1) as i32) as u32;
                let si = ((iy * src.w + ix) * 4) as usize;
                let mut sb = src.bgra[si] as f32 / 255.0;
                let mut sg = src.bgra[si + 1] as f32 / 255.0;
                let mut sr = src.bgra[si + 2] as f32 / 255.0;
                // Crisp 1.2px specular glass rim right inside the rounded border.
                if d > -1.35 {
                    let rim = 0.22 * (1.0 - (d.abs() / 1.35).clamp(0.0, 1.0));
                    sr += (1.0 - sr) * rim;
                    sg += (1.0 - sg) * rim;
                    sb += (1.0 - sb) * rim;
                }
                let inv = 1.0 - cov;
                r = r * inv + sr * cov;
                g = g * inv + sg * cov;
                b = b * inv + sb * cov;
            }

            let di = ((y * cw + x) * 4) as usize;
            bgra[di] = (b * 255.0).round().clamp(0.0, 255.0) as u8;
            bgra[di + 1] = (g * 255.0).round().clamp(0.0, 255.0) as u8;
            bgra[di + 2] = (r * 255.0).round().clamp(0.0, 255.0) as u8;
            bgra[di + 3] = 255;
        }
    }

    Pixels { w: cw, h: ch, bgra }
}

// ---------- Software Crop & High-Quality Anti-Aliased Annotation Rasterizer ----------

/// Crop `sel` out of `desktop` and bake every annotation into crisp premultiplied BGRA pixels.
/// `blurred` is what the blur tool showed on screen.
fn bake_crop(desktop: &Pixels, blurred: &Pixels, sel: Rect, annotations: &[Annotation]) -> Pixels {
    let x0 = (sel.x.round() as i32).clamp(0, desktop.w.saturating_sub(1) as i32) as u32;
    let y0 = (sel.y.round() as i32).clamp(0, desktop.h.saturating_sub(1) as i32) as u32;
    let x1 = (sel.right().round() as i32).clamp((x0 + 1) as i32, desktop.w as i32) as u32;
    let y1 = (sel.bottom().round() as i32).clamp((y0 + 1) as i32, desktop.h as i32) as u32;
    let (cw, ch) = ((x1 - x0).max(1), (y1 - y0).max(1));

    let mut bgra = vec![0u8; (cw * ch * 4) as usize];
    for row in 0..ch {
        let src_start = (((y0 + row) * desktop.w + x0) * 4) as usize;
        let dst_start = (row * cw * 4) as usize;
        let row_bytes = (cw * 4) as usize;
        bgra[dst_start..dst_start + row_bytes].copy_from_slice(&desktop.bgra[src_start..src_start + row_bytes]);
    }
    let mut out = Pixels { w: cw, h: ch, bgra };
    let (ox, oy) = (x0 as f32, y0 as f32);

    for ann in annotations {
        match ann {
            Annotation::Blur { r } => cover(&mut out, r.offset(-ox, -oy), |x, y| {
                let across = |at: u32, from: u32, small: u32, full: u32| {
                    (((at + from) as f32 + 0.5) * small as f32 / full as f32 - 0.5).clamp(0.0, (small - 1) as f32)
                };
                soft_pixel(blurred, across(x, x0, blurred.w, desktop.w), across(y, y0, blurred.h, desktop.h))
            }),
            Annotation::Box { r, color, width } => draw_rounded_box(&mut out, r.offset(-ox, -oy), *color, *width, 6.0),
            Annotation::Pen { pts, color, width } => {
                let shifted: Vec<(f32, f32)> = pts.iter().map(|&(x, y)| (x - ox, y - oy)).collect();
                draw_stroke(&mut out, &shifted, *color, *width, 1.0);
            }
            Annotation::Highlight { pts, color, width } => {
                let shifted: Vec<(f32, f32)> = pts.iter().map(|&(x, y)| (x - ox, y - oy)).collect();
                draw_stroke(&mut out, &shifted, *color, *width, 0.36);
            }
            Annotation::Arrow { x0, y0, x1, y1, color, width } => {
                draw_arrow(&mut out, x0 - ox, y0 - oy, x1 - ox, y1 - oy, *color, *width);
            }
        }
    }
    out
}

fn blend_px(p: &mut Pixels, x: u32, y: u32, col: Color, alpha: f32) {
    let a = alpha.clamp(0.0, 1.0);
    if a <= 0.0 || x >= p.w || y >= p.h {
        return;
    }
    let i = ((y * p.w + x) * 4) as usize;
    let inv = 1.0 - a;
    let sb = col.b * 255.0;
    let sg = col.g * 255.0;
    let sr = col.r * 255.0;
    p.bgra[i] = (p.bgra[i] as f32 * inv + sb * a).round().clamp(0.0, 255.0) as u8;
    p.bgra[i + 1] = (p.bgra[i + 1] as f32 * inv + sg * a).round().clamp(0.0, 255.0) as u8;
    p.bgra[i + 2] = (p.bgra[i + 2] as f32 * inv + sr * a).round().clamp(0.0, 255.0) as u8;
    p.bgra[i + 3] = 255;
}

/// Replaces every pixel that `r` touches. Nothing of what was there stays.
fn cover(p: &mut Pixels, r: Rect, pixel: impl Fn(u32, u32) -> [u8; 4]) {
    let x0 = (r.x.floor() as i32).clamp(0, p.w as i32) as u32;
    let y0 = (r.y.floor() as i32).clamp(0, p.h as i32) as u32;
    let x1 = (r.right().ceil() as i32).clamp(0, p.w as i32) as u32;
    let y1 = (r.bottom().ceil() as i32).clamp(0, p.h as i32) as u32;
    for y in y0..y1 {
        for x in x0..x1 {
            let i = ((y * p.w + x) * 4) as usize;
            p.bgra[i..i + 4].copy_from_slice(&pixel(x, y));
        }
    }
}

/// The colour at a point between pixels, the way the preview stretches the blurred picture.
fn soft_pixel(p: &Pixels, x: f32, y: f32) -> [u8; 4] {
    let (x0, y0) = (x as u32, y as u32);
    let (x1, y1) = ((x0 + 1).min(p.w - 1), (y0 + 1).min(p.h - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let at = |x: u32, y: u32, c: usize| p.bgra[((y * p.w + x) * 4) as usize + c] as f32;
    std::array::from_fn(|c| {
        let top = at(x0, y0, c) * (1.0 - fx) + at(x1, y0, c) * fx;
        let bottom = at(x0, y1, c) * (1.0 - fx) + at(x1, y1, c) * fx;
        (top * (1.0 - fy) + bottom * fy).round() as u8
    })
}

fn dist_to_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let (vx, vy) = (bx - ax, by - ay);
    let len2 = vx * vx + vy * vy;
    if len2 <= 1e-6 {
        return (px - ax).hypot(py - ay);
    }
    let t = (((px - ax) * vx + (py - ay) * vy) / len2).clamp(0.0, 1.0);
    (px - (ax + vx * t)).hypot(py - (ay + vy * t))
}

/// Anti-aliased polyline rasterizer using a per-stroke coverage buffer (eliminates joint double-blending).
fn draw_stroke(p: &mut Pixels, pts: &[(f32, f32)], col: Color, width: f32, opacity: f32) {
    if pts.is_empty() {
        return;
    }
    let rad = (width / 2.0).max(0.75);
    let pad = rad + 1.5;
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for &(x, y) in pts {
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    }
    let bx0 = ((min_x - pad).floor() as i32).clamp(0, p.w as i32) as u32;
    let by0 = ((min_y - pad).floor() as i32).clamp(0, p.h as i32) as u32;
    let bx1 = ((max_x + pad).ceil() as i32).clamp(0, p.w as i32) as u32;
    let by1 = ((max_y + pad).ceil() as i32).clamp(0, p.h as i32) as u32;
    if bx1 <= bx0 || by1 <= by0 {
        return;
    }
    let (bw, bh) = ((bx1 - bx0) as usize, (by1 - by0) as usize);
    let mut cov = vec![0u8; bw * bh];

    let mut stamp_seg = |ax: f32, ay: f32, bx: f32, by: f32| {
        let sx0 = ((ax.min(bx) - pad).floor() as i32).clamp(bx0 as i32, bx1 as i32) as u32;
        let sy0 = ((ay.min(by) - pad).floor() as i32).clamp(by0 as i32, by1 as i32) as u32;
        let sx1 = ((ax.max(bx) + pad).ceil() as i32).clamp(bx0 as i32, bx1 as i32) as u32;
        let sy1 = ((ay.max(by) + pad).ceil() as i32).clamp(by0 as i32, by1 as i32) as u32;
        for yy in sy0..sy1 {
            for xx in sx0..sx1 {
                let d = dist_to_segment(xx as f32 + 0.5, yy as f32 + 0.5, ax, ay, bx, by);
                let a = (rad + 0.5 - d).clamp(0.0, 1.0);
                if a > 0.0 {
                    let v = (a * 255.0).round() as u8;
                    let idx = (yy - by0) as usize * bw + (xx - bx0) as usize;
                    if v > cov[idx] {
                        cov[idx] = v;
                    }
                }
            }
        }
    };

    if pts.len() == 1 {
        stamp_seg(pts[0].0, pts[0].1, pts[0].0, pts[0].1);
    } else {
        for seg in pts.windows(2) {
            stamp_seg(seg[0].0, seg[0].1, seg[1].0, seg[1].1);
        }
    }

    for yy in by0..by1 {
        for xx in bx0..bx1 {
            let c = cov[(yy - by0) as usize * bw + (xx - bx0) as usize];
            if c > 0 {
                blend_px(p, xx, yy, col, (c as f32 / 255.0) * opacity);
            }
        }
    }
}

fn draw_rounded_box(p: &mut Pixels, r: Rect, col: Color, width: f32, radius: f32) {
    let half = (width / 2.0).max(0.75);
    let q = radius.min(r.w / 2.0).min(r.h / 2.0);
    let pad = half + 1.5;
    let x0 = ((r.x - pad).floor() as i32).clamp(0, p.w as i32) as u32;
    let y0 = ((r.y - pad).floor() as i32).clamp(0, p.h as i32) as u32;
    let x1 = ((r.right() + pad).ceil() as i32).clamp(0, p.w as i32) as u32;
    let y1 = ((r.bottom() + pad).ceil() as i32).clamp(0, p.h as i32) as u32;
    let (cx, cy) = (r.cx(), r.cy());
    let (hx, hy) = (r.w / 2.0 - q, r.h / 2.0 - q);
    for yy in y0..y1 {
        for xx in x0..x1 {
            let px = (xx as f32 + 0.5 - cx).abs() - hx;
            let py = (yy as f32 + 0.5 - cy).abs() - hy;
            let sd = px.max(0.0).hypot(py.max(0.0)) + px.max(py).min(0.0) - q;
            let a = (half + 0.5 - sd.abs()).clamp(0.0, 1.0);
            if a > 0.0 {
                blend_px(p, xx, yy, col, a);
            }
        }
    }
}

fn draw_arrow(p: &mut Pixels, x0: f32, y0: f32, x1: f32, y1: f32, col: Color, width: f32) {
    let dx = x1 - x0;
    let dy = y1 - y0;
    let len = dx.hypot(dy);
    if len < 1.0 {
        return;
    }
    let (ux, uy) = (dx / len, dy / len);
    let head_len = (width * 4.4).max(14.0).min(len * 0.65);
    let head_w = head_len * 0.62;
    let (bx, by) = (x1 - ux * head_len, y1 - uy * head_len);
    let (sx, sy) = (x1 - ux * (head_len * 0.65), y1 - uy * (head_len * 0.65));
    let (px, py) = (-uy * head_w, ux * head_w);

    // Shaft
    draw_stroke(p, &[(x0, y0), (sx, sy)], col, width, 1.0);

    // Anti-aliased filled triangle arrowhead
    let v0 = (x1, y1);
    let v1 = (bx + px, by + py);
    let v2 = (bx - px, by - py);
    let min_x = (v0.0.min(v1.0).min(v2.0) - 1.5).floor() as i32;
    let min_y = (v0.1.min(v1.1).min(v2.1) - 1.5).floor() as i32;
    let max_x = (v0.0.max(v1.0).max(v2.0) + 1.5).ceil() as i32;
    let max_y = (v0.1.max(v1.1).max(v2.1) + 1.5).ceil() as i32;
    let tx0 = min_x.clamp(0, p.w as i32) as u32;
    let ty0 = min_y.clamp(0, p.h as i32) as u32;
    let tx1 = max_x.clamp(0, p.w as i32) as u32;
    let ty1 = max_y.clamp(0, p.h as i32) as u32;

    let edge = |ax: f32, ay: f32, bx: f32, by: f32, qx: f32, qy: f32| {
        let len = (bx - ax).hypot(by - ay).max(1e-6);
        ((qx - ax) * (by - ay) - (qy - ay) * (bx - ax)) / len
    };
    let sign = if edge(v0.0, v0.1, v1.0, v1.1, v2.0, v2.1) >= 0.0 { 1.0 } else { -1.0 };

    for yy in ty0..ty1 {
        for xx in tx0..tx1 {
            let (qx, qy) = (xx as f32 + 0.5, yy as f32 + 0.5);
            let e0 = edge(v0.0, v0.1, v1.0, v1.1, qx, qy) * sign;
            let e1 = edge(v1.0, v1.1, v2.0, v2.1, qx, qy) * sign;
            let e2 = edge(v2.0, v2.1, v0.0, v0.1, qx, qy) * sign;
            let d = e0.min(e1).min(e2);
            let a = (d + 0.5).clamp(0.0, 1.0);
            if a > 0.0 {
                blend_px(p, xx, yy, col, a);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_state() -> SnipState {
        let mons = vec![MonRect { r: rect(0.0, 0.0, 1920.0, 1080.0), scale: 1.0 }];
        let wins = vec![rect(100.0, 100.0, 600.0, 400.0), rect(400.0, 300.0, 800.0, 500.0)];
        SnipState::new(1920.0, 1080.0, mons, wins, (200.0, 200.0), SnipMode::Normal)
    }

    #[test]
    fn hover_snaps_topmost_window_and_click_selects_it() {
        let mut st = test_state();
        assert_eq!(st.hover_win, Some(rect(100.0, 100.0, 600.0, 400.0)));
        st.on_mouse_down(200, 200);
        st.on_mouse_up(202, 201);
        assert_eq!(st.sel, Some(rect(100.0, 100.0, 600.0, 400.0)));
        assert!(st.toolbar_layout().is_some());
    }

    #[test]
    fn drag_selects_custom_region_and_resize_clamps_minimum() {
        let mut st = test_state();
        st.on_mouse_down(500, 500);
        st.on_mouse_move(700, 650);
        st.on_mouse_up(700, 650);
        assert_eq!(st.sel, Some(rect(500.0, 500.0, 200.0, 150.0)));
        assert_eq!(st.hit_handle(700.0, 650.0), Some(Handle::Se));
        let shrunk = st.apply_resize(st.sel.unwrap(), Handle::Se, -300.0, -300.0);
        assert_eq!(shrunk.w, MIN_SEL);
        assert_eq!(shrunk.h, MIN_SEL);
    }

    #[test]
    fn undo_redo_and_keyboard_shortcuts() {
        let mut st = test_state();
        st.set_fullscreen();
        assert_eq!(st.sel, Some(rect(0.0, 0.0, 1920.0, 1080.0)));
        st.push_annotation(Annotation::Blur { r: rect(10.0, 10.0, 50.0, 50.0) });
        assert_eq!(st.annotations.len(), 1);
        st.on_key(VK_Z, true, false);
        assert!(st.annotations.is_empty() && st.redo.len() == 1);
        st.on_key(VK_Y, true, false);
        assert_eq!(st.annotations.len(), 1);
        st.on_key(VK_RETURN, false, false);
        assert_eq!(st.outcome, Some(Outcome::Copy));
    }

    #[test]
    fn bake_crop_blurs_and_draws_arrow() {
        // 48x48 checkerboard desktop -> crop 24x24, blur left half, draw red arrow on right half.
        let mut bgra = vec![0u8; 48 * 48 * 4];
        for y in 0..48 {
            for x in 0..48 {
                let v = if (x + y) % 2 == 0 { 240u8 } else { 20u8 };
                let i = (y * 48 + x) * 4;
                bgra[i..i + 4].copy_from_slice(&[v, v, v, 255]);
            }
        }
        let desk = Pixels { w: 48, h: 48, bgra };
        let anns = vec![
            Annotation::Blur { r: rect(10.0, 10.0, 12.0, 12.0) },
            Annotation::Arrow { x0: 22.0, y0: 22.5, x1: 32.0, y1: 22.5, color: rgb(0xFF0000), width: 3.0 },
        ];
        let out = bake_crop(&desk, &blurred(&desk), rect(10.0, 10.0, 24.0, 24.0), &anns);
        assert_eq!((out.w, out.h), (24, 24));
        // Inside the 12x12 blurred block, all pixels must be uniform averaged grey (~130).
        let p0 = out.bgra[0];
        assert!((120..=140).contains(&p0), "expected uniform average ~130, got {p0}");
        assert_eq!(out.bgra[0], out.bgra[(5 * 24 + 5) * 4]);
        // Inside the arrowhead at crop-local (19, 12), pixel must be strongly red (BGRA index +2).
        let head = (12 * 24 + 19) * 4;
        assert!(out.bgra[head + 2] > 200 && out.bgra[head] < 60, "expected red arrow head, got {:?}", &out.bgra[head..head + 4]);
    }

    #[test]
    fn blur_hides_big_letters_in_the_file_too() {
        // Black and white bars 20 pixels wide, like the strokes of a headline.
        let bgra = (0..400 * 200).flat_map(|i| if i % 400 / 20 % 2 == 0 { [255; 4] } else { [0, 0, 0, 255] }).collect();
        let desk = Pixels { w: 400, h: 200, bgra };
        let tool = [Annotation::Blur { r: rect(100.0, 50.0, 200.0, 100.0) }];
        let out = bake_crop(&desk, &blurred(&desk), rect(50.0, 20.0, 300.0, 160.0), &tool);
        let row: Vec<u8> = (0..300).map(|x| out.bgra[(80 * 300 + x) * 4]).collect();
        let spread = |v: &[u8]| v.iter().max().unwrap() - v.iter().min().unwrap();
        assert_eq!(spread(&row[..50]), 255, "outside the box nothing changes");
        assert_eq!(spread(&row[250..]), 255, "outside the box nothing changes");
        assert!(spread(&row[50..250]) <= 12, "the bars still show: {}", spread(&row[50..250]));
    }

    #[test]
    fn sanitize_stem_strips_extension_and_rejects_bad_names() {
        assert_eq!(sanitize_stem("  bug-report.png ").unwrap(), "bug-report");
        assert_eq!(sanitize_stem("shot_1").unwrap(), "shot_1");
        assert!(sanitize_stem("   ").is_err());
        assert!(sanitize_stem("bad:name").is_err());
        assert!(sanitize_stem("trailing.").is_err());
    }

    #[test]
    fn save_dialog_merges_arke_tabs_filters_and_resolves_target() {
        let dir = std::env::temp_dir().join(format!("arklight-snip-save-{}", std::process::id()));
        let sub = dir.join("work");
        std::fs::create_dir_all(&sub).unwrap();
        let base = vec![FolderChoice { name: "Root".into(), path: dir.clone(), tag: "Quick" }];
        let mut st = test_state();
        st.set_fullscreen();
        st.open_save_dialog(base, true);
        let dlg = st.save.as_mut().unwrap();
        dlg.apply_arke_tabs(vec![FolderChoice { name: "work".into(), path: sub.clone(), tag: "Arke" }]);
        assert_eq!(dlg.listed[0].path, sub, "active Arke tab should appear first");
        assert_eq!(dlg.listed[0].tag, "Arke");
        // Switch focus to filename, clear, type custom name, confirm with Ctrl+Enter (Save & Arke).
        st.on_key(VK_TAB, false, false);
        assert_eq!(st.save.as_ref().unwrap().focus, SaveFocus::FileName);
        st.on_key(VK_BACK, true, false);
        for c in "demo".chars() {
            st.on_char(c);
        }
        st.on_key(VK_RETURN, true, false);
        assert_eq!(st.outcome, Some(Outcome::SaveTo { path: sub.join("demo.png"), open_in_arke: true }));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn ocr_mode_finishes_on_first_region_drag_and_beautify_frames_pixels() {
        let mons = vec![MonRect { r: rect(0.0, 0.0, 1920.0, 1080.0), scale: 1.0 }];
        let mut st = SnipState::new(1920.0, 1080.0, mons, vec![], (100.0, 100.0), SnipMode::Ocr);
        st.on_mouse_down(100, 100);
        st.on_mouse_move(260, 180);
        st.on_mouse_up(260, 180);
        assert_eq!(st.outcome, Some(Outcome::Ocr));

        let src = Pixels { w: 60, h: 40, bgra: vec![200u8; 60 * 40 * 4] };
        let framed = beautify_pixels(&src, Beautify::Aurora, rgb(0x7AA2F7));
        assert!(framed.w > src.w && framed.h > src.h);
        // Center pixel stays untouched original brightness.
        let ci = ((framed.h / 2) * framed.w + (framed.w / 2)) as usize * 4;
        assert_eq!(framed.bgra[ci], 200);
        assert_eq!(framed.bgra[ci + 3], 255);
    }
}
