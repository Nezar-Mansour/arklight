//! Zero-idle-CPU watcher for `%USERPROFILE%\Downloads` using Win32 `ReadDirectoryChangesW`.
//! Ignores in-progress browser temp files (`.crdownload`, `.part`, `.tmp`, `.opdownload`) and
//! notifies once a newly downloaded file finishes writing.

use crate::Post;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::core::HSTRING;
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects, INFINITE};
use windows::Win32::UI::Shell::{FOLDERID_Downloads, KF_FLAG_DEFAULT, SHGetKnownFolderPath};

static RUNNING: AtomicBool = AtomicBool::new(false);
static STOP_EVENT: Mutex<isize> = Mutex::new(0);

/// Resolve the user's Downloads folder.
pub fn downloads_dir() -> Option<PathBuf> {
    unsafe {
        if let Ok(p) = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) {
            let s = crate::util::take(p);
            if !s.is_empty() {
                let pb = PathBuf::from(s);
                if pb.is_dir() {
                    return Some(pb);
                }
            }
        }
    }
    let fallback = PathBuf::from(std::env::var_os("USERPROFILE")?).join("Downloads");
    fallback.is_dir().then_some(fallback)
}

/// True for partial browser download files, temp artifacts, and system files we should skip.
pub fn is_ignored_download(name: &str) -> bool {
    let low = name.trim().to_ascii_lowercase();
    if low.is_empty() || low.starts_with('.') || low.starts_with("~$") || low == "desktop.ini" || low == "thumbs.db" {
        return true;
    }
    const TEMP_EXTS: &[&str] = &[".crdownload", ".part", ".tmp", ".opdownload", ".download", ".partial", ".aria2", ".!qb"];
    TEMP_EXTS.iter().any(|ext| low.ends_with(ext))
}

/// Start watching `%USERPROFILE%\Downloads` in the background. Calls `post(full_path)` when a new download completes.
pub fn watch(post: Post<String>) {
    if RUNNING.swap(true, Relaxed) {
        return;
    }
    let Some(dir) = downloads_dir() else {
        RUNNING.store(false, Relaxed);
        return;
    };
    let stop_ev = unsafe { CreateEventW(None, true, false, None) };
    let Ok(stop_ev) = stop_ev else {
        RUNNING.store(false, Relaxed);
        return;
    };
    *STOP_EVENT.lock().unwrap() = stop_ev.0 as isize;
    let stop_raw = stop_ev.0 as isize;

    crate::util::thread("downloads", move || {
        run_watcher(&dir, HANDLE(stop_raw as _), post);
        unsafe {
            let _ = CloseHandle(HANDLE(stop_raw as _));
        }
        let mut g = STOP_EVENT.lock().unwrap();
        if *g == stop_raw {
            *g = 0;
        }
        RUNNING.store(false, Relaxed);
    });
}

/// Stop the Downloads watcher cleanly.
pub fn stop() {
    let raw = *STOP_EVENT.lock().unwrap();
    if raw != 0 {
        unsafe {
            let _ = SetEvent(HANDLE(raw as _));
        }
    }
}

fn run_watcher(dir: &Path, stop_ev: HANDLE, post: Post<String>) {
    unsafe {
        let Ok(handle) = CreateFileW(
            &HSTRING::from(dir.as_os_str()),
            FILE_LIST_DIRECTORY.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
            None,
        ) else {
            return;
        };
        let Ok(io_ev) = CreateEventW(None, true, false, None) else {
            let _ = CloseHandle(handle);
            return;
        };

        let mut buf = vec![0u8; 32 * 1024];
        let mut seen: HashMap<String, Instant> = HashMap::new();

        loop {
            let _ = windows::Win32::System::Threading::ResetEvent(io_ev);
            let mut ov = OVERLAPPED { hEvent: io_ev, ..Default::default() };
            let ok = ReadDirectoryChangesW(
                handle,
                buf.as_mut_ptr() as _,
                buf.len() as u32,
                false,
                FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_SIZE | FILE_NOTIFY_CHANGE_LAST_WRITE,
                None,
                Some(&mut ov),
                None,
            );
            if ok.is_err() {
                break;
            }
            let handles = [stop_ev, io_ev];
            let wait = WaitForMultipleObjects(&handles, false, INFINITE);
            if wait == WAIT_OBJECT_0 {
                let _ = CancelIoEx(handle, Some(&ov));
                break;
            }
            if wait != WAIT_EVENT(WAIT_OBJECT_0.0 + 1) {
                break;
            }
            let mut bytes = 0u32;
            if GetOverlappedResult(handle, &ov, &mut bytes, false).is_err() || bytes == 0 {
                continue;
            }

            let mut candidates = Vec::new();
            let mut offset = 0usize;
            while offset + size_of::<FILE_NOTIFY_INFORMATION>() <= bytes as usize {
                let info = &*(buf.as_ptr().add(offset) as *const FILE_NOTIFY_INFORMATION);
                let action = info.Action;
                let name_len = (info.FileNameLength as usize) / 2;
                let name_ptr = info.FileName.as_ptr();
                let name = String::from_utf16_lossy(std::slice::from_raw_parts(name_ptr, name_len));
                if matches!(action, FILE_ACTION_ADDED | FILE_ACTION_RENAMED_NEW_NAME) && !is_ignored_download(&name) {
                    candidates.push(name);
                }
                if info.NextEntryOffset == 0 {
                    break;
                }
                offset += info.NextEntryOffset as usize;
            }

            let now = Instant::now();
            seen.retain(|_, t| now.duration_since(*t) < Duration::from_secs(20));

            for name in candidates {
                let full = dir.join(&name);
                let key = full.to_string_lossy().to_ascii_lowercase();
                if seen.contains_key(&key) {
                    continue;
                }
                if wait_for_ready(&full) {
                    seen.insert(key, Instant::now());
                    post(full.to_string_lossy().into_owned());
                }
            }
        }

        let _ = CloseHandle(io_ev);
        let _ = CloseHandle(handle);
    }
}

/// Wait briefly for a newly appeared file to finish flushing and have non-zero size.
fn wait_for_ready(path: &Path) -> bool {
    let mut prev_len: Option<u64> = None;
    for _ in 0..8 {
        let Ok(meta) = std::fs::metadata(path) else {
            return false;
        };
        if !meta.is_file() {
            return false;
        }
        let len = meta.len();
        if len > 0 && prev_len == Some(len) && std::fs::File::open(path).is_ok() {
            return true;
        }
        prev_len = Some(len);
        std::thread::sleep(Duration::from_millis(180));
    }
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_incomplete_browser_downloads_and_temp_files() {
        assert!(is_ignored_download("archive.zip.crdownload"));
        assert!(is_ignored_download("video.mp4.part"));
        assert!(is_ignored_download("Unconfirmed 1234.tmp"));
        assert!(is_ignored_download("desktop.ini"));
        assert!(is_ignored_download("~$report.docx"));
        assert!(!is_ignored_download("arklight.exe"));
        assert!(!is_ignored_download("photo.png"));
    }
}
