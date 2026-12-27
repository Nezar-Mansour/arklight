//! Floating Liquid Glass Clipboard Text Pad & 1-click text transforms.
//!
//! Opens any clipboard text item (or a blank scratch pad) in a borderless, always-on-top
//! floating editor so you can freely edit, trim, format JSON, deduplicate, sort, redact
//! secrets/emails/IPs, save to Scratchpad or `.txt`, Copy, or Paste Back into your active window.

use crate::jobs::{Link, Msg};
use smooth_core::color::{rgb, Color, Palette};
use smooth_core::{rect, Rect};
use smooth_platform as os;
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Once;
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Controls::EM_SETSEL;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_numerics::Vector2;

static PAD_CLASS_ONCE: Once = Once::new();
const CLASS_NAME: PCWSTR = w!("ArklightTextPad");
const EDIT_ID: usize = 101;
const TIMER_HUD: usize = 1;
const WM_MOUSELEAVE: u32 = 0x02A3;
const INIT_W: i32 = 580;
const INIT_H: i32 = 420;
const MIN_W: i32 = 480;
const MIN_H: i32 = 300;
const HEADER_H: f32 = 38.0;
const TOOLBAR_H: f32 = 36.0;
const FOOTER_H: f32 = 44.0;
const PAD_X: f32 = 12.0;

/// One-click text transforms shared between the Floating Text Pad and the GPUI `clip` menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transform {
    Trim,
    OneLine,
    PrettyJson,
    Dedupe,
    Sort,
    StripEmpty,
    Redact,
    CycleCase,
}

impl Transform {
    pub const ALL: &'static [Transform] = &[
        Transform::Trim,
        Transform::OneLine,
        Transform::PrettyJson,
        Transform::Dedupe,
        Transform::Sort,
        Transform::StripEmpty,
        Transform::Redact,
        Transform::CycleCase,
    ];

    pub fn chip(self) -> &'static str {
        match self {
            Transform::Trim => "Trim",
            Transform::OneLine => "1-Line",
            Transform::PrettyJson => "JSON",
            Transform::Dedupe => "Dedupe",
            Transform::Sort => "Sort",
            Transform::StripEmpty => "No Blank",
            Transform::Redact => "Redact",
            Transform::CycleCase => "aA",
        }
    }

    pub fn done_label(self) -> &'static str {
        match self {
            Transform::Trim => "Trimmed whitespace",
            Transform::OneLine => "Joined to 1 line",
            Transform::PrettyJson => "Formatted JSON",
            Transform::Dedupe => "Removed duplicate lines",
            Transform::Sort => "Sorted lines A-Z",
            Transform::StripEmpty => "Removed blank lines",
            Transform::Redact => "Redacted secrets & PII",
            Transform::CycleCase => "Cycled text case",
        }
    }
}

/// Live character, word, and line counts for the text pad footer.
pub fn text_stats(text: &str) -> (usize, usize, usize) {
    let chars = text.chars().count();
    let words = text.split_whitespace().count();
    let lines = if text.is_empty() {
        0
    } else {
        text.lines().count().max(1)
    };
    (chars, words, lines)
}

/// Apply a deterministic, pure-Rust clipboard text transform.
pub fn apply_transform(text: &str, t: Transform) -> std::result::Result<String, String> {
    let norm = to_lf(text);
    match t {
        Transform::Trim => {
            let lines: Vec<&str> = norm.lines().map(str::trim).collect();
            Ok(lines.join("\n").trim().to_string())
        }
        Transform::OneLine => Ok(norm.split_whitespace().collect::<Vec<_>>().join(" ")),
        Transform::PrettyJson => {
            let v: serde_json::Value = serde_json::from_str(norm.trim()).map_err(|_| "Not valid JSON".to_string())?;
            serde_json::to_string_pretty(&v).map_err(|e| e.to_string())
        }
        Transform::Dedupe => {
            let mut seen = std::collections::HashSet::new();
            let mut out = Vec::new();
            for line in norm.lines() {
                if seen.insert(line) {
                    out.push(line);
                }
            }
            Ok(out.join("\n"))
        }
        Transform::Sort => {
            let mut lines: Vec<&str> = norm.lines().filter(|l| !l.trim().is_empty()).collect();
            lines.sort_by_key(|l| l.to_lowercase());
            Ok(lines.join("\n"))
        }
        Transform::StripEmpty => {
            let lines: Vec<&str> = norm.lines().filter(|l| !l.trim().is_empty()).collect();
            Ok(lines.join("\n"))
        }
        Transform::Redact => Ok(redact_text(&norm)),
        Transform::CycleCase => {
            let alpha: Vec<char> = norm.chars().filter(|c| c.is_alphabetic()).collect();
            let upper = alpha.iter().filter(|c| c.is_uppercase()).count();
            let lower = alpha.iter().filter(|c| c.is_lowercase()).count();
            if lower > 0 && upper == 0 {
                Ok(norm.to_uppercase())
            } else if upper > 0 && lower == 0 {
                Ok(to_title_case(&norm))
            } else {
                Ok(norm.to_lowercase())
            }
        }
    }
}

fn to_title_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut cap = true;
    for ch in s.chars() {
        if ch.is_alphabetic() {
            if cap {
                for up in ch.to_uppercase() {
                    out.push(up);
                }
                cap = false;
            } else {
                for lo in ch.to_lowercase() {
                    out.push(lo);
                }
            }
        } else {
            cap = !ch.is_alphanumeric() && ch != '\'';
            out.push(ch);
        }
    }
    out
}

const MASK_REDACTED: &str = "[REDACTED]";

/// Mask passwords, emails, Bearer tokens, JWTs, common API keys, and IPv4 addresses while preserving structure.
fn redact_text(input: &str) -> String {
    let input = &redact_labelled(&redact_logins(input));
    let mut out = String::with_capacity(input.len());
    let mut bearer_next = false;
    for chunk in split_preserving_delims(input) {
        if chunk.is_empty() {
            continue;
        }
        let is_delim = chunk.chars().all(is_token_delim);
        if is_delim {
            if chunk.contains('\n') || chunk.contains('\r') {
                bearer_next = false;
            }
            out.push_str(chunk);
            continue;
        }
        if bearer_next {
            bearer_next = false;
            if chunk.len() >= 8 && !MASK_REDACTED.contains(chunk) {
                out.push_str(MASK_REDACTED);
                continue;
            }
        }
        if chunk.eq_ignore_ascii_case("bearer") {
            bearer_next = true;
            out.push_str(chunk);
            continue;
        }
        let (lead, core, trail) = trim_token_punct(chunk);
        if let Some(mask) = redact_token(core) {
            out.push_str(lead);
            out.push_str(mask);
            out.push_str(trail);
        } else {
            // Links and the like: `http://192.168.1.5/login`, `10.0.0.0/24`.
            for part in chunk.split_inclusive([':', '/', '?', '&']) {
                let (lead, core, trail) = trim_token_punct(part);
                out.push_str(lead);
                out.push_str(redact_token(core).unwrap_or(core));
                out.push_str(trail);
            }
        }
    }
    out
}

