//! The icons on the desktop: what is there and where, and hiding Explorer's own.
//!
//! Explorer keeps looking after them: it decides where new ones go and remembers their places.
//! Only its list window is hidden, so a click beside an icon still reaches the desktop itself.
//! As with the taskbar, a file says that the list is ours to give back.
use crate::util::{self, data_dir, take};
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, Ordering::SeqCst};
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemServices::SFGAO_LINK;
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects, INFINITE};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// One icon. The place is the top left corner of its cell, in pixels of the whole desktop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// What the shell calls it: a path, or `::{…}` for things like the Recycle Bin.
    pub id: String,
    pub name: String,
    pub link: bool,
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Icons {
    pub items: Vec<Item>,
    /// How far apart Explorer puts them, and how large it draws them.
    pub cell: (i32, i32),
    pub size: i32,
}

fn note() -> PathBuf {
    data_dir().join("desktop.txt")
}

/// The window in which Explorer lists the icons, and the one around it.
fn list() -> Option<(HWND, HWND)> {
    unsafe {
        let inside = |top: HWND| {
            let view = FindWindowExW(Some(top), None, w!("SHELLDLL_DefView"), None).ok()?;
            Some((FindWindowExW(Some(view), None, w!("SysListView32"), None).ok()?, view))
        };
        if let Some(l) = FindWindowW(w!("Progman"), None).ok().and_then(inside) {
            return Some(l);
        }
        // With some wallpapers the icons move to a window of another kind.
        let mut after = None;
        while let Ok(h) = FindWindowExW(None, after, w!("WorkerW"), None) {
            if let Some(l) = inside(h) {
                return Some(l);
            }
            after = Some(h);
        }
        None
    }
}
/// The window our own must lie on: whatever lies on it is above the wallpaper and below every program.
pub fn ground() -> Option<isize> {
    let (_, view) = list()?;
    Some(util::id(unsafe { GetAncestor(view, GA_ROOT) }))
}

pub fn hidden() -> bool {
    note().exists()
}
/// Hide Explorer's icons. Nothing happens if the note cannot be written: then nobody could give them back.
pub fn hide() {
    let Some((l, _)) = list() else { return };
    unsafe {
        if !hidden() {
            // Somebody who has switched them off does not want them back later.
            let was = if IsWindowVisible(l).as_bool() { "1" } else { "0" };
            if smooth_core::store::write_atomic(&note(), was.as_bytes()).is_err() {
                return;
            }
        }
        // Not waiting: if Explorer hangs, we must not hang with it.
        let _ = ShowWindowAsync(l, SW_HIDE);
    }
}
/// Put them back. Safe to call at any time and from any process.
pub fn restore() {
    let Ok(t) = std::fs::read_to_string(note()) else { return };
    // Without Explorer there is nothing to show, and it starts with its icons in view.
    if let (Some((l, _)), true) = (list(), t.trim() != "0") {
        unsafe {
            let _ = ShowWindowAsync(l, SW_SHOWNA);
        }
    }
    let _ = std::fs::remove_file(note());
}

fn view() -> Result<IFolderView2> {
    unsafe {
        let all: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL)?;
        let mut h = 0;
        let (place, root) = (VARIANT::from(CSIDL_DESKTOP as i32), VARIANT::default());
        let desk = all.FindWindowSW(&place, &root, SWC_DESKTOP, &mut h, SWFO_NEEDDISPATCH)?;
        let services: IServiceProvider = desk.cast()?;
        let browser: IShellBrowser = services.QueryService(&SID_STopLevelBrowser)?;
        browser.QueryActiveShellView()?.cast()
    }
}
/// What is on the desktop now. Asks Explorer, so it can take a while.
pub fn read() -> Result<Icons> {
    unsafe {
        let v = view()?;
        let (l, _) = list().ok_or_else(|| Error::from(E_FAIL))?;
        let (mut mode, mut size) = (FOLDERVIEWMODE::default(), 0);
        v.GetViewModeAndIconSize(&mut mode, &mut size)?;
        let mut cell = POINT::default();
        v.GetSpacing(&mut cell)?;
        let mut items = vec![];
        for i in 0..v.ItemCount(SVGIO_ALLVIEW)? {
            // One may go while we count.
            let one = || -> Result<Item> {
                let pidl = v.Item(i)?;
                let at = v.GetItemPosition(pidl);
                CoTaskMemFree(Some(pidl as _));
                let mut p = at?;
                let _ = ClientToScreen(l, &mut p);
                let it: IShellItem = v.GetItem(i)?;
                let link = it.GetAttributes(SFGAO_LINK).is_ok_and(|a| a.contains(SFGAO_LINK));
                Ok(Item { id: take(it.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING)?), name: take(it.GetDisplayName(SIGDN_NORMALDISPLAY)?), link, x: p.x, y: p.y })
            };
            items.extend(one().ok());
        }
        Ok(Icons { items, cell: (cell.x, cell.y), size })
    }
}

