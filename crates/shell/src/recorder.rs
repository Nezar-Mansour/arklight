//! Region MP4 & Animated GIF Screen Recorder (`Win+Shift+R` or Snipper Record button).
//!
//! Captures any selected desktop region cleanly:
//! - Shows a click-through, capture-excluded (`WDA_EXCLUDEFROMCAPTURE`) 3px region border.
//! - Live `● 00:08 · MP4/GIF` status with Pause & Stop controls inside the Dynamic Island Pill.
//! - Auto-uses `ffmpeg` (`CREATE_NO_WINDOW`) for crisp 24 FPS H.264 MP4 when installed,
//!   or pure-Rust animated GIF encoding (`gif` crate) with zero external dependencies!
//! - Saves to `Pictures\Screenshots`, copies the file to the clipboard, and flies it into the Pill.

use crate::jobs::{Link, Msg};
use smooth_platform as os;
use smooth_platform::clipboard::Clip;
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering::SeqCst};
use std::sync::Once;
use std::time::{Duration, Instant};
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
static ACTIVE: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);
static PAUSED: AtomicBool = AtomicBool::new(false);
static FRAME_HWND: AtomicIsize = AtomicIsize::new(0);
static FRAME_CLASS_ONCE: Once = Once::new();
const FRAME_CLASS: PCWSTR = w!("ArklightRecFrame");
const BORDER: i32 = 3;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Format {
    #[default]
    Auto,
    Gif,
    Mp4,
}

/// Live recording telemetry shown inside Arklight's Dynamic Island Pill.
#[derive(Clone, Debug, PartialEq)]
pub struct RecordingInfo {
    pub started: Instant,
    pub paused_secs: u64,
    pub paused_at: Option<Instant>,
    pub format: &'static str,
    pub w: u32,
    pub h: u32,
}

impl RecordingInfo {
    pub fn elapsed_secs(&self) -> u64 {
        let now = self.paused_at.unwrap_or_else(Instant::now);
        now.saturating_duration_since(self.started).as_secs().saturating_sub(self.paused_secs)
    }

    pub fn is_paused(&self) -> bool {
        self.paused_at.is_some()
    }
}

pub fn is_recording() -> bool {
    ACTIVE.load(SeqCst)
}

pub fn stop() {
    STOP.store(true, SeqCst);
}

pub fn toggle_pause() -> bool {
    let was = PAUSED.fetch_xor(true, SeqCst);
    let now_paused = !was;
    let h = FRAME_HWND.load(SeqCst);
    if h != 0 {
        unsafe {
            let _ = InvalidateRect(Some(HWND(h as _)), None, true);
        }
    }
    now_paused
}

/// Locate `ffmpeg.exe` on `PATH` or WinGet Links without spawning any subprocess.
pub fn find_ffmpeg() -> Option<PathBuf> {
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let cand = dir.join("ffmpeg.exe");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let winget = PathBuf::from(local).join(r"Microsoft\WinGet\Links\ffmpeg.exe");
        if winget.is_file() {
            return Some(winget);
        }
    }
    None
}

