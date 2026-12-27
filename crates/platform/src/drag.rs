//! Native Win32 OLE drag-and-drop (`DoDragDrop`) for dragging one or more files (Explorer-identical
//! shell item data objects) or text out of Arklight into any browser tab, chat app, or folder.
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::*;
use windows::Win32::System::SystemServices::{MK_LBUTTON, MK_MBUTTON, MK_RBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SWAPBUTTON};

/// What is being dragged.
#[derive(Clone, Debug)]
pub enum Load {
    Files(Vec<String>),
    Text(String),
}

/// True while an OLE drag initiated by Arklight is in flight (prevents our own windows from
/// auto-closing on deactivation or accepting their own drops).
pub static OURS: AtomicBool = AtomicBool::new(false);

#[implement(IDropSource)]
struct Source;
impl IDropSource_Impl for Source_Impl {
    fn QueryContinueDrag(&self, esc: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        if esc.as_bool() || keys.contains(MK_RBUTTON) || keys.contains(MK_MBUTTON) {
            DRAGDROP_S_CANCEL
        } else if !keys.contains(MK_LBUTTON) {
            DRAGDROP_S_DROP
        } else {
            S_OK
        }
    }
    fn GiveFeedback(&self, _: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

/// Returns whether the primary mouse button is currently held down.
pub fn primary_button_down() -> bool {
    unsafe {
        let button = if GetSystemMetrics(SM_SWAPBUTTON) != 0 { VK_RBUTTON } else { VK_LBUTTON };
        GetAsyncKeyState(button.0 as i32) < 0
    }
}

/// Run a blocking OLE copy drag on the current thread (must be OLE-initialized STA).
///
/// # Safety
/// Must be called on a thread that has called `OleInitialize(None)`.
pub unsafe fn run(load: &Load) -> Result<bool> {
    unsafe {
        let data = match load {
            Load::Files(f) => files(f)?,
            Load::Text(t) => text(t)?,
        };
        if !primary_button_down() {
            return Ok(false);
        }
        let source: IDropSource = Source.into();
        let mut effect = DROPEFFECT_NONE;
        // Always COPY so screenshots/stash files remain intact in their original folder.
        let r = DoDragDrop(&data, &source, DROPEFFECT_COPY, &mut effect);
        Ok(r == DRAGDROP_S_DROP && effect != DROPEFFECT_NONE)
    }
}

/// Start an OLE drag on a dedicated worker thread attached to `ui_thread` (the thread where the
/// mouse button went down). Calls `on_done(dropped)` when the drag ends.
pub fn start_detached(load: Load, ui_thread: u32, on_done: impl FnOnce(bool) + Send + 'static) -> bool {
    if OURS.swap(true, Relaxed) {
        return false;
    }
    let work = move || unsafe {
        let ole = OleInitialize(None);
        let me = GetCurrentThreadId();
        let shared = ui_thread != 0 && ui_thread != me && AttachThreadInput(me, ui_thread, true).as_bool();
        let done = run(&load);
        if shared {
            let _ = AttachThreadInput(me, ui_thread, false);
        }
        OURS.store(false, Relaxed);
        on_done(done.unwrap_or(false));
        if ole.is_ok() {
            OleUninitialize();
        }
    };
    let ok = std::thread::Builder::new().name("ole-drag".into()).spawn(work).is_ok();
    if !ok {
        OURS.store(false, Relaxed);
    }
    ok
}

/// The same Shell `IDataObject` Explorer drags, so browsers, chat apps, and folders accept single
/// or multi-file drops natively.
unsafe fn files(f: &[String]) -> Result<IDataObject> {
    unsafe {
        let id = |p: &String| ILCreateFromPathW(&HSTRING::from(p.replace('/', "\\"))) as *const Common::ITEMIDLIST;
        let ids: Vec<_> = f.iter().map(id).filter(|p| !p.is_null()).collect();
        if ids.is_empty() {
            return Err(E_FAIL.into());
        }
        let all = SHCreateShellItemArrayFromIDLists(&ids);
        ids.iter().for_each(|p| ILFree(Some(*p)));
        all?.BindToHandler(None, &BHID_DataObject)
    }
}

unsafe fn text(t: &str) -> Result<IDataObject> {
    unsafe {
        let data: IDataObject = SHCreateDataObject(None, None, None)?;
        let b: Vec<u16> = t.encode_utf16().chain([0]).collect();
        let g = GlobalAlloc(GMEM_MOVEABLE, b.len() * 2)?;
        let p = GlobalLock(g) as *mut u16;
        if p.is_null() {
            return Err(E_OUTOFMEMORY.into());
        }
        std::ptr::copy_nonoverlapping(b.as_ptr(), p, b.len());
        let _ = GlobalUnlock(g);
        let format = FORMATETC {
            cfFormat: CF_UNICODETEXT.0,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
        };
        let medium = STGMEDIUM { tymed: TYMED_HGLOBAL.0 as u32, u: STGMEDIUM_0 { hGlobal: g }, ..Default::default() };
        data.SetData(&format, &medium, true)?;
        Ok(data)
    }
}