/// The name and password in `postgres://name:password@host`.
fn redact_logins(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(at) = rest.find("://") {
        let (before, after) = rest.split_at(at + 3);
        out.push_str(before);
        let host_end = after.find(|c: char| c.is_whitespace() || matches!(c, '/' | '?' | '#' | '"' | '\'')).unwrap_or(after.len());
        rest = after;
        if let Some(login) = after[..host_end].rfind('@') {
            out.push_str(MASK_REDACTED);
            rest = &after[login..];
        }
    }
    out + rest
}

/// What follows `password=`, `"api_key":` and the like, whatever it looks like: up to its closing quote, or
/// up to the next space.
fn redact_labelled(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(at) = rest.find([':', '=']) {
        let (before, after) = rest.split_at(at + 1);
        out.push_str(before);
        rest = after;
        if !names_a_secret(&before[..at]) {
            continue;
        }
        let value = after.trim_start_matches([' ', '\t', ':', '=', '>']);
        out.push_str(&after[..after.len() - value.len()]);
        rest = value;
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\'' | '`'));
        if let Some(q) = quote {
            out.push(q);
            rest = &rest[1..];
        } else if let Some(kind) = ["Bearer ", "Basic "].iter().find(|k| rest.get(..k.len()).is_some_and(|r| r.eq_ignore_ascii_case(k))) {
            out.push_str(&rest[..kind.len()]);
            rest = &rest[kind.len()..];
        }
        let mut escaped = false;
        let end = rest
            .find(|c: char| {
                let ends = c == '\n' || if quote.is_some() { !escaped && Some(c) == quote } else { c.is_whitespace() };
                escaped = c == '\\' && !escaped;
                ends
            })
            .unwrap_or(rest.len());
        let secret = if quote.is_some() { &rest[..end] } else { rest[..end].trim_end_matches([',', ';', ')', '}']) };
        if !secret.is_empty() {
            out.push_str(MASK_REDACTED);
        }
        rest = &rest[secret.len()..];
    }
    out + rest
}

/// Whether text ends in a word like `DB_PASSWORD`, `"client-secret"` or `API key`.
fn names_a_secret(before: &str) -> bool {
    let before = before.trim_end_matches([' ', '\t', '"', '\'', '`']);
    let label = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | ' ');
    let start = before.char_indices().rev().take_while(|(_, c)| label(*c)).last().map_or(before.len(), |(i, _)| i);
    let name: String = before[start..].chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect();
    const NAMES: [&str; 11] = [
        "password", "passwd", "passphrase", "pwd", "secret", "token", "apikey", "accesskey", "secretkey", "privatekey",
        "authorization",
    ];
    NAMES.iter().any(|n| name.ends_with(n)) || before[start..].rsplit([' ', '_', '-', '.']).next().is_some_and(|w| w.eq_ignore_ascii_case("pass"))
}

fn is_token_delim(c: char) -> bool {
    c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ';' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | '=')
}

fn split_preserving_delims(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut prev_delim: Option<bool> = None;
    for (idx, ch) in s.char_indices() {
        let d = is_token_delim(ch);
        if let Some(pd) = prev_delim {
            if pd != d {
                parts.push(&s[start..idx]);
                start = idx;
            }
        }
        prev_delim = Some(d);
    }
    if start < s.len() {
        parts.push(&s[start..]);
    }
    parts
}

fn trim_token_punct(tok: &str) -> (&str, &str, &str) {
    let start = tok.find(|c: char| c.is_ascii_alphanumeric()).unwrap_or(tok.len());
    let end = tok.rfind(|c: char| c.is_ascii_alphanumeric()).map_or(start, |i| i + 1);
    (&tok[..start], &tok[start..end], &tok[end..])
}

fn redact_token(tok: &str) -> Option<&'static str> {
    if tok.len() < 5 {
        return None;
    }
    if looks_like_email(tok) {
        return Some("[EMAIL]");
    }
    if looks_like_jwt(tok) {
        return Some("[JWT]");
    }
    if looks_like_secret(tok) {
        return Some("[SECRET]");
    }
    if looks_like_ipv4(tok) {
        return Some("[IP]");
    }
    None
}

fn looks_like_email(s: &str) -> bool {
    let Some((local, dom)) = s.split_once('@') else { return false };
    !local.is_empty()
        && !dom.is_empty()
        && !dom.contains('@')
        && dom.contains('.')
        && !dom.starts_with('.')
        && !dom.ends_with('.')
        && dom.rsplit('.').next().is_some_and(|tld| tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic()))
}

fn looks_like_jwt(s: &str) -> bool {
    if !s.starts_with("eyJ") || s.len() < 24 {
        return false;
    }
    let mut parts = s.split('.');
    matches!((parts.next(), parts.next(), parts.next(), parts.next()), (Some(a), Some(b), Some(c), None) if a.len() >= 6 && b.len() >= 6 && c.len() >= 6)
}

fn looks_like_secret(s: &str) -> bool {
    const PREFIXES: [&str; 12] = [
        "sk-",
        "sk_live_",
        "sk_test_",
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "github_pat_",
        "AIza",
        "AKIA",
        "xoxb-",
        "xoxp-",
    ];
    s.len() >= 16 && PREFIXES.iter().any(|p| s.starts_with(p))
}

fn looks_like_ipv4(s: &str) -> bool {
    let host = s.split(':').next().unwrap_or(s);
    let mut count = 0;
    for part in host.split('.') {
        if part.is_empty() || part.len() > 3 || part.parse::<u8>().is_err() {
            return false;
        }
        count += 1;
    }
    count == 4
}

