//! The Raycast basics: calculator, open windows, system commands, snippets, web search.

use std::path::PathBuf;

use windows::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    Graphics::Dwm::{
        DWMWA_CLOAKED, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmGetWindowAttribute, DwmSetWindowAttribute,
    },
    System::{Power::SetSuspendState, Shutdown::LockWorkStation, Threading::{AttachThreadInput, GetCurrentThreadId}},
    UI::{
        Shell::SHEmptyRecycleBinW,
        WindowsAndMessaging::{
            BringWindowToTop, EnumWindows, GW_OWNER, GetForegroundWindow, GWL_EXSTYLE, GetWindow, GetWindowLongW, GetWindowTextW,
            GetWindowThreadProcessId, IsIconic, IsWindowVisible, SW_RESTORE, SetForegroundWindow,
            ShowWindow, WS_EX_TOOLWINDOW, FindWindowW, GWL_STYLE, PostMessageW, SetWindowLongW, WM_KEYDOWN, WM_KEYUP, WS_SYSMENU,
        },
    },
};
use windows::core::{BOOL, PCWSTR};

/// `12*7.5` → `90`. None unless the query is arithmetic, so plain numbers and words stay searches.
pub fn calc(query: &str) -> Option<String> {
    let q = query.trim();
    let has_op = q.chars().any(|c| "+-*/^%(".contains(c));
    if !has_op || !q.chars().any(|c| c.is_ascii_digit()) || q.starts_with('-') && q[1..].parse::<f64>().is_ok() {
        return None;
    }
    let v = fasteval::ez_eval(q, &mut fasteval::EmptyNamespace).ok()?;
    if !v.is_finite() {
        return None;
    }
    // Round away float noise (0.1+0.2) and drop a trailing ".0".
    let s = format!("{:.10}", v);
    Some(s.trim_end_matches('0').trim_end_matches('.').to_string())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum System {
    Lock,
    Sleep,
    Restart,
    ShutDown,
    SignOut,
    EmptyRecycleBin,
    PlayPause,
    NextTrack,
    PrevTrack,
}

impl System {
    pub const ALL: [(System, &'static str); 9] = [
        (System::Lock, "Lock screen"),
        (System::Sleep, "Sleep"),
        (System::Restart, "Restart"),
        (System::ShutDown, "Shut down"),
        (System::SignOut, "Sign out"),
        (System::EmptyRecycleBin, "Empty Recycle Bin"),
        // Media keys: Spotify answers them even when it is in the background.
        (System::PlayPause, "Spotify: Play/pause"),
        (System::NextTrack, "Spotify: Next track"),
        (System::PrevTrack, "Spotify: Previous track"),
    ];

    /// Restart, shut down and sign out close everything, so they take a second Enter.
    /// Emptying the bin gets Windows' own confirmation dialog.
    pub fn needs_confirm(self) -> bool {
        matches!(self, System::Restart | System::ShutDown | System::SignOut)
    }

    pub fn run(self) {
        let shutdown = |args: &[&str]| {
            let _ = std::process::Command::new("shutdown.exe").args(args).spawn();
        };
        unsafe {
            match self {
                System::Lock => {
                    let _ = LockWorkStation();
                }
                System::Sleep => {
                    let _ = SetSuspendState(false, false, false);
                }
                System::Restart => shutdown(&["/r", "/t", "0"]),
                System::ShutDown => shutdown(&["/s", "/t", "0"]),
                System::SignOut => shutdown(&["/l"]),
                System::PlayPause => media_key(VK_MEDIA_PLAY_PAUSE),
                System::NextTrack => media_key(VK_MEDIA_NEXT_TRACK),
                System::PrevTrack => media_key(VK_MEDIA_PREV_TRACK),
                System::EmptyRecycleBin => {
                    let _ = SHEmptyRecycleBinW(None, PCWSTR::null(), 0);
                }
            }
        }
    }
}

/// Top-level windows a person would switch to, front to back: visible, titled, not owned, not tool
/// windows, not cloaked (hidden Store apps), and not Arklight's own.
fn media_key(vk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{KEYEVENTF_KEYUP, KEYBD_EVENT_FLAGS, keybd_event};
    // Arklight's own window is still in front when Enter runs this, and it swallows media keys:
    // press the key once the window has closed and focus is back on the app behind it.
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(250));
        unsafe {
            keybd_event(vk.0 as u8, 0, KEYBD_EVENT_FLAGS(0), 0);
            keybd_event(vk.0 as u8, 0, KEYEVENTF_KEYUP, 0);
        }
    });
}

