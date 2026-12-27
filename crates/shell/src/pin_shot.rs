//! Borderless, always-on-top Liquid Glass floating pinned screenshot window.
//!
//! Each pinned screenshot runs on its own lightweight STA thread so multiple reference
//! screenshots can float side-by-side. Features:
//! - Drag anywhere to move; drag bottom-right grip to resize while keeping aspect ratio.
//! - Mouse wheel adjusts translucency (`25%`–`100%`) with a brief HUD pill.
//! - Hover reveals sleek floating actions: Copy (`C` / double-click), OCR (`T`), Save (`S`), Close (`Esc` / right-click).

use crate::jobs::{Link, Msg};
use smooth_core::color::{rgb, Color, Palette};
use smooth_core::{rect, Rect};
use smooth_platform as os;
use smooth_platform::clipboard::Clip;
use smooth_platform::image::Pixels;
use std::cell::RefCell;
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
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_numerics::Vector2;

static PIN_CLASS_ONCE: Once = Once::new();
const CLASS_NAME: PCWSTR = w!("ArklightPinShot");
const TIMER_HUD: usize = 1;
const MIN_SIDE: i32 = 80;
const WM_MOUSELEAVE: u32 = 0x02A3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PinBtn {
    Copy,
    Ocr,
    Save,
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DragKind {
    None,
    Move { start_cur: (i32, i32), start_win: (i32, i32) },
    Resize { start_cur: (i32, i32), start_w: i32, start_h: i32 },
}

struct PinSession {
    pixels: Pixels,
    aspect: f32,
    pal: Palette,
    link: Link,
    w: i32,
    h: i32,
    opacity: f32,
    hovered: bool,
    tracking: bool,
    hover_btn: Option<PinBtn>,
    drag: DragKind,
    hud: Option<String>,
    rt: ID2D1HwndRenderTarget,
    dwrite: IDWriteFactory,
    bmp: ID2D1Bitmap,
}

thread_local! {
    static PIN: RefCell<Option<PinSession>> = const { RefCell::new(None) };
}

/// Spawn a borderless always-on-top pinned screenshot window at `screen_rect` `(x, y, w, h)`.
pub fn open(pixels: Pixels, screen_rect: (i32, i32, i32, i32), pal: Palette, link: Link) {
    if pixels.w < 4 || pixels.h < 4 {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("arklight-pin".into())
        .stack_size(2 * 1024 * 1024)
        .spawn(move || {
            let _ = run_pin(pixels, screen_rect, pal, link);
        });
}

fn btn_spots(w: f32) -> [(Rect, PinBtn); 4] {
    let s = 26.0;
    let gap = 4.0;
    let pad = 8.0;
    let right = w - pad;
    [
        (rect(right - s * 4.0 - gap * 3.0, pad, s, s), PinBtn::Copy),
        (rect(right - s * 3.0 - gap * 2.0, pad, s, s), PinBtn::Ocr),
        (rect(right - s * 2.0 - gap, pad, s, s), PinBtn::Save),
        (rect(right - s, pad, s, s), PinBtn::Close),
    ]
}

fn grip_rect(w: f32, h: f32) -> Rect {
    rect((w - 20.0).max(0.0), (h - 20.0).max(0.0), 20.0, 20.0)
}

impl PinSession {
    fn brush(&self, col: Color) -> Option<ID2D1SolidColorBrush> {
        unsafe {
            self.rt
                .CreateSolidColorBrush(&D2D1_COLOR_F { r: col.r, g: col.g, b: col.b, a: col.a }, None)
                .ok()
        }
    }

    fn draw_text(&self, text: &str, r: Rect, size: f32, weight: i32, col: Color, icon: bool) {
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
            let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let wide: Vec<u16> = text.encode_utf16().collect();
            self.rt.DrawText(&wide, &fmt, &d2d_rect(r), &br, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
        }
    }

    fn flash_hud(&mut self, hwnd: HWND, text: impl Into<String>) {
        self.hud = Some(text.into());
        unsafe {
            let _ = SetTimer(Some(hwnd), TIMER_HUD, 1100, None);
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }

    fn copy_image(&mut self, hwnd: HWND) {
        let tmp = std::env::temp_dir().join(format!("arklight-pin-{}.png", std::process::id()));
        if os::image::save_png(&tmp, &self.pixels).is_ok() {
            if let Ok(bytes) = std::fs::read(&tmp) {
                os::clipboard::write(0, &Clip::Png(bytes));
                self.flash_hud(hwnd, "Copied");
            }
            let _ = std::fs::remove_file(&tmp);
        }
    }

    fn save_image(&mut self, hwnd: HWND) {
        if let Some(p) = crate::snip::save_to_screenshots(&self.pixels) {
            let name = p.file_name().map_or_else(|| "Saved".into(), |n| format!("Saved {}", n.to_string_lossy()));
            self.flash_hud(hwnd, name);
        } else {
            self.flash_hud(hwnd, "Save failed");
        }
    }

    fn run_ocr(&mut self, hwnd: HWND) {
        let pixels = self.pixels.clone();
        let link = self.link.clone();
        self.flash_hud(hwnd, "Extracting text…");
        let _ = std::thread::Builder::new().name("arklight-pin-ocr".into()).spawn(move || {
            let res = os::ocr::recognize(&pixels);
            if let Ok(ref text) = res {
                os::clipboard::write(0, &Clip::Text(text.clone()));
            }
            link.send(Msg::OcrDone(res));
        });
    }

    fn paint(&self) {
        let (wf, hf) = (self.w as f32, self.h as f32);
        unsafe {
            self.rt.BeginDraw();
            let full = rect(0.0, 0.0, wf, hf);
            self.rt.DrawBitmap(&self.bmp, Some(&d2d_rect(full)), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);

            // Subtle crisp border so bright/dark screenshots separate cleanly from windows below.
            let rim_col = if self.hovered { self.pal.accent.alpha(0.85) } else { Color::WHITE.alpha(0.24) };
            if let Some(rb) = self.brush(rim_col) {
                self.rt.DrawRectangle(&d2d_rect(full.inset(0.5, 0.5)), &rb, if self.hovered { 2.0 } else { 1.0 }, None);
            }

            if self.hovered && wf >= 145.0 {
                let spots = btn_spots(wf);
                let pill = rect(spots[0].0.x - 4.0, spots[0].0.y - 4.0, spots[3].0.right() - spots[0].0.x + 8.0, 34.0);
                let rr = D2D1_ROUNDED_RECT { rect: d2d_rect(pill), radiusX: 17.0, radiusY: 17.0 };
                if let Some(bg) = self.brush(rgb(0x11131A).alpha(0.80)) {
                    self.rt.FillRoundedRectangle(&rr, &bg);
                }
                if let Some(rim) = self.brush(Color::WHITE.alpha(0.18)) {
                    self.rt.DrawRoundedRectangle(&rr, &rim, 1.0, None);
                }
                for (r, btn) in spots {
                    let hot = self.hover_btn == Some(btn);
                    if hot {
                        let fill = if btn == PinBtn::Close { self.pal.bad.alpha(0.32) } else { Color::WHITE.alpha(0.18) };
                        if let Some(hb) = self.brush(fill) {
                            self.rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT { rect: d2d_rect(r), radiusX: r.h / 2.0, radiusY: r.h / 2.0 },
                                &hb,
                            );
                        }
                    }
                    let glyph = match btn {
                        PinBtn::Copy => "\u{E8C8}",
                        PinBtn::Ocr => "\u{E8C1}",
                        PinBtn::Save => "\u{E74E}",
                        PinBtn::Close => "\u{E711}",
                    };
                    let fg = if hot && btn == PinBtn::Close { self.pal.bad } else { Color::WHITE };
                    self.draw_text(glyph, r, 12.0, 400, fg, true);
                }

                // Bottom-right diagonal resize grip indicator.
                if let Some(gb) = self.brush(Color::WHITE.alpha(0.75)) {
                    for off in [5.0f32, 10.0, 15.0] {
                        self.rt.DrawLine(
                            Vector2 { X: wf - off, Y: hf - 3.0 },
                            Vector2 { X: wf - 3.0, Y: hf - off },
                            &gb,
                            1.4,
                            None,
                        );
                    }
                }
            }

            if let Some(ref msg) = self.hud {
                let pw = (msg.len() as f32 * 7.2 + 24.0).min(wf - 16.0).max(64.0);
                let ph = 26.0;
                let pr = rect((wf - pw) / 2.0, (hf - ph - 12.0).max(8.0), pw, ph);
                let rr = D2D1_ROUNDED_RECT { rect: d2d_rect(pr), radiusX: ph / 2.0, radiusY: ph / 2.0 };
                if let Some(bg) = self.brush(rgb(0x11131A).alpha(0.84)) {
                    self.rt.FillRoundedRectangle(&rr, &bg);
                }
                if let Some(rim) = self.brush(Color::WHITE.alpha(0.18)) {
                    self.rt.DrawRoundedRectangle(&rr, &rim, 1.0, None);
                }
                self.draw_text(msg, pr, 11.5, 600, Color::WHITE, false);
            }

            let _ = self.rt.EndDraw(None, None);
        }
    }
}

fn d2d_rect(r: Rect) -> D2D_RECT_F {
    D2D_RECT_F { left: r.x, top: r.y, right: r.right(), bottom: r.bottom() }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        let (x, y) = ((l.0 & 0xffff) as i16 as i32, ((l.0 >> 16) & 0xffff) as i16 as i32);
        match msg {
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let _ = BeginPaint(hwnd, &mut ps);
                PIN.with_borrow(|s| {
                    if let Some(pin) = s.as_ref() {
                        pin.paint();
                    }
                });
                let _ = EndPaint(hwnd, &ps);
                return LRESULT(0);
            }
            WM_TIMER if w.0 == TIMER_HUD => {
                let _ = KillTimer(Some(hwnd), TIMER_HUD);
                PIN.with_borrow_mut(|s| {
                    if let Some(pin) = s.as_mut() {
                        pin.hud = None;
                    }
                });
                let _ = InvalidateRect(Some(hwnd), None, false);
                return LRESULT(0);
            }
            WM_SETCURSOR => {
                let cur = PIN.with_borrow(|s| {
                    let Some(pin) = s.as_ref() else { return IDC_ARROW };
                    if pin.hover_btn.is_some() {
                        IDC_HAND
                    } else if grip_rect(pin.w as f32, pin.h as f32).contains(x as f32, y as f32) {
                        IDC_SIZENWSE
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
                let mut resize_to: Option<(i32, i32)> = None;
                let mut cur_to: Option<PCWSTR> = None;
                PIN.with(|cell| {
                    let Ok(mut slot) = cell.try_borrow_mut() else { return };
                    let Some(pin) = slot.as_mut() else { return };
                    if !pin.tracking {
                        pin.tracking = true;
                        need_track = true;
                    }
                    pin.hovered = true;
                    match pin.drag {
                        DragKind::None => {
                            let (fx, fy) = (x as f32, y as f32);
                            pin.hover_btn = if pin.w >= 145 {
                                btn_spots(pin.w as f32).into_iter().find(|(r, _)| r.contains(fx, fy)).map(|(_, b)| b)
                            } else {
                                None
                            };
                            cur_to = Some(if pin.hover_btn.is_some() {
                                IDC_HAND
                            } else if grip_rect(pin.w as f32, pin.h as f32).contains(fx, fy) {
                                IDC_SIZENWSE
                            } else {
                                IDC_SIZEALL
                            });
                        }
                        DragKind::Move { start_cur, start_win } => {
                            let (cx, cy) = os::util::cursor();
                            move_to = Some((start_win.0 + (cx - start_cur.0), start_win.1 + (cy - start_cur.1)));
                        }
                        DragKind::Resize { start_cur, start_w, start_h } => {
                            let (cx, cy) = os::util::cursor();
                            let dw = cx - start_cur.0;
                            let dh = cy - start_cur.1;
                            let nw = if dw.abs() >= dh.abs() {
                                (start_w + dw).clamp(MIN_SIDE, 3840)
                            } else {
                                (((start_h + dh).clamp(MIN_SIDE, 2160) as f32) * pin.aspect).round() as i32
                            };
                            let nw = nw.clamp(MIN_SIDE, 3840);
                            let nh = ((nw as f32) / pin.aspect).round().clamp(MIN_SIDE as f32, 2160.0) as i32;
                            if nw != pin.w || nh != pin.h {
                                pin.w = nw;
                                pin.h = nh;
                                let _ = pin.rt.Resize(&D2D_SIZE_U { width: nw as u32, height: nh as u32 });
                                resize_to = Some((nw, nh));
                            }
                        }
                    }
                });
                if let Some(cur) = cur_to {
                    if let Ok(c) = LoadCursorW(None, cur) {
                        SetCursor(Some(c));
                    }
                }
                if let Some((nx, ny)) = move_to {
                    let _ = SetWindowPos(hwnd, None, nx, ny, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                }
                if let Some((nw, nh)) = resize_to {
                    let _ = SetWindowPos(hwnd, None, 0, 0, nw, nh, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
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
                PIN.with_borrow_mut(|s| {
                    if let Some(pin) = s.as_mut() {
                        pin.hovered = false;
                        pin.tracking = false;
                        pin.hover_btn = None;
                    }
                });
                let _ = InvalidateRect(Some(hwnd), None, false);
                return LRESULT(0);
            }
            WM_MOUSEWHEEL => {
                let delta = (w.0 >> 16) as i16;
                PIN.with_borrow_mut(|s| {
                    if let Some(pin) = s.as_mut() {
                        pin.opacity = (pin.opacity + if delta > 0 { 0.1 } else { -0.1 }).clamp(0.25, 1.0);
                        let alpha = (pin.opacity * 255.0).round() as u8;
                        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA);
                        let pct = (pin.opacity * 100.0).round() as u32;
                        pin.flash_hud(hwnd, format!("{pct}%"));
                    }
                });
                return LRESULT(0);
            }
            WM_LBUTTONDOWN => {
                let mut close_now = false;
                PIN.with_borrow_mut(|s| {
                    let Some(pin) = s.as_mut() else { return };
                    let (fx, fy) = (x as f32, y as f32);
                    if pin.w >= 145 {
                        if let Some((_, btn)) = btn_spots(pin.w as f32).into_iter().find(|(r, _)| r.contains(fx, fy)) {
                            match btn {
                                PinBtn::Copy => pin.copy_image(hwnd),
                                PinBtn::Ocr => pin.run_ocr(hwnd),
                                PinBtn::Save => pin.save_image(hwnd),
                                PinBtn::Close => close_now = true,
                            }
                            return;
                        }
                    }
                    let start_cur = os::util::cursor();
                    if grip_rect(pin.w as f32, pin.h as f32).contains(fx, fy) {
                        pin.drag = DragKind::Resize { start_cur, start_w: pin.w, start_h: pin.h };
                    } else {
                        let mut wr = RECT::default();
                        let _ = GetWindowRect(hwnd, &mut wr);
                        pin.drag = DragKind::Move { start_cur, start_win: (wr.left, wr.top) };
                    }
                    SetCapture(hwnd);
                });
                if close_now {
                    let _ = DestroyWindow(hwnd);
                }
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                let _ = ReleaseCapture();
                PIN.with_borrow_mut(|s| {
                    if let Some(pin) = s.as_mut() {
                        pin.drag = DragKind::None;
                    }
                });
                return LRESULT(0);
            }
            WM_LBUTTONDBLCLK => {
                PIN.with_borrow_mut(|s| {
                    if let Some(pin) = s.as_mut() {
                        pin.copy_image(hwnd);
                    }
                });
                return LRESULT(0);
            }
            WM_RBUTTONUP => {
                let _ = DestroyWindow(hwnd);
                return LRESULT(0);
            }
            WM_KEYDOWN => {
                match VIRTUAL_KEY(w.0 as u16) {
                    VK_ESCAPE => {
                        let _ = DestroyWindow(hwnd);
                    }
                    VK_C => {
                        PIN.with_borrow_mut(|s| {
                            if let Some(pin) = s.as_mut() {
                                pin.copy_image(hwnd);
                            }
                        });
                    }
                    VK_T => {
                        PIN.with_borrow_mut(|s| {
                            if let Some(pin) = s.as_mut() {
                                pin.run_ocr(hwnd);
                            }
                        });
                    }
                    VK_S => {
                        PIN.with_borrow_mut(|s| {
                            if let Some(pin) = s.as_mut() {
                                pin.save_image(hwnd);
                            }
                        });
                    }
                    _ => {}
                }
                return LRESULT(0);
            }
            WM_DESTROY => {
                PIN.set(None);
                PostQuitMessage(0);
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, w, l)
    }
}

fn run_pin(pixels: Pixels, (sx, sy, sw, _sh): (i32, i32, i32, i32), pal: Palette, link: Link) -> Result<()> {
    let hinst: HINSTANCE = unsafe { GetModuleHandleW(None)? }.into();
    PIN_CLASS_ONCE.call_once(|| unsafe {
        let wc = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst,
            hCursor: LoadCursorW(None, IDC_SIZEALL).unwrap_or_default(),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        RegisterClassW(&wc);
    });

    let aspect = (pixels.w.max(1) as f32 / pixels.h.max(1) as f32).clamp(0.1, 10.0);
    let w = sw.clamp(MIN_SIDE, 2400);
    let h = ((w as f32 / aspect).round() as i32).clamp(MIN_SIDE, 1600);

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            CLASS_NAME,
            w!("Arklight Pinned Shot"),
            WS_POPUP,
            sx,
            sy,
            w,
            h,
            None,
            None,
            Some(hinst),
            None,
        )?
    };

    unsafe {
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
        let pref = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &pref as *const _ as _, size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32);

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
            pixelSize: D2D_SIZE_U { width: w as u32, height: h as u32 },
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
        let bmp = rt.CreateBitmap(
            D2D_SIZE_U { width: pixels.w, height: pixels.h },
            Some(pixels.bgra.as_ptr() as _),
            pixels.w * 4,
            &bp,
        )?;

        PIN.set(Some(PinSession {
            pixels,
            aspect,
            pal,
            link,
            w,
            h,
            opacity: 1.0,
            hovered: false,
            tracking: false,
            hover_btn: None,
            drag: DragKind::None,
            hud: Some("Pinned · Scroll opacity · Drag corner to resize".into()),
            rt,
            dwrite,
            bmp,
        }));
        let _ = SetTimer(Some(hwnd), TIMER_HUD, 2200, None);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = InvalidateRect(Some(hwnd), None, false);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}