/// Start recording `screen_rect` `(x, y, w, h)` in desktop screen pixels.
pub fn start(screen_rect: (i32, i32, i32, i32), link: Link, format: Format) {
    if ACTIVE.swap(true, SeqCst) {
        return;
    }
    STOP.store(false, SeqCst);
    PAUSED.store(false, SeqCst);

    let (rx, ry, raw_w, raw_h) = screen_rect;
    // H.264 yuv420p requires even dimensions.
    let w = (raw_w.max(32) & !1).max(32) as u32;
    let h = (raw_h.max(32) & !1).max(32) as u32;

    let ffmpeg = match format {
        Format::Gif => None,
        Format::Mp4 | Format::Auto => find_ffmpeg(),
    };
    let use_mp4 = ffmpeg.is_some();
    let fmt_label = if use_mp4 { "MP4" } else { "GIF" };

    // Spawn the capture-excluded hollow frame around the region.
    spawn_frame_overlay(rx, ry, w as i32, h as i32);

    let info = RecordingInfo {
        started: Instant::now(),
        paused_secs: 0,
        paused_at: None,
        format: fmt_label,
        w,
        h,
    };
    link.send(Msg::Recording(Some(info)));

    let bg_link = link.clone();
    let spawned = std::thread::Builder::new()
        .name("arklight-recorder".into())
        .stack_size(2 * 1024 * 1024)
        .spawn(move || {
            struct Guard {
                link: Link,
            }
            impl Drop for Guard {
                fn drop(&mut self) {
                    close_frame_overlay();
                    ACTIVE.store(false, SeqCst);
                    PAUSED.store(false, SeqCst);
                    self.link.send(Msg::Recording(None));
                }
            }
            let _guard = Guard { link: bg_link.clone() };

            let res = if let Some(ff) = ffmpeg {
                record_mp4(&ff, rx, ry, w, h)
            } else {
                record_gif(rx, ry, w, h)
            };
            if let Ok(ref path) = res {
                let p_str = path.to_string_lossy().into_owned();
                os::clipboard::write(0, &Clip::Files(vec![p_str.clone()]));
                bg_link.send(Msg::Recorded(Ok(p_str)));
            } else if let Err(e) = res {
                bg_link.send(Msg::Recorded(Err(e)));
            }
        });
    if spawned.is_err() {
        close_frame_overlay();
        ACTIVE.store(false, SeqCst);
        link.send(Msg::Recording(None));
    }
}

fn recording_output_path(ext: &str) -> PathBuf {
    let dir = unsafe {
        SHGetKnownFolderPath(&FOLDERID_Screenshots, KF_FLAG_CREATE, None)
            .ok()
            .map(os::util::take)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    }
    .unwrap_or_else(|| {
        std::env::var_os("USERPROFILE")
            .map(|h| PathBuf::from(h).join("Pictures").join("Screenshots"))
            .unwrap_or_else(std::env::temp_dir)
    });
    let _ = std::fs::create_dir_all(&dir);
    let st = unsafe { GetLocalTime() };
    let stem = format!(
        "Recording {:04}-{:02}-{:02} {:02}{:02}{:02}",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
    );
    dir.join(format!("{stem}.{ext}"))
}

/// Reusable GDI surface for fast, allocation-free region frame capture.
struct Grabber {
    screen_dc: HDC,
    mem_dc: HDC,
    hbm: HBITMAP,
    old: HGDIOBJ,
    bits: *const u8,
    len: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

impl Grabber {
    fn new(x: i32, y: i32, w: u32, h: u32) -> std::result::Result<Self, String> {
        unsafe {
            let screen_dc = GetDC(None);
            let mem_dc = CreateCompatibleDC(Some(screen_dc));
            let bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w as i32,
                    biHeight: -(h as i32), // top-down BGRA
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let hbm = CreateDIBSection(Some(mem_dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0)
                .map_err(|e| format!("Capture setup failed: {e}"))?;
            if bits.is_null() {
                let _ = DeleteObject(hbm.into());
                let _ = DeleteDC(mem_dc);
                ReleaseDC(None, screen_dc);
                return Err("Capture DIB buffer unavailable".into());
            }
            let old = SelectObject(mem_dc, hbm.into());
            Ok(Self {
                screen_dc,
                mem_dc,
                hbm,
                old,
                bits: bits as *const u8,
                len: w as usize * h as usize * 4,
                x,
                y,
                w: w as i32,
                h: h as i32,
            })
        }
    }

    fn grab(&self) -> Option<&[u8]> {
        unsafe {
            if BitBlt(self.mem_dc, 0, 0, self.w, self.h, Some(self.screen_dc), self.x, self.y, SRCCOPY | CAPTUREBLT).is_ok() {
                Some(std::slice::from_raw_parts(self.bits, self.len))
            } else {
                None
            }
        }
    }
}

impl Drop for Grabber {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.mem_dc, self.old);
            let _ = DeleteObject(self.hbm.into());
            let _ = DeleteDC(self.mem_dc);
            ReleaseDC(None, self.screen_dc);
        }
    }
}