pub fn open_windows() -> Vec<(isize, String)> {
    unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let list = unsafe { &mut *(lparam.0 as *mut Vec<(isize, String)>) };
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() || !GetWindow(hwnd, GW_OWNER).unwrap_or_default().is_invalid() {
                return true.into();
            }
            if GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0 {
                return true.into();
            }
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut cloaked as *mut _ as _, 4);
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if cloaked != 0 || pid == std::process::id() {
                return true.into();
            }
            let mut buf = [0u16; 512];
            let len = GetWindowTextW(hwnd, &mut buf) as usize;
            let title = String::from_utf16_lossy(&buf[..len]);
            if !title.trim().is_empty() && title != "Program Manager" {
                list.push((hwnd.0 as isize, title));
            }
        }
        true.into()
    }
    let mut list = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut list as *mut _ as isize));
    }
    list
}

/// Windows 11 rounded corners for Arklight's own windows.
pub fn round_corners() {
    unsafe extern "system" fn each(hwnd: HWND, _: LPARAM) -> BOOL {
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == std::process::id() {
                let pref = DWMWCP_ROUND;
                let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &pref as *const _ as _, 4);
                // No window menu: Alt+Space on the launcher must never open Move/Size/Minimize/Close.
                let style = GetWindowLongW(hwnd, GWL_STYLE);
                SetWindowLongW(hwnd, GWL_STYLE, style & !(WS_SYSMENU.0 as i32));
            }
        }
        true.into()
    }
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(0));
    }
}

/// If a window menu (Restore/Move/Size/Minimize…) pops up just after Alt+Space, close it.
/// Windows sometimes lets Alt+Space through to the app behind as well as to the hotkey.
pub fn close_stray_window_menu() {
    std::thread::spawn(|| unsafe {
        for _ in 0..10 {
            std::thread::sleep(std::time::Duration::from_millis(40));
            if let Ok(menu) = FindWindowW(windows::core::w!("#32768"), None) {
                if IsWindowVisible(menu).as_bool() {
                    let _ = PostMessageW(Some(menu), WM_KEYDOWN, WPARAM(VK_ESCAPE.0 as usize), LPARAM(0));
                    let _ = PostMessageW(Some(menu), WM_KEYUP, WPARAM(VK_ESCAPE.0 as usize), LPARAM(0));
                    return;
                }
            }
        }
    });
}

pub fn focus_window(hwnd: isize) {
    let hwnd = HWND(hwnd as _);
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        if SetForegroundWindow(hwnd).as_bool() {
            return;
        }
        // Windows refuses when we aren't the foreground app: borrow the foreground thread's input
        // queue for a moment, which is the usual way switchers get around that lock.
        let fg_thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
        let me = GetCurrentThreadId();
        let _ = AttachThreadInput(me, fg_thread, true);
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
        let _ = AttachThreadInput(me, fg_thread, false);
    }
}

fn snippets_file() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join(r"arklight\snippets.json"))
}

/// `name → text` pairs from %APPDATA%\arklight\snippets.json, created with an example on first use.
pub fn snippets() -> Vec<(String, String)> {
    let Some(path) = snippets_file() else { return Vec::new() };
    if !path.exists() {
        let _ = std::fs::create_dir_all(path.parent().unwrap());
        let _ = std::fs::write(&path, "{\n  \"shrug\": \"¯\\\\_(ツ)_/¯\",\n  \"sig\": \"Best,\\nMe\"\n}\n");
    }
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    match serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&text) {
        Ok(map) => map.into_iter().filter_map(|(k, v)| Some((k, v.as_str()?.to_string()))).collect(),
        Err(_) => Vec::new(),
    }
}