fn to_lf(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

fn to_crlf(s: &str) -> String {
    to_lf(s).replace('\n', "\r\n")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PadBtn {
    Pin,
    Mono,
    Close,
    Transform(Transform),
    Undo,
    SaveTxt,
    ToNote,
    Copy,
    Paste,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DragKind {
    None,
    Move { start_cur: (i32, i32), start_win: (i32, i32) },
    Resize { start_cur: (i32, i32), start_w: i32, start_h: i32 },
}

struct PadSession {
    stash_id: Option<u64>,
    before_hwnd: isize,
    pal: Palette,
    link: Link,
    w: i32,
    h: i32,
    topmost: bool,
    mono: bool,
    hover: Option<PadBtn>,
    tracking: bool,
    drag: DragKind,
    hud: Option<String>,
    stats: (usize, usize, usize),
    undo_stack: Vec<String>,
    /// The text as it was last copied, saved or found: closing loses nothing then.
    kept: String,
    /// The message that something would be lost is up, so closing again means it.
    leaving: bool,
    edit_hwnd: HWND,
    font_sans: HFONT,
    font_mono: HFONT,
    edit_bg_brush: HBRUSH,
    edit_bg_rgb: u32,
    edit_fg_rgb: u32,
    rt: ID2D1HwndRenderTarget,
    dwrite: IDWriteFactory,
}

impl Drop for PadSession {
    fn drop(&mut self) {
        unsafe {
            if !self.font_sans.is_invalid() {
                let _ = DeleteObject(self.font_sans.into());
            }
            if !self.font_mono.is_invalid() {
                let _ = DeleteObject(self.font_mono.into());
            }
            if !self.edit_bg_brush.is_invalid() {
                let _ = DeleteObject(self.edit_bg_brush.into());
            }
        }
    }
}

thread_local! {
    static PAD: RefCell<Option<PadSession>> = const { RefCell::new(None) };
}

/// Spawn a floating Liquid Glass Clipboard Text Pad on its own STA thread.
/// Multiple pads can float side-by-side.
pub fn open(stash_id: Option<u64>, initial: String, pal: Palette, link: Link, before_hwnd: isize) {
    let _ = std::thread::Builder::new()
        .name("arklight-text-pad".into())
        .stack_size(2 * 1024 * 1024)
        .spawn(move || {
            let _ = run_pad(stash_id, initial, pal, link, before_hwnd);
        });
}

fn colorref(c: Color) -> u32 {
    let r = (c.r.clamp(0.0, 1.0) * 255.0).round() as u32;
    let g = (c.g.clamp(0.0, 1.0) * 255.0).round() as u32;
    let b = (c.b.clamp(0.0, 1.0) * 255.0).round() as u32;
    r | (g << 8) | (b << 16)
}

fn d2d_rect(r: Rect) -> D2D_RECT_F {
    D2D_RECT_F { left: r.x, top: r.y, right: r.right(), bottom: r.bottom() }
}

fn edit_area(w: f32, h: f32) -> Rect {
    let top = HEADER_H + TOOLBAR_H + 6.0;
    let bot = (h - FOOTER_H - 6.0).max(top + 40.0);
    rect(PAD_X + 6.0, top + 4.0, (w - (PAD_X + 6.0) * 2.0).max(60.0), (bot - top - 8.0).max(40.0))
}

fn edit_well(w: f32, h: f32) -> Rect {
    let top = HEADER_H + TOOLBAR_H + 4.0;
    let bot = (h - FOOTER_H - 4.0).max(top + 44.0);
    rect(PAD_X, top, (w - PAD_X * 2.0).max(72.0), (bot - top).max(44.0))
}

fn grip_rect(w: f32, h: f32) -> Rect {
    rect((w - 18.0).max(0.0), (h - 18.0).max(0.0), 18.0, 18.0)
}

fn layout_buttons(w: f32, h: f32, can_paste: bool) -> Vec<(Rect, PadBtn)> {
    let mut out = Vec::with_capacity(18);
    // Titlebar right controls: Mono, Pin, Close.
    let s = 26.0;
    let y0 = (HEADER_H - s) / 2.0;
    let mut rx = w - PAD_X;
    rx -= s;
    out.push((rect(rx, y0, s, s), PadBtn::Close));
    rx -= s + 4.0;
    out.push((rect(rx, y0, s, s), PadBtn::Pin));
    rx -= 34.0 + 4.0;
    out.push((rect(rx, y0, 34.0, s), PadBtn::Mono));

    // Transform pills along toolbar row.
    let ty = HEADER_H + 5.0;
    let th = 26.0;
    let mut tx = PAD_X;
    for &t in Transform::ALL {
        let cw = match t {
            Transform::Trim => 44.0,
            Transform::OneLine => 52.0,
            Transform::PrettyJson => 46.0,
            Transform::Dedupe => 58.0,
            Transform::Sort => 42.0,
            Transform::StripEmpty => 68.0,
            Transform::Redact => 56.0,
            Transform::CycleCase => 34.0,
        };
        if tx + cw <= w - PAD_X - 48.0 {
            out.push((rect(tx, ty, cw, th), PadBtn::Transform(t)));
            tx += cw + 5.0;
        }
    }
    out.push((rect(w - PAD_X - 46.0, ty, 46.0, th), PadBtn::Undo));

    // Footer right actions: Save .txt, + Note, Copy, Paste Back (if target window exists).
    let fy = h - FOOTER_H + 8.0;
    let fh = 28.0;
    let mut fx = w - PAD_X - 10.0;
    if can_paste {
        let pw = 96.0;
        fx -= pw;
        out.push((rect(fx, fy, pw, fh), PadBtn::Paste));
        fx -= 6.0;
    }
    let copy_w = 62.0;
    fx -= copy_w;
    out.push((rect(fx, fy, copy_w, fh), PadBtn::Copy));
    fx -= 6.0;
    let note_w = 64.0;
    fx -= note_w;
    out.push((rect(fx, fy, note_w, fh), PadBtn::ToNote));
    fx -= 6.0;
    let save_w = 68.0;
    fx -= save_w;
    out.push((rect(fx, fy, save_w, fh), PadBtn::SaveTxt));

    out
}

impl PadSession {
    fn brush(&self, col: Color) -> Option<ID2D1SolidColorBrush> {
        unsafe {
            self.rt
                .CreateSolidColorBrush(&D2D1_COLOR_F { r: col.r, g: col.g, b: col.b, a: col.a }, None)
                .ok()
        }
    }

    fn draw_text(&self, text: &str, r: Rect, style: (f32, i32, Color), icon: bool, align: DWRITE_TEXT_ALIGNMENT) {
        let (size, weight, col) = style;
        let Some(br) = self.brush(col) else { return };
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
            let wide: Vec<u16> = text.encode_utf16().collect();
            self.rt.DrawText(&wide, &fmt, &d2d_rect(r), &br, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
        }
    }

    fn read_text(&self) -> String {
        read_edit_text(self.edit_hwnd)
    }

    fn set_stats_from(&mut self, text: &str) {
        self.stats = text_stats(text);
    }

    fn refresh_stats(&mut self) {
        let t = self.read_text();
        self.stats = text_stats(&t);
    }

    fn set_hud(&mut self, msg: impl Into<String>) {
        self.hud = Some(msg.into());
        self.leaving = false;
    }

    /// For Esc, the cross and Alt+F4. Text that is nowhere else is only thrown away when asked twice.
    fn may_close(&mut self) -> bool {
        let text = self.read_text();
        if self.leaving || text.trim().is_empty() || text == self.kept {
            return true;
        }
        self.set_hud("Not saved · close again to discard");
        self.leaving = true;
        false
    }

    /// Returns `Some(new_text)` to apply via `SetWindowTextW` after dropping the `PAD` borrow.
    fn run_transform(&mut self, t: Transform) -> Option<String> {
        let cur = self.read_text();
        match apply_transform(&cur, t) {
            Ok(next) => {
                if next == cur {
                    self.set_hud("No changes");
                    return None;
                }
                self.undo_stack.push(cur);
                if self.undo_stack.len() > 24 {
                    self.undo_stack.remove(0);
                }
                self.set_stats_from(&next);
                self.set_hud(t.done_label());
                Some(next)
            }
            Err(e) => {
                self.set_hud(e);
                None
            }
        }
    }

    /// Returns `Some(prev_text)` to apply via `SetWindowTextW` after dropping the `PAD` borrow.
    fn undo(&mut self) -> Option<String> {
        if let Some(prev) = self.undo_stack.pop() {
            self.set_stats_from(&prev);
            self.set_hud("Undone");
            Some(prev)
        } else {
            self.set_hud("Nothing to undo");
            None
        }
    }

    /// Returns new `topmost` flag to apply via `SetWindowPos` after dropping the `PAD` borrow.
    fn toggle_pin(&mut self) -> bool {
        self.topmost ^= true;
        self.set_hud(if self.topmost { "Pinned on top" } else { "Unpinned" });
        self.topmost
    }

    /// Returns `(edit_hwnd, new_font)` to apply via `SendMessageW(WM_SETFONT)` after dropping the `PAD` borrow.
    fn toggle_mono(&mut self) -> (HWND, HFONT) {
        self.mono ^= true;
        let font = if self.mono { self.font_mono } else { self.font_sans };
        self.set_hud(if self.mono { "Monospace font" } else { "UI font" });
        (self.edit_hwnd, font)
    }

    fn save_txt(&mut self) {
        let text = self.read_text();
        if text.is_empty() {
            self.set_hud("Nothing to save");
            return;
        }
        let dir = std::env::var_os("USERPROFILE")
            .map(|h| PathBuf::from(h).join("Downloads"))
            .filter(|p| p.is_dir())
            .unwrap_or_else(std::env::temp_dir);
        let st = unsafe { GetLocalTime() };
        let name = format!(
            "Clip {:04}-{:02}-{:02} {:02}{:02}{:02}.txt",
            st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
        );
        let dest = dir.join(&name);
        match smooth_core::store::write_atomic(&dest, text.as_bytes()) {
            Ok(()) => {
                self.kept = text;
                self.set_hud(format!("Saved {name}"));
            }
            Err(_) => self.set_hud("Could not save file"),
        }
    }

    fn save_to_scratchpad(&mut self) {
        let text = self.read_text();
        let trimmed = text.trim();
        if trimmed.is_empty() {
            self.set_hud("Nothing to add");
            return;
        }
        let Some(appdata) = std::env::var_os("APPDATA") else {
            self.set_hud("APPDATA unavailable");
            return;
        };
        let path = PathBuf::from(appdata).join("arklight").join("scratchpad.md");
        let existing = match std::fs::read_to_string(&path) {
            Ok(notes) => notes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            // Writing now would replace notes that are still in there.
            Err(_) => {
                self.set_hud("Could not read Scratchpad");
                return;
            }
        };
        let mut lines: Vec<String> = existing.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).map(ToString::to_string).collect();
        let entry = trimmed.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" · ");
        lines.insert(0, entry);
        let body = format!("{}\n", lines.join("\n"));
        match smooth_core::store::write_atomic(&path, body.as_bytes()) {
            Ok(()) => {
                self.kept = text;
                self.set_hud("Saved to Scratchpad");
            }
            Err(_) => self.set_hud("Scratchpad write failed"),
        }
    }

    /// Returns `true` when the caller should destroy the window (outside the `PAD` borrow!).
    fn finish_copy(&mut self, paste: bool) -> bool {
        let text = self.read_text();
        self.kept.clone_from(&text);
        let paste_to = if paste && self.before_hwnd != 0 { Some(self.before_hwnd) } else { None };
        self.link.send(Msg::TextPadDone {
            stash_id: self.stash_id,
            text,
            paste_to,
        });
        if paste {
            true
        } else {
            self.set_hud("Copied & updated Stash");
            false
        }
    }

    fn paint(&self) {
        let (wf, hf) = (self.w as f32, self.h as f32);
        let c = self.pal;
        let can_paste = self.before_hwnd != 0;
        let buttons = layout_buttons(wf, hf, can_paste);
        unsafe {
            self.rt.BeginDraw();
            let bg = c.solid;
            self.rt.Clear(Some(&D2D1_COLOR_F { r: bg.r, g: bg.g, b: bg.b, a: 1.0 }));

            // Subtle glass rim around window.
            if let Some(rb) = self.brush(c.rim) {
                self.rt.DrawRectangle(&d2d_rect(rect(0.5, 0.5, wf - 1.0, hf - 1.0)), &rb, 1.0, None);
            }

            // Titlebar: accent dot + heading.
            if let Some(ab) = self.brush(c.accent) {
                self.rt.FillEllipse(
                    &D2D1_ELLIPSE { point: Vector2 { X: PAD_X + 6.0, Y: HEADER_H / 2.0 }, radiusX: 4.0, radiusY: 4.0 },
                    &ab,
                );
            }
            let title = if self.stash_id.is_some() { "Clipboard Text Pad" } else { "Floating Text Pad" };
            self.draw_text(title, rect(PAD_X + 18.0, 0.0, 220.0, HEADER_H), (13.0, 600, c.text), false, DWRITE_TEXT_ALIGNMENT_LEADING);

            // Divider below toolbar.
            if let Some(lb) = self.brush(c.line) {
                self.rt.FillRectangle(&d2d_rect(rect(PAD_X, HEADER_H, wf - PAD_X * 2.0, 1.0)), &lb);
            }

            // Rounded editor container well.
            let well = edit_well(wf, hf);
            let well_col = if c.dark { rgb(0x11131A) } else { rgb(0xFFFFFF) };
            let wrr = D2D1_ROUNDED_RECT { rect: d2d_rect(well), radiusX: 11.0, radiusY: 11.0 };
            if let Some(wb) = self.brush(well_col) {
                self.rt.FillRoundedRectangle(&wrr, &wb);
            }
            if let Some(lb) = self.brush(c.line) {
                self.rt.DrawRoundedRectangle(&wrr, &lb, 1.0, None);
            }

            // Buttons across titlebar, transform bar, and footer.
            for (r, btn) in buttons {
                let hot = self.hover == Some(btn);
                let is_primary = btn == PadBtn::Paste || (!can_paste && btn == PadBtn::Copy);
                let active_toggle = (btn == PadBtn::Pin && self.topmost) || (btn == PadBtn::Mono && self.mono);
                let fill = if is_primary {
                    if hot { c.accent.mix(Color::WHITE, 0.14) } else { c.accent }
                } else if btn == PadBtn::Close && hot {
                    c.bad.alpha(0.28)
                } else if active_toggle {
                    c.accent.alpha(0.20)
                } else if hot {
                    c.raised
                } else if matches!(btn, PadBtn::Pin | PadBtn::Mono | PadBtn::Close) {
                    Color::BLACK.alpha(0.0)
                } else {
                    c.card
                };
                if fill.a > 0.01 {
                    let rad = if matches!(btn, PadBtn::Transform(_) | PadBtn::Undo) { 8.0 } else { 9.0 };
                    if let Some(fb) = self.brush(fill) {
                        self.rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: d2d_rect(r), radiusX: rad, radiusY: rad }, &fb);
                    }
                }
                if active_toggle {
                    if let Some(ab) = self.brush(c.accent.alpha(0.55)) {
                        self.rt.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: d2d_rect(r), radiusX: 8.0, radiusY: 8.0 }, &ab, 1.0, None);
                    }
                }
                let fg = if is_primary {
                    c.on_accent
                } else if btn == PadBtn::Close && hot {
                    c.bad
                } else if active_toggle {
                    c.accent
                } else if btn == PadBtn::Undo && self.undo_stack.is_empty() {
                    c.faint
                } else {
                    c.text
                };
                match btn {
                    PadBtn::Pin => self.draw_text(if self.topmost { "\u{E718}" } else { "\u{E77A}" }, r, (12.0, 400, fg), true, DWRITE_TEXT_ALIGNMENT_CENTER),
                    PadBtn::Mono => self.draw_text("<>", r, (11.5, 600, fg), false, DWRITE_TEXT_ALIGNMENT_CENTER),
                    PadBtn::Close => self.draw_text("\u{E711}", r, (11.5, 400, fg), true, DWRITE_TEXT_ALIGNMENT_CENTER),
                    PadBtn::Transform(t) => self.draw_text(t.chip(), r, (11.5, 600, fg), false, DWRITE_TEXT_ALIGNMENT_CENTER),
                    PadBtn::Undo => self.draw_text("Undo", r, (11.5, 600, fg), false, DWRITE_TEXT_ALIGNMENT_CENTER),
                    PadBtn::SaveTxt => self.draw_text("Save .txt", r, (11.5, 600, fg), false, DWRITE_TEXT_ALIGNMENT_CENTER),
                    PadBtn::ToNote => self.draw_text("+ Note", r, (11.5, 600, fg), false, DWRITE_TEXT_ALIGNMENT_CENTER),
                    PadBtn::Copy => self.draw_text("Copy", r, (12.0, 600, fg), false, DWRITE_TEXT_ALIGNMENT_CENTER),
                    PadBtn::Paste => self.draw_text("Paste Back", r, (12.0, 600, fg), false, DWRITE_TEXT_ALIGNMENT_CENTER),
                }
            }

            // Footer left: HUD message or live stats.
            let foot_r = rect(PAD_X, hf - FOOTER_H, (wf - 335.0).max(80.0), FOOTER_H);
            if let Some(ref msg) = self.hud {
                self.draw_text(msg, foot_r, (11.5, 600, c.accent), false, DWRITE_TEXT_ALIGNMENT_LEADING);
            } else {
                let (ch, wd, ln) = self.stats;
                let line = format!("{ch} chars · {wd} words · {ln} {}", if ln == 1 { "line" } else { "lines" });
                self.draw_text(&line, foot_r, (11.5, 400, c.faint), false, DWRITE_TEXT_ALIGNMENT_LEADING);
            }

            // Bottom-right diagonal resize grip.
            if let Some(gb) = self.brush(c.faint) {
                for off in [5.0f32, 9.0, 13.0] {
                    self.rt.DrawLine(
                        Vector2 { X: wf - off, Y: hf - 3.0 },
                        Vector2 { X: wf - 3.0, Y: hf - off },
                        &gb,
                        1.2,
                        None,
                    );
                }
            }

            let _ = self.rt.EndDraw(None, None);
        }
    }
}