fn record_mp4(ffmpeg: &Path, rx: i32, ry: i32, w: u32, h: u32) -> std::result::Result<PathBuf, String> {
    let dest = recording_output_path("mp4");
    let size_arg = format!("{w}x{h}");
    let mut child = Command::new(ffmpeg)
        .args([
            "-y",
            "-f",
            "rawvideo",
            "-pixel_format",
            "bgra",
            "-video_size",
            &size_arg,
            "-framerate",
            "24",
            "-i",
            "-",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-crf",
            "23",
            "-pix_fmt",
            "yuv420p",
            "-movflags",
            "+faststart",
        ])
        .arg(&dest)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("Could not start ffmpeg: {e}"))?;

    let mut stdin = child.stdin.take().ok_or_else(|| "ffmpeg stdin unavailable".to_string())?;
    let grabber = Grabber::new(rx, ry, w, h)?;
    let frame_dt = Duration::from_micros(41_667); // 24 FPS
    let mut frames = 0u64;

    while !STOP.load(SeqCst) {
        let t0 = Instant::now();
        if PAUSED.load(SeqCst) {
            std::thread::sleep(Duration::from_millis(40));
            continue;
        }
        if let Some(bgra) = grabber.grab() {
            if stdin.write_all(bgra).is_err() {
                break;
            }
            frames += 1;
        }
        let elapsed = t0.elapsed();
        if elapsed < frame_dt {
            std::thread::sleep(frame_dt - elapsed);
        }
    }

    drop(stdin);
    let status = child.wait().map_err(|e| format!("ffmpeg wait failed: {e}"))?;
    if frames == 0 || !status.success() || !dest.is_file() {
        let _ = std::fs::remove_file(&dest);
        return Err("MP4 encoding failed".into());
    }
    Ok(dest)
}

/// Downscale BGRA frame into RGBA bytes for smooth, compact animated GIFs.
pub fn bgra_to_gif_rgba(bgra: &[u8], src_w: u32, src_h: u32, max_w: u32) -> (u16, u16, Vec<u8>) {
    let scale = if src_w > max_w && max_w > 0 {
        max_w as f32 / src_w as f32
    } else {
        1.0
    };
    let dst_w = ((src_w as f32 * scale).round() as u32).clamp(1, u16::MAX as u32) as u16;
    let dst_h = ((src_h as f32 * scale).round() as u32).clamp(1, u16::MAX as u32) as u16;
    let mut rgba = vec![255u8; dst_w as usize * dst_h as usize * 4];
    for y in 0..dst_h as usize {
        let sy = ((y as f32 / scale).floor() as usize).min(src_h as usize - 1);
        for x in 0..dst_w as usize {
            let sx = ((x as f32 / scale).floor() as usize).min(src_w as usize - 1);
            let si = (sy * src_w as usize + sx) * 4;
            let di = (y * dst_w as usize + x) * 4;
            rgba[di] = bgra[si + 2];
            rgba[di + 1] = bgra[si + 1];
            rgba[di + 2] = bgra[si];
            rgba[di + 3] = 255;
        }
    }
    (dst_w, dst_h, rgba)
}