pub fn snippets_path() -> Option<PathBuf> {
    snippets_file()
}

/// Text faces: (face, words to find it by).
pub const TEXTMOJI: &[(&str, &str)] = &[
    (r"¯\_(ツ)_/¯", "shrug whatever idk"),
    ("(╯°□°)╯︵ ┻━┻", "table flip angry rage"),
    ("┬─┬ノ( º _ ºノ)", "put table back calm"),
    ("( ͡° ͜ʖ ͡°)", "lenny face smirk"),
    ("ಠ_ಠ", "look of disapproval stare"),
    ("(ಥ﹏ಥ)", "crying sad tears"),
    ("(◕‿◕)", "happy smile cute"),
    ("ʕ•ᴥ•ʔ", "bear cute"),
    ("(づ｡◕‿‿◕｡)づ", "hug cuddle"),
    ("(ง'̀-'́)ง", "fight me fists"),
    ("ᕦ(ò_óˇ)ᕤ", "flex strong muscles"),
    ("(☞ﾟヮﾟ)☞", "point finger guns"),
    ("( •_•)>⌐■-■", "sunglasses deal with it cool"),
    ("(⌐■_■)", "cool sunglasses"),
    ("(¬‿¬)", "smug sly"),
    ("(￣ω￣)", "content pleased"),
    ("(ﾉ◕ヮ◕)ﾉ*:･ﾟ✧", "sparkles magic excited yay"),
    ("ヽ(´▽`)/", "yay happy cheer"),
    ("\\(^o^)/", "yay cheer celebrate"),
    ("(•_•)", "neutral blank stare"),
    ("(°ロ°)", "shocked surprised"),
    ("(⊙_⊙)", "shocked stare wide eyes"),
    ("(╥_╥)", "crying sad"),
    ("(；一_一)", "annoyed unimpressed"),
    ("(¬_¬)", "suspicious side eye"),
    ("(=^･ω･^=)", "cat"),
    ("ฅ^•ﻌ•^ฅ", "cat paws"),
    ("(◠‿◠✿)", "flower cute happy"),
    ("♥‿♥", "love heart eyes"),
    ("(っ˘ڡ˘ς)", "yummy food delicious"),
    ("(｡•́︿•̀｡)", "sad pout"),
    ("(´・_・`)", "awkward unsure"),
    ("(>_<)", "frustrated ugh"),
    ("(^_^;)", "nervous sweat"),
    ("(￣▽￣)ノ", "wave hi hello bye"),
    ("(^_^)b", "thumbs up good"),
    ("ᕕ( ᐛ )ᕗ", "happy walk strut"),
    ("(ノ°益°)ノ", "rage angry"),
    ("༼ つ ◕_◕ ༽つ", "give gimme take my energy"),
    ("(☉_☉)", "wide eyes shocked"),
    ("( ˘ ³˘)♥", "kiss love"),
    ("(￢з￢)", "kiss smug"),
    ("(-_-)zzz", "sleep sleepy tired"),
    ("¯\\(°_o)/¯", "confused shrug"),
    ("(ʘ‿ʘ)", "creepy smile"),
    ("ლ(ಠ益ಠლ)", "why angry"),
    ("(ㆆ _ ㆆ)", "annoyed suspicious"),
    ("→_→", "side eye look"),
];

/// Every emoji as (emoji, name, its GitHub shortcodes), in Unicode's order.
pub fn emoji() -> impl Iterator<Item = (&'static str, &'static str, Vec<&'static str>)> {
    emojis::iter().map(|e| (e.as_str(), e.name(), e.shortcodes().collect()))
}

/// Paste the clipboard into the app behind Arklight, once Arklight's window has closed.
pub fn paste() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{KEYEVENTF_KEYUP, KEYBD_EVENT_FLAGS, VK_CONTROL, VK_V, keybd_event};
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_millis(250));
        unsafe {
            keybd_event(VK_CONTROL.0 as u8, 0, KEYBD_EVENT_FLAGS(0), 0);
            keybd_event(VK_V.0 as u8, 0, KEYBD_EVENT_FLAGS(0), 0);
            keybd_event(VK_V.0 as u8, 0, KEYEVENTF_KEYUP, 0);
            keybd_event(VK_CONTROL.0 as u8, 0, KEYEVENTF_KEYUP, 0);
        }
    });
}

