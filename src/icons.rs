//! Real icons from the Windows shell: app icons, file-type icons, folder icons.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use gpui::{App, Global, RenderImage, WeakEntity};
use image::{Frame, RgbaImage};
use windows::Win32::{
    Foundation::{HWND, SIZE},
    Graphics::Gdi::{
        BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, GetObjectW,
        ReleaseDC,
    },
    System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx},
    UI::{
        Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY, SIIGBF_RESIZETOFIT},
        WindowsAndMessaging::GetWindowThreadProcessId,
    },
};
use windows::core::HSTRING;

use crate::{Target, arke};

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
        if bgra.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
            bgra.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[3] = 255);
        }
        // gpui's RenderImage holds BGRA bytes, which is what GetDIBits gave us.
        let img = RgbaImage::from_raw(w as u32, h as u32, bgra)?;
        Some(Arc::new(RenderImage::new(vec![Frame::new(img)])))
    }
}

/// The program file behind a window, for its icon.
pub fn window_exe(hwnd: isize) -> Option<String> {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(HWND(hwnd as _), Some(&mut pid)) };
    smooth_platform::util::process_path(pid)
}

/// Icons loaded so far, by shell parsing name, and the names already tried.
#[derive(Default)]
pub(crate) struct IconCache {
    pub(crate) loaded: HashMap<String, Arc<RenderImage>>,
    pub(crate) tried: HashSet<String>,
}
impl Global for IconCache {}

pub(crate) const ICON_PX: i32 = 48;

/// What to ask the shell for a row's icon, if it has a real one.
pub(crate) fn icon_key(target: &Target) -> Option<String> {
    match target {
        Target::App(id) => Some(format!(r"shell:AppsFolder\{id}")),
        Target::Open(path) | Target::Folder(path) => Some(path.display().to_string()),
        Target::ArkeLocation(arke::ArkeLocation::Folder(path)) => Some(path.display().to_string()),
        Target::ArkeLocation(arke::ArkeLocation::Archive { path, .. }) => Some(path.display().to_string()),
        Target::Window(_, exe) if !exe.is_empty() => Some(exe.clone()),
        Target::Process(p) => p.exe_path.as_ref().map(|e| e.display().to_string()),
        Target::Game(g) => g
            .icon
            .as_ref()
            .filter(|icon| icon.extension().is_some_and(|e| e == "exe"))
            .map(|icon| icon.display().to_string()),
        Target::StashItem(item) => match &item.kind {
            smooth_shell::StashKind::Image(path) => Some(format!("thumb:{path}")),
            smooth_shell::StashKind::Files(files) => files.first().cloned(),
            _ => None,
        },
        Target::SuiteApp { exe: Some(p), .. } => Some(p.display().to_string()),
        _ => None,
    }
}

/// Load icons in the background and redraw `view` as they arrive.
pub(crate) fn load_icons<V: 'static>(keys: Vec<String>, view: WeakEntity<V>, cx: &mut App) {
    if keys.is_empty() {
        return;
    }
    cx.global_mut::<IconCache>().tried.extend(keys.iter().cloned());
    cx.spawn(async move |cx| {
        for chunk in keys.chunks(24) {
            let chunk = chunk.to_vec();
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    chunk
                        .into_iter()
                        .filter_map(|k| {
                            let image = match k.strip_prefix("thumb:") {
                                Some(path) => thumbnail(path, 320),
                                None => load(&k, ICON_PX),
                            };
                            Some((k, image?))
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            cx.update(|cx| {
                cx.global_mut::<IconCache>().loaded.extend(loaded);
                let _ = view.update(cx, |_, cx| cx.notify());
            });
        }
    })
    .detach();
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