fn record_gif(rx: i32, ry: i32, w: u32, h: u32) -> std::result::Result<PathBuf, String> {
    let dest = recording_output_path("gif");
    let grabber = Grabber::new(rx, ry, w, h)?;
    let (gw, gh, _) = bgra_to_gif_rgba(&vec![0u8; w as usize * h as usize * 4], w, h, 960);
    let file = std::fs::File::create(&dest).map_err(|e| format!("Could not create GIF: {e}"))?;
    let mut enc = gif::Encoder::new(file, gw, gh, &[]).map_err(|e| format!("GIF init failed: {e}"))?;
    enc.set_repeat(gif::Repeat::Infinite).map_err(|e| format!("GIF repeat failed: {e}"))?;

    let frame_dt = Duration::from_millis(83); // ~12 FPS
    let mut frames = 0u64;

    while !STOP.load(SeqCst) {
        let t0 = Instant::now();
        if PAUSED.load(SeqCst) {
            std::thread::sleep(Duration::from_millis(40));
            continue;
        }
        if let Some(bgra) = grabber.grab() {
            let (fw, fh, mut rgba) = bgra_to_gif_rgba(bgra, w, h, 960);
            let mut frame = gif::Frame::from_rgba_speed(fw, fh, &mut rgba, 10);
            frame.delay = 8; // 80ms
            if enc.write_frame(&frame).is_err() {
                break;
            }
            frames += 1;
        }
        let elapsed = t0.elapsed();
        if elapsed < frame_dt {
            std::thread::sleep(frame_dt - elapsed);
        }
    }

    drop(enc);
    if frames == 0 || !dest.is_file() {
        let _ = std::fs::remove_file(&dest);
        return Err("No frames recorded".into());
    }
    Ok(dest)
}

fn close_frame_overlay() {
    let h = FRAME_HWND.swap(0, SeqCst);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(h as _)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

unsafe extern "system" fn frame_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                // Crimson when recording, amber when paused (BGR order in COLORREF).
                let col = if PAUSED.load(SeqCst) { COLORREF(0x0024_BFFB) } else { COLORREF(0x0071_71F8) };
                let br = CreateSolidBrush(col);
                FillRect(hdc, &rc, br);
                let _ = DeleteObject(br.into());
                let _ = EndPaint(hwnd, &ps);
                return LRESULT(0);
            }
            WM_CLOSE => {
                let _ = DestroyWindow(hwnd);
                return LRESULT(0);
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, w, l)
    }
}

fn spawn_frame_overlay(rx: i32, ry: i32, rw: i32, rh: i32) {
    let _ = std::thread::Builder::new()
        .name("arklight-rec-frame".into())
        .spawn(move || unsafe {
            let Ok(hmod) = GetModuleHandleW(None) else { return };
            let hinst: HINSTANCE = hmod.into();
            FRAME_CLASS_ONCE.call_once(|| {
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(frame_proc),
                    hInstance: hinst,
                    lpszClassName: FRAME_CLASS,
                    ..Default::default()
                };
                RegisterClassW(&wc);
            });
            let ow = rw + BORDER * 2;
            let oh = rh + BORDER * 2;
            let Ok(hwnd) = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE,
                FRAME_CLASS,
                w!("Arklight Recording Border"),
                WS_POPUP,
                rx - BORDER,
                ry - BORDER,
                ow,
                oh,
                None,
                None,
                Some(hinst),
                None,
            ) else {
                return;
            };
            // Hollow out the capture region so clicks pass through untouched and only the 3px border exists.
            let outer = CreateRectRgn(0, 0, ow, oh);
            let inner = CreateRectRgn(BORDER, BORDER, ow - BORDER, oh - BORDER);
            let _ = CombineRgn(Some(outer), Some(outer), Some(inner), RGN_DIFF);
            let _ = DeleteObject(inner.into());
            SetWindowRgn(hwnd, Some(outer), true);
            // Exclude the border from BitBlt screen capture so recordings stay completely clean.
            let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
            FRAME_HWND.store(hwnd.0 as isize, SeqCst);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            FRAME_HWND.compare_exchange(hwnd.0 as isize, 0, SeqCst, SeqCst).ok();
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bgra_to_gif_rgba_swaps_channels_and_scales_wide_frames() {
        // 4x2 BGRA frame with a known color (B=10, G=20, R=30, A=0)
        let mut bgra = Vec::with_capacity(4 * 2 * 4);
        for _ in 0..8 {
            bgra.extend_from_slice(&[10, 20, 30, 0]);
        }
        let (w, h, rgba) = bgra_to_gif_rgba(&bgra, 4, 2, 2);
        assert_eq!((w, h), (2, 1));
        assert_eq!(&rgba[0..4], &[30, 20, 10, 255]);
    }
}