pub fn google_url(query: &str) -> String {
    format!("https://www.google.com/search?q={}", percent_encode(query))
}

/// Query-string encoding: spaces as +, everything outside the unreserved set as %XX.
pub fn percent_encode(query: &str) -> String {
    let mut q = String::new();
    for b in query.trim().bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => q.push(b as char),
            b' ' => q.push('+'),
            _ => q.push_str(&format!("%{b:02X}")),
        }
    }
    q
}

/// Hits nobody searches for: app caches, build output, package stores and Windows itself.
pub fn is_noise(path: &str) -> bool {
    let p = path.to_lowercase();
    const NOISE: [&str; 18] = [
        r"\appdata\", r"\programdata\", r"\node_modules\", r"\target\", r"\.git\", r"\windows\",
        r"\$recycle.bin", r"\.cargo\", r"\.rustup\", r"\.bun\", r"\.cache\", r"\cache\",
        r"\site-packages\", r"\windowsapps\", r"\__pycache__\", r"\.npm\", r"\msys64\", r"\program files",
    ];
    // Dot folders (.cursor, .lmstudio, .install4j…) are tool data, not your files.
    NOISE.iter().any(|n| p.contains(n)) || p.contains(r"\.")
}

#[cfg(test)]
mod tests {
    #[test]
    fn screenshots_come_newest_first_with_thumbnails() {
        let shots = super::screenshots();
        let time = |p: &std::path::PathBuf| p.metadata().unwrap().modified().unwrap();
        assert!(shots.windows(2).all(|w| time(&w[0]) >= time(&w[1])));
        if let Some(first) = shots.first() {
            assert!(crate::icons::thumbnail(&first.display().to_string(), 320).is_some());
        }
    }

    /// Replaces whatever is on the clipboard, so it only runs when asked.
    #[test]
    #[ignore]
    fn copies_a_screenshot_as_bitmap_and_png() {
        use windows::Win32::System::{DataExchange::{IsClipboardFormatAvailable, RegisterClipboardFormatW}, Ole::CF_DIB};
        let first = super::screenshots().into_iter().next().expect("a screenshot");
        assert!(super::copy_image(&first).is_some());
        unsafe {
            assert!(IsClipboardFormatAvailable(CF_DIB.0 as u32).is_ok());
            assert!(IsClipboardFormatAvailable(RegisterClipboardFormatW(windows::core::w!("PNG"))).is_ok());
        }
    }

    use super::*;

    #[test]
    fn calc_handles_math_and_ignores_words() {
        assert_eq!(calc("12*7.5").as_deref(), Some("90"));
        assert_eq!(calc("7/2").as_deref(), Some("3.5"));
        assert_eq!(calc("0.1+0.2").as_deref(), Some("0.3"));
        assert_eq!(calc("2^10").as_deref(), Some("1024"));
        assert_eq!(calc("spotify"), None);
        assert_eq!(calc("42"), None);
        assert_eq!(calc("-5"), None);
        assert_eq!(calc("1/0"), None);
    }

    #[test]
    fn noise_filter_keeps_real_files() {
        assert!(is_noise(r"C:\Users\me\AppData\Local\Packages\Spotify\LocalCache"));
        assert!(is_noise(r"C:\Users\me\arklight\target\debug\arklight.exe"));
        assert!(!is_noise(r"C:\Users\me\arklight"));
        assert!(!is_noise(r"C:\Users\me\Documents\report.pdf"));
        assert!(is_noise(r"C:\Users\me\.cursor\extensions\x.pyi"));
        assert!(is_noise(r"C:\msys64\usr\share\man"));
    }

    #[test]
    fn google_url_encodes() {
        assert_eq!(google_url("c++ & rust"), "https://www.google.com/search?q=c%2B%2B+%26+rust");
    }
}