fn read_edit_text(edit_hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(edit_hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; len as usize + 1];
        let got = GetWindowTextW(edit_hwnd, &mut buf) as usize;
        to_lf(&String::from_utf16_lossy(&buf[..got]))
    }
}

fn write_edit_text(edit_hwnd: HWND, text: &str) {
    let wide: Vec<u16> = to_crlf(text).encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let _ = SetWindowTextW(edit_hwnd, PCWSTR(wide.as_ptr()));
    }
}

fn schedule_hud_redraw(hwnd: HWND) {
    unsafe {
        let _ = SetTimer(Some(hwnd), TIMER_HUD, 1800, None);
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        let (x, y) = ((l.0 & 0xffff) as i16 as i32, ((l.0 >> 16) & 0xffff) as i16 as i32);
        match msg {
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let _ = BeginPaint(hwnd, &mut ps);
                PAD.with(|cell| {
                    if let Ok(slot) = cell.try_borrow() {
                        if let Some(pad) = slot.as_ref() {
                            pad.paint();
                        }
                    }
                });
                let _ = EndPaint(hwnd, &ps);
                return LRESULT(0);
            }
            WM_CTLCOLOREDIT => {
                let hdc = HDC(w.0 as _);
                let brush = PAD.with(|cell| {
                    let slot = cell.try_borrow().ok()?;
                    let pad = slot.as_ref()?;
                    SetTextColor(hdc, COLORREF(pad.edit_fg_rgb));
                    SetBkColor(hdc, COLORREF(pad.edit_bg_rgb));
                    Some(pad.edit_bg_brush)
                });
                if let Some(b) = brush {
                    return LRESULT(b.0 as isize);
                }
            }
            WM_COMMAND => {
                let id = w.0 & 0xffff;
                let code = ((w.0 >> 16) & 0xffff) as u32;
                if id == EDIT_ID && code == EN_CHANGE {
                    PAD.with(|cell| {
                        if let Ok(mut slot) = cell.try_borrow_mut() {
                            if let Some(pad) = slot.as_mut() {
                                pad.refresh_stats();
                                pad.leaving = false;
                            }
                        }
                    });
                    let _ = InvalidateRect(Some(hwnd), None, false);
                    return LRESULT(0);
                }
            }
            WM_TIMER if w.0 == TIMER_HUD => {
                let _ = KillTimer(Some(hwnd), TIMER_HUD);
                PAD.with(|cell| {
                    if let Ok(mut slot) = cell.try_borrow_mut() {
                        if let Some(pad) = slot.as_mut() {
                            pad.hud = None;
                            pad.leaving = false;
                        }
                    }
                });
                let _ = InvalidateRect(Some(hwnd), None, false);
                return LRESULT(0);
            }
            WM_SETCURSOR => {
                let (cx, cy) = os::util::cursor();
                let mut pt = POINT { x: cx, y: cy };
                let _ = ScreenToClient(hwnd, &mut pt);
                let cur = PAD.with(|cell| {
                    let Ok(slot) = cell.try_borrow() else { return IDC_ARROW };
                    let Some(pad) = slot.as_ref() else { return IDC_ARROW };
                    if edit_area(pad.w as f32, pad.h as f32).contains(pt.x as f32, pt.y as f32) {
                        return IDC_IBEAM;
                    }
                    if pad.hover.is_some() {
                        IDC_HAND
                    } else if grip_rect(pad.w as f32, pad.h as f32).contains(pt.x as f32, pt.y as f32) {
                        IDC_SIZENWSE
                    } else if (pt.y as f32) < HEADER_H {
                        IDC_SIZEALL
                    } else {
                        IDC_ARROW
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
                let mut resize_to: Option<(i32, i32, HWND, Rect)> = None;
                PAD.with(|cell| {
                    let Ok(mut slot) = cell.try_borrow_mut() else { return };
                    let Some(pad) = slot.as_mut() else { return };
                    if !pad.tracking {
                        pad.tracking = true;
                        need_track = true;
                    }
                    match pad.drag {
                        DragKind::None => {
                            let (fx, fy) = (x as f32, y as f32);
                            pad.hover = layout_buttons(pad.w as f32, pad.h as f32, pad.before_hwnd != 0)
                                .into_iter()
                                .find(|(r, _)| r.contains(fx, fy))
                                .map(|(_, b)| b);
                        }
                        DragKind::Move { start_cur, start_win } => {
                            let (cx, cy) = os::util::cursor();
                            move_to = Some((start_win.0 + (cx - start_cur.0), start_win.1 + (cy - start_cur.1)));
                        }
                        DragKind::Resize { start_cur, start_w, start_h } => {
                            let (cx, cy) = os::util::cursor();
                            let nw = (start_w + (cx - start_cur.0)).clamp(MIN_W, 1600);
                            let nh = (start_h + (cy - start_cur.1)).clamp(MIN_H, 1200);
                            if nw != pad.w || nh != pad.h {
                                pad.w = nw;
                                pad.h = nh;
                                let _ = pad.rt.Resize(&D2D_SIZE_U { width: nw as u32, height: nh as u32 });
                                resize_to = Some((nw, nh, pad.edit_hwnd, edit_area(nw as f32, nh as f32)));
                            }
                        }
                    }
                });
                if let Some((nx, ny)) = move_to {
                    let _ = SetWindowPos(hwnd, None, nx, ny, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                }
                if let Some((nw, nh, edit_hwnd, ea)) = resize_to {
                    let _ = SetWindowPos(hwnd, None, 0, 0, nw, nh, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
                    let _ = MoveWindow(edit_hwnd, ea.x.round() as i32, ea.y.round() as i32, ea.w.round() as i32, ea.h.round() as i32, true);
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
                PAD.with(|cell| {
                    if let Ok(mut slot) = cell.try_borrow_mut() {
                        if let Some(pad) = slot.as_mut() {
                            pad.tracking = false;
                            pad.hover = None;
                        }
                    }
                });
                let _ = InvalidateRect(Some(hwnd), None, false);
                return LRESULT(0);
            }
            WM_LBUTTONDOWN => {
                let mut close_now = false;
                let mut ask_close = false;
                let mut set_text: Option<(HWND, String)> = None;
                let mut set_pin: Option<bool> = None;
                let mut set_font: Option<(HWND, HFONT)> = None;
                let mut flash_hud = false;
                let mut capture = false;
                let mut focus_edit: Option<HWND> = None;
                let mut wr = RECT::default();
                let _ = GetWindowRect(hwnd, &mut wr);
                let start_cur = os::util::cursor();
                PAD.with(|cell| {
                    let Ok(mut slot) = cell.try_borrow_mut() else { return };
                    let Some(pad) = slot.as_mut() else { return };
                    let (fx, fy) = (x as f32, y as f32);
                    if let Some((_, btn)) = layout_buttons(pad.w as f32, pad.h as f32, pad.before_hwnd != 0)
                        .into_iter()
                        .find(|(r, _)| r.contains(fx, fy))
                    {
                        match btn {
                            PadBtn::Pin => {
                                set_pin = Some(pad.toggle_pin());
                                flash_hud = true;
                            }
                            PadBtn::Mono => {
                                set_font = Some(pad.toggle_mono());
                                flash_hud = true;
                            }
                            PadBtn::Close => ask_close = true,
                            PadBtn::Transform(t) => {
                                if let Some(next) = pad.run_transform(t) {
                                    set_text = Some((pad.edit_hwnd, next));
                                }
                                flash_hud = true;
                            }
                            PadBtn::Undo => {
                                if let Some(prev) = pad.undo() {
                                    set_text = Some((pad.edit_hwnd, prev));
                                }
                                flash_hud = true;
                            }
                            PadBtn::SaveTxt => {
                                pad.save_txt();
                                flash_hud = true;
                            }
                            PadBtn::ToNote => {
                                pad.save_to_scratchpad();
                                flash_hud = true;
                            }
                            PadBtn::Copy => {
                                close_now = pad.finish_copy(false);
                                flash_hud = !close_now;
                            }
                            PadBtn::Paste => {
                                close_now = pad.finish_copy(true);
                                flash_hud = !close_now;
                            }
                        }
                        return;
                    }
                    if grip_rect(pad.w as f32, pad.h as f32).contains(fx, fy) {
                        pad.drag = DragKind::Resize { start_cur, start_w: pad.w, start_h: pad.h };
                        capture = true;
                    } else if fy < HEADER_H || fy >= pad.h as f32 - FOOTER_H {
                        pad.drag = DragKind::Move { start_cur, start_win: (wr.left, wr.top) };
                        capture = true;
                    } else {
                        focus_edit = Some(pad.edit_hwnd);
                    }
                });
                // Execute all synchronous Win32 side-effects strictly AFTER the PAD borrow is dropped.
                if let Some((eh, txt)) = set_text {
                    write_edit_text(eh, &txt);
                }
                if let Some(topmost) = set_pin {
                    let after = if topmost { HWND_TOPMOST } else { HWND_NOTOPMOST };
                    let _ = SetWindowPos(hwnd, Some(after), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                }
                if let Some((eh, font)) = set_font {
                    SendMessageW(eh, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
                }
                if capture {
                    SetCapture(hwnd);
                }
                if let Some(eh) = focus_edit {
                    let _ = SetFocus(Some(eh));
                }
                if flash_hud {
                    schedule_hud_redraw(hwnd);
                }
                if close_now {
                    let _ = DestroyWindow(hwnd);
                } else if ask_close {
                    SendMessageW(hwnd, WM_CLOSE, None, None);
                }
                return LRESULT(0);
            }
            WM_CLOSE => {
                let may = PAD.with(|cell| cell.try_borrow_mut().ok().and_then(|mut s| s.as_mut().map(PadSession::may_close)).unwrap_or(true));
                if may {
                    let _ = DestroyWindow(hwnd);
                } else {
                    schedule_hud_redraw(hwnd);
                }
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                let _ = ReleaseCapture();
                PAD.with(|cell| {
                    if let Ok(mut slot) = cell.try_borrow_mut() {
                        if let Some(pad) = slot.as_mut() {
                            pad.drag = DragKind::None;
                        }
                    }
                });
                return LRESULT(0);
            }
            WM_DESTROY => {
                PAD.set(None);
                PostQuitMessage(0);
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, w, l)
    }
}

fn create_font(face: PCWSTR, height: i32) -> HFONT {
    unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            FF_DONTCARE.0 as u32,
            face,
        )
    }
}

fn run_pad(stash_id: Option<u64>, initial: String, pal: Palette, link: Link, before_hwnd: isize) -> Result<()> {
    let hinst: HINSTANCE = unsafe { GetModuleHandleW(None)? }.into();
    PAD_CLASS_ONCE.call_once(|| unsafe {
        let wc = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        RegisterClassW(&wc);
    });

    // Center on the monitor under the cursor.
    let (cx, cy) = os::util::cursor();
    let (mx, my, mw, mh) = os::util::monitors()
        .into_iter()
        .find(|m| cx >= m.x && cx < m.x + m.w && cy >= m.y && cy < m.y + m.h)
        .map_or((0, 0, 1920, 1080), |m| (m.x, m.y, m.w, m.h));
    let sx = mx + (mw - INIT_W) / 2;
    let sy = my + (mh - INIT_H) / 2;

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            CLASS_NAME,
            w!("Arklight Text Pad"),
            WS_POPUP | WS_CLIPCHILDREN,
            sx,
            sy,
            INIT_W,
            INIT_H,
            None,
            None,
            Some(hinst),
            None,
        )?
    };

    unsafe {
        let pref = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &pref as *const _ as _,
            size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );
        let dark_val: BOOL = pal.dark.into();
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark_val as *const _ as _,
            size_of::<BOOL>() as u32,
        );

        let ea = edit_area(INIT_W as f32, INIT_H as f32);
        let edit_style = WINDOW_STYLE(
            WS_CHILD.0
                | WS_VISIBLE.0
                | WS_VSCROLL.0
                | ES_MULTILINE as u32
                | ES_AUTOVSCROLL as u32
                | ES_WANTRETURN as u32,
        );
        let edit_hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            w!(""),
            edit_style,
            ea.x.round() as i32,
            ea.y.round() as i32,
            ea.w.round() as i32,
            ea.h.round() as i32,
            Some(hwnd),
            Some(HMENU(EDIT_ID as _)),
            Some(hinst),
            None,
        )?;

        let font_sans = create_font(w!("Segoe UI Variable Text"), -15);
        let font_mono = create_font(w!("Cascadia Mono"), -14);
        SendMessageW(edit_hwnd, WM_SETFONT, Some(WPARAM(font_sans.0 as usize)), Some(LPARAM(1)));

        let wide_init: Vec<u16> = to_crlf(&initial).encode_utf16().chain(std::iter::once(0)).collect();
        let _ = SetWindowTextW(edit_hwnd, PCWSTR(wide_init.as_ptr()));
        // What comes from the clipboard history is still in there. What was typed in the launcher is only here.
        let kept = if stash_id.is_some() { read_edit_text(edit_hwnd) } else { String::new() };
        // Allow editing large clipboard texts up to 2 MB.
        SendMessageW(edit_hwnd, 0x00C5 /* EM_SETLIMITTEXT */, Some(WPARAM(2 * 1024 * 1024)), Some(LPARAM(0)));

        let well_col = if pal.dark { rgb(0x11131A) } else { rgb(0xFFFFFF) };
        let edit_bg_rgb = colorref(well_col);
        let edit_fg_rgb = colorref(pal.text);
        let edit_bg_brush = CreateSolidBrush(COLORREF(edit_bg_rgb));

        let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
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
            pixelSize: D2D_SIZE_U { width: INIT_W as u32, height: INIT_H as u32 },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        let rt = factory.CreateHwndRenderTarget(&rt_props, &hwnd_props)?;
        let stats = text_stats(&initial);

        PAD.set(Some(PadSession {
            stash_id,
            before_hwnd,
            pal,
            link,
            w: INIT_W,
            h: INIT_H,
            topmost: true,
            mono: false,
            hover: None,
            tracking: false,
            drag: DragKind::None,
            hud: Some("Ctrl+Enter Paste Back · Ctrl+Shift+C Copy · Esc Close".into()),
            stats,
            undo_stack: Vec::new(),
            kept,
            leaving: false,
            edit_hwnd,
            font_sans,
            font_mono,
            edit_bg_brush,
            edit_bg_rgb,
            edit_fg_rgb,
            rt,
            dwrite,
        }));

        let _ = SetTimer(Some(hwnd), TIMER_HUD, 2600, None);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(edit_hwnd));
        let _ = InvalidateRect(Some(hwnd), None, false);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.message == WM_KEYDOWN {
                let vk = VIRTUAL_KEY(msg.wParam.0 as u16);
                let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
                let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                match vk {
                    VK_ESCAPE => {
                        SendMessageW(hwnd, WM_CLOSE, None, None);
                        continue;
                    }
                    VK_A if ctrl => {
                        SendMessageW(edit_hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                        continue;
                    }
                    VK_RETURN if ctrl => {
                        let close_now = PAD.with(|cell| {
                            cell.try_borrow_mut()
                                .ok()
                                .and_then(|mut s| s.as_mut().map(|pad| pad.finish_copy(pad.before_hwnd != 0)))
                                .unwrap_or(false)
                        });
                        if close_now {
                            let _ = DestroyWindow(hwnd);
                        } else {
                            schedule_hud_redraw(hwnd);
                        }
                        continue;
                    }
                    VK_C if ctrl && shift => {
                        PAD.with(|cell| {
                            if let Ok(mut s) = cell.try_borrow_mut() {
                                if let Some(pad) = s.as_mut() {
                                    let _ = pad.finish_copy(false);
                                }
                            }
                        });
                        schedule_hud_redraw(hwnd);
                        continue;
                    }
                    VK_S if ctrl => {
                        PAD.with(|cell| {
                            if let Ok(mut s) = cell.try_borrow_mut() {
                                if let Some(pad) = s.as_mut() {
                                    pad.save_txt();
                                }
                            }
                        });
                        schedule_hud_redraw(hwnd);
                        continue;
                    }
                    _ => {}
                }
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transforms_work_and_validate_json() {
        assert_eq!(apply_transform("  hello  \r\n  world \n", Transform::Trim).unwrap(), "hello\nworld");
        assert_eq!(apply_transform("one\n  two\t\tthree", Transform::OneLine).unwrap(), "one two three");
        assert_eq!(apply_transform("b\na\nb\nc\na", Transform::Dedupe).unwrap(), "b\na\nc");
        assert_eq!(apply_transform("cherry\nApple\n\nbanana", Transform::Sort).unwrap(), "Apple\nbanana\ncherry");
        assert_eq!(apply_transform("a\n\n  \nb\n", Transform::StripEmpty).unwrap(), "a\nb");
        let pretty = apply_transform(r#"{"b":2,"a":1}"#, Transform::PrettyJson).unwrap();
        assert!(pretty.contains('\n') && pretty.contains("\"a\": 1"));
        assert!(apply_transform("not json", Transform::PrettyJson).is_err());
    }

    #[test]
    fn redact_masks_emails_keys_jwts_bearer_and_ips() {
        let src = "Contact alice@example.com from 192.168.1.42 using Bearer superSecretToken12345 or sk-proj-1234567890abcdef and eyJhbGciOi.eyJzdWIiOi.signature123";
        let out = apply_transform(src, Transform::Redact).unwrap();
        assert!(out.contains("[EMAIL]"), "{out}");
        assert!(out.contains("[IP]"), "{out}");
        assert!(out.contains("Bearer [REDACTED]"), "{out}");
        assert!(out.contains("[SECRET]"), "{out}");
        assert!(out.contains("[JWT]"), "{out}");
        assert!(!out.contains("alice@example.com") && !out.contains("192.168.1.42") && !out.contains("sk-proj-"));
    }

    #[test]
    fn redact_masks_labelled_secrets_logins_and_addresses_in_links() {
        let redact = |s: &str| apply_transform(s, Transform::Redact).unwrap();
        for (src, want) in [
            ("password=hunter2", "password=[REDACTED]"),
            ("Password: hunter2, user: bob", "Password: [REDACTED], user: bob"),
            ("my API key: abc123", "my API key: [REDACTED]"),
            ("export DB_PASSWORD='two words' # x", "export DB_PASSWORD='[REDACTED]' # x"),
            (r#"{"api_key":"a\"b c","n":1}"#, r#"{"api_key":"[REDACTED]","n":1}"#),
            ("api_key:sk-1234567890abcdef", "api_key:[REDACTED]"),
            ("client_secret => a:b=c", "client_secret => [REDACTED]"),
            ("Authorization: Bearer abc/def+ghi==", "Authorization: Bearer [REDACTED]"),
            ("authorization: Basic dXNlcjpwYXNz", "authorization: Basic [REDACTED]"),
            ("postgres://bob:p@ss@db.local:5432/app", "postgres://[REDACTED]@db.local:5432/app"),
            ("https://example.com/?token=abc.def", "https://example.com/?token=[REDACTED]"),
            ("http://192.168.1.5/login", "http://[IP]/login"),
            ("10.0.0.0/24 and 10.0.0.7:80", "[IP]/24 and [IP]"),
            ("mailto:bob@example.com", "[EMAIL]"),
        ] {
            assert_eq!(redact(src), want);
            assert_eq!(redact(want), want, "a second go changes nothing");
        }
        for plain in ["max_tokens: 100", "bypass: on", "password:\nnext line", "see https://example.com/a?b=c", "at 10:30, 1.2.3 = ok", "Zażółć: gęślą"] {
            assert_eq!(redact(plain), plain);
        }
    }

    #[test]
    #[ignore = "opens real windows"]
    fn closing_asks_before_text_is_lost() {
        let wait = |ms| std::thread::sleep(std::time::Duration::from_millis(ms));
        let pad = |stash_id: Option<u64>, text: &str| {
            let (link, _rx) = Link::new(0);
            let (pal, text) = (Palette::new(true, rgb(0x7aa2f7), 0.62), text.to_string());
            let thread = std::thread::spawn(move || run_pad(stash_id, text, pal, link, 0).unwrap());
            // It is shown once it is ready.
            for _ in 0..500 {
                match unsafe { FindWindowW(CLASS_NAME, None) } {
                    Ok(h) if unsafe { IsWindowVisible(h) }.as_bool() => return (h.0 as isize, thread),
                    _ => wait(10),
                }
            }
            panic!("no pad");
        };
        let there = |h: isize| unsafe { IsWindow(Some(HWND(h as _))).as_bool() };
        let gone = |h: isize| (0..300).any(|_| !there(h) || { wait(10); false });
        let edit = |h: isize| unsafe { GetDlgItem(Some(HWND(h as _)), EDIT_ID as i32) }.unwrap();
        let close = |h: isize| unsafe { SendMessageW(HWND(h as _), WM_CLOSE, None, None) };
        let esc = |h: isize| {
            unsafe { PostMessageW(Some(edit(h)), WM_KEYDOWN, WPARAM(VK_ESCAPE.0 as usize), LPARAM(0)) }.unwrap();
            wait(300);
        };
        let cross = |h: isize| {
            let (r, _) = layout_buttons(INIT_W as f32, INIT_H as f32, false).into_iter().find(|(_, b)| *b == PadBtn::Close).unwrap();
            let at = (r.x as isize + 5) | ((r.y as isize + 5) << 16);
            unsafe { SendMessageW(HWND(h as _), WM_LBUTTONDOWN, None, Some(LPARAM(at))) };
        };

        // Typed in the launcher: it is nowhere else. The second go only counts while the message is up.
        let (h, thread) = pad(None, "only here");
        esc(h);
        assert!(there(h), "Esc must ask first");
        wait(2200);
        cross(h);
        assert!(there(h), "the message was gone, so the cross must ask again");
        cross(h);
        assert!(gone(h), "asked twice, so it closes");
        thread.join().unwrap();

        // From the clipboard history: nothing to lose until it is changed.
        let (h, thread) = pad(Some(1), "from\nhistory");
        close(h);
        assert!(gone(h), "nothing would be lost");
        thread.join().unwrap();
        let (h, thread) = pad(Some(1), "from\nhistory");
        write_edit_text(edit(h), "changed");
        esc(h);
        assert!(there(h), "the change would be lost");
        unsafe { SendMessageW(edit(h), WM_CHAR, Some(WPARAM('x' as usize)), None) };
        esc(h);
        assert!(there(h), "typing on takes the first go back");
        esc(h);
        assert!(gone(h));
        thread.join().unwrap();

        let (h, thread) = pad(None, "");
        esc(h);
        assert!(gone(h), "an empty pad just closes");
        thread.join().unwrap();
    }

    #[test]
    fn cycle_case_cycles_cleanly() {
        let up = apply_transform("hello world", Transform::CycleCase).unwrap();
        assert_eq!(up, "HELLO WORLD");
        let title = apply_transform(&up, Transform::CycleCase).unwrap();
        assert_eq!(title, "Hello World");
        let low = apply_transform(&title, Transform::CycleCase).unwrap();
        assert_eq!(low, "hello world");
    }

    #[test]
    fn text_stats_counts_accurately() {
        assert_eq!(text_stats(""), (0, 0, 0));
        assert_eq!(text_stats("hello world\nsecond line"), (23, 4, 2));
    }
}