/// Open one like a double click does.
pub fn open(id: &str) {
    let id = id.to_string();
    apartment("desktop-open", move || unsafe {
        let mut pidl = std::ptr::null_mut();
        if SHParseDisplayName(&HSTRING::from(&id), None, &mut pidl, 0, None).is_err() {
            return;
        }
        util::earn_foreground();
        let dir = HSTRING::from(std::path::Path::new(&id).parent().map(|p| p.as_os_str().to_owned()).unwrap_or_default());
        let mut e = SHELLEXECUTEINFOW { cbSize: size_of::<SHELLEXECUTEINFOW>() as u32, fMask: SEE_MASK_INVOKEIDLIST, lpIDList: pidl as _, lpDirectory: PCWSTR(dir.as_ptr()), nShow: SW_SHOWNORMAL.0, ..Default::default() };
        let _ = ShellExecuteExW(&mut e);
        CoTaskMemFree(Some(pidl as _));
    });
}

/// Menus and programs that are started want a thread of the old kind, one that also reads messages.
fn apartment(name: &str, f: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().name(name.into()).spawn(move || unsafe {
        let ok = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok();
        f();
        if ok {
            CoUninitialize();
        }
    });
}

thread_local! {
    static MENU: RefCell<Option<IContextMenu>> = const { RefCell::new(None) };
}
/// The parts of a menu that programs draw or fill themselves ask for it here.
unsafe extern "system" fn menu_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if matches!(m, WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR) {
            let menu = MENU.with_borrow(|x| x.clone());
            if let Some(c) = menu.as_ref().and_then(|c| c.cast::<IContextMenu3>().ok()) {
                let mut r = LRESULT(0);
                if c.HandleMenuMsg2(m, w, l, Some(&mut r)).is_ok() {
                    return r;
                }
            } else if let Some(c) = menu.as_ref().and_then(|c| c.cast::<IContextMenu2>().ok()) {
                if c.HandleMenuMsg(m, w, l).is_ok() {
                    return LRESULT(0);
                }
            }
        }
        DefWindowProcW(h, m, w, l)
    }
}
/// Explorer's own menu for an icon, at a point of the desktop. `done` is called when it is gone.
pub fn menu(id: &str, x: i32, y: i32, done: impl FnOnce() + Send + 'static) {
    let id = id.to_string();
    apartment("desktop-menu", move || {
        let _ = unsafe { show_menu(&id, x, y) };
        done();
    });
}
unsafe fn show_menu(id: &str, x: i32, y: i32) -> Result<()> {
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(id), None)?;
        let c: IContextMenu = item.BindToHandler(None, &BHID_SFUIObject)?;
        let hi = GetModuleHandleW(None)?;
        let class = w!("ArklightDesktopMenu");
        // It is there already from the second menu on.
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(menu_proc), hInstance: hi.into(), lpszClassName: class, ..Default::default() });
        let h = CreateWindowExW(WS_EX_TOOLWINDOW, class, None, WS_POPUP, x, y, 0, 0, None, None, Some(hi.into()), None)?;
        let menu = CreatePopupMenu()?;
        const FIRST: u32 = 1;
        let more = if util::pressed(windows::Win32::UI::Input::KeyboardAndMouse::VK_SHIFT) { CMF_EXTENDEDVERBS } else { 0 };
        let r = c.QueryContextMenu(menu, 0, FIRST, 0x7fff, CMF_NORMAL | more).ok();
        if r.is_ok() {
            MENU.set(Some(c.clone()));
            util::earn_foreground();
            let _ = SetForegroundWindow(h);
            let n = TrackPopupMenuEx(menu, (TPM_RETURNCMD | TPM_RIGHTBUTTON).0, x, y, h, None).0 as u32;
            // Or the next click would not close the next menu.
            let _ = PostMessageW(Some(h), WM_NULL, WPARAM(0), LPARAM(0));
            if n >= FIRST {
                let verb = (n - FIRST) as usize;
                let i = CMINVOKECOMMANDINFOEX {
                    cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                    fMask: SEE_MASK_UNICODE | CMIC_MASK_PTINVOKE,
                    hwnd: h,
                    lpVerb: PCSTR(verb as *const u8),
                    lpVerbW: PCWSTR(verb as *const u16),
                    nShow: SW_SHOWNORMAL.0,
                    ptInvoke: POINT { x, y },
                    ..Default::default()
                };
                let _ = c.InvokeCommand(&i as *const _ as *const CMINVOKECOMMANDINFO);
                // Some of them carry on after they return, and need somebody to read their messages.
                linger(h);
            }
            MENU.set(None);
        }
        let _ = DestroyMenu(menu);
        let _ = DestroyWindow(h);
        r
    }
}
/// Read messages for a moment, and then for as long as the shell still has something open here.
unsafe fn linger(h: HWND) {
    unsafe {
        SetTimer(Some(h), 1, 3000, None);
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).0 > 0 {
            if m.message == WM_TIMER && m.hwnd == h {
                break;
            }
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        let _ = KillTimer(Some(h), 1);
    }
}

