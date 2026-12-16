//! Real icons from the Windows shell: app icons, file-type icons, folder icons.

use std::sync::Arc;

use gpui::RenderImage;
use image::{Frame, RgbaImage};
use windows::Win32::{
    Foundation::{HWND, SIZE},
    Graphics::Gdi::{
        BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, GetObjectW,
        ReleaseDC,
    },
    System::{
        Com::{COINIT_APARTMENTTHREADED, CoInitializeEx},
        Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW},
    },
    UI::{
        Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY, SIIGBF_RESIZETOFIT},
        WindowsAndMessaging::GetWindowThreadProcessId,
    },
};
use windows::core::{HSTRING, PWSTR};

/// The icon Windows shows for `parsing_name`: a path, or `shell:AppsFolder\<app id>`.
/// Blocking (a few ms, more on a cold disk): call off the UI thread.
pub fn load(parsing_name: &str, px: i32) -> Option<Arc<RenderImage>> {
    shell_image(parsing_name, px, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK)
}

/// A picture's thumbnail from Windows' thumbnail cache, fitted inside `px` × `px`.
pub fn thumbnail(path: &str, px: i32) -> Option<Arc<RenderImage>> {
    shell_image(path, px, SIIGBF_RESIZETOFIT)
}

fn shell_image(parsing_name: &str, px: i32, flags: SIIGBF) -> Option<Arc<RenderImage>> {
    unsafe {
        // Once per thread; later calls just return S_FALSE.
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let factory: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(parsing_name), None).ok()?;
        let hbmp = factory.GetImage(SIZE { cx: px, cy: px }, flags).ok()?;

        let mut bm = BITMAP::default();
        GetObjectW(hbmp.into(), size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as _));
        let (w, h) = (bm.bmWidth, bm.bmHeight);
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down rows
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bgra = vec![0u8; (w.max(0) * h.max(0) * 4) as usize];
        let dc = GetDC(None);
        let lines = GetDIBits(dc, hbmp, 0, h as u32, Some(bgra.as_mut_ptr() as _), &mut info, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        let _ = DeleteObject(hbmp.into());
        if lines == 0 || bgra.is_empty() {
            return None;
        }
        // Old-style icons come without alpha: treat them as opaque instead of invisible.
        if bgra.chunks_exact(4).all(|p| p[3] == 0) {
            bgra.chunks_exact_mut(4).for_each(|p| p[3] = 255);
        }
        // gpui's RenderImage holds BGRA bytes, which is what GetDIBits gave us.
        let img = RgbaImage::from_raw(w as u32, h as u32, bgra)?;
        Some(Arc::new(RenderImage::new(vec![Frame::new(img)])))
    }
}

/// The program file behind a window, for its icon.
pub fn window_exe(hwnd: isize) -> Option<String> {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(HWND(hwnd as _), Some(&mut pid));
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).ok()?;
        let _ = windows::Win32::Foundation::CloseHandle(process);
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn loads_icons_for_files_folders_and_apps() {
        let windir = std::env::var("WINDIR").unwrap();
        assert!(super::load(&format!(r"{windir}\notepad.exe"), 32).is_some());
        assert!(super::load(&windir, 32).is_some());
        assert!(super::load(r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App", 32).is_some());
        assert!(super::load(r"C:\definitely\not\here.txt", 32).is_none());
    }
}