/// Pictures in the user's Screenshots folder, newest first.
pub fn screenshots() -> Vec<PathBuf> {
    use windows::Win32::{System::Com::CoTaskMemFree, UI::Shell::{FOLDERID_Screenshots, KF_FLAG_DEFAULT, SHGetKnownFolderPath}};
    let dir = unsafe {
        SHGetKnownFolderPath(&FOLDERID_Screenshots, KF_FLAG_DEFAULT, None).ok().map(|p| {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as _));
            PathBuf::from(s)
        })
    };
    let Some(Ok(entries)) = dir.map(std::fs::read_dir) else { return Vec::new() };
    let mut shots: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter(|e| {
            let ext = e.path().extension().map(|x| x.to_ascii_lowercase());
            ext.is_some_and(|x| x == "png" || x == "jpg" || x == "jpeg")
        })
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    shots.sort_by(|a, b| b.0.cmp(&a.0));
    shots.into_iter().map(|(_, p)| p).collect()
}

/// Put a picture on the clipboard as a bitmap (Paint, Word, games) and as PNG (browsers, Discord).
pub fn copy_image(path: &std::path::Path) -> Option<()> {
    use windows::Win32::{
        Foundation::HANDLE,
        Graphics::Gdi::{BI_RGB, BITMAPINFOHEADER},
        System::{
            DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData},
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
            Ole::CF_DIB,
        },
    };
    let bytes = std::fs::read(path).ok()?;
    let rgba = image::load_from_memory(&bytes).ok()?.to_rgba8();
    let png = if path.extension().is_some_and(|x| x.eq_ignore_ascii_case("png")) {
        bytes
    } else {
        let mut out = Vec::new();
        rgba.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).ok()?;
        out
    };
    let (w, h) = rgba.dimensions();
    let header = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w as i32,
        biHeight: h as i32, // bottom-up rows: the layout every app reads
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        biSizeImage: w * h * 4,
        ..Default::default()
    };
    let mut dib = Vec::with_capacity(size_of::<BITMAPINFOHEADER>() + (w * h * 4) as usize);
    dib.extend_from_slice(unsafe { std::slice::from_raw_parts(&header as *const _ as *const u8, size_of::<BITMAPINFOHEADER>()) });
    for row in rgba.rows().rev() {
        for p in row {
            dib.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
    }
    unsafe {
        let global = |data: &[u8]| -> Option<HANDLE> {
            let mem = GlobalAlloc(GMEM_MOVEABLE, data.len()).ok()?;
            let ptr = GlobalLock(mem);
            std::ptr::copy_nonoverlapping(data.as_ptr(), ptr as *mut u8, data.len());
            let _ = GlobalUnlock(mem);
            Some(HANDLE(mem.0))
        };
        OpenClipboard(None).ok()?;
        let _ = EmptyClipboard();
        let png_format = RegisterClipboardFormatW(windows::core::w!("PNG"));
        let ok = global(&dib).is_some_and(|m| SetClipboardData(CF_DIB.0 as u32, Some(m)).is_ok())
            & global(&png).is_some_and(|m| SetClipboardData(png_format, Some(m)).is_ok());
        let _ = CloseClipboard();
        ok.then_some(())
    }
}

/// One Arklight at a time. The first copy gets a "show" signal to watch (Some), and a later launch
/// (the desktop shortcut, say) fires that signal so the running copy opens the launcher, and gets None.
pub fn single_instance() -> Option<isize> {
    use windows::Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError},
        System::Threading::{CreateEventW, SetEvent},
    };
    unsafe {
        let event = CreateEventW(None, false, false, windows::core::w!("Local\\ArklightShow")).ok()?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // Windows lets only the program you just started take focus: pass that on to the running copy.
            let _ = windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(windows::Win32::UI::WindowsAndMessaging::ASFW_ANY);
            let _ = SetEvent(event);
            return None;
        }
        Some(event.0 as isize)
    }
}

/// Whether another launch asked this copy to show itself since the last check.
pub fn show_requested(event: isize) -> bool {
    use windows::Win32::{Foundation::{HANDLE, WAIT_OBJECT_0}, System::Threading::WaitForSingleObject};
    unsafe { WaitForSingleObject(HANDLE(event as _), 0) == WAIT_OBJECT_0 }
}