static STOP: AtomicIsize = AtomicIsize::new(0);
/// Reports whenever something is put on the desktop, taken away or renamed.
pub fn watch(post: crate::Post<()>) {
    use windows::Win32::Storage::FileSystem::*;
    let Ok(stop) = (unsafe { CreateEventW(None, true, false, None) }) else { return };
    if STOP.compare_exchange(0, stop.0 as isize, SeqCst, SeqCst).is_err() {
        unsafe {
            let _ = CloseHandle(stop);
        }
        return;
    }
    let stop = stop.0 as isize;
    util::thread("desktop-watch", move || unsafe {
        let mut all = vec![HANDLE(stop as _)];
        for id in [&FOLDERID_Desktop, &FOLDERID_PublicDesktop] {
            let Ok(dir) = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).map(take) else { continue };
            // Attributes too: that is how something gets hidden.
            let what = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME | FILE_NOTIFY_CHANGE_ATTRIBUTES;
            all.extend(FindFirstChangeNotificationW(&HSTRING::from(dir), false, what).ok());
        }
        loop {
            let n = WaitForMultipleObjects(&all, false, INFINITE).0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
            if n == 0 || n >= all.len() {
                break;
            }
            if FindNextChangeNotification(all[n]).is_err() {
                all.remove(n);
            }
            post(());
        }
        for h in all.drain(1..) {
            let _ = FindCloseChangeNotification(h);
        }
        STOP.store(0, SeqCst);
        let _ = CloseHandle(HANDLE(stop as _));
    });
}
pub fn stop_watch() {
    let s = STOP.load(SeqCst);
    if s != 0 {
        unsafe {
            let _ = SetEvent(HANDLE(s as _));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Only looks: `cargo test -p smooth-platform desktop -- --ignored --nocapture`
    #[test]
    #[ignore = "needs a desktop"]
    fn what_is_on_the_desktop() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let i = read().unwrap();
        println!("ground {:?}, cell {:?}, size {}, given back: {}", ground(), i.cell, i.size, !hidden());
        for x in &i.items {
            println!("{x:?}");
        }
        assert!(ground().is_some());
    }
}
