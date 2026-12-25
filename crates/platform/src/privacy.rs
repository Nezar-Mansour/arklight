//! Which programs are using the microphone or the camera right now.
use crate::Post;
use std::collections::HashSet;
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::*;

#[derive(Clone, Debug, PartialEq, Default)]
pub struct InUse {
    /// Program paths or app ids.
    pub microphone: Vec<String>,
    pub camera: Vec<String>,
}
const STORE: &str = r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore";

/// Running process snapshot used to ignore stale `LastUsedTimeStop == 0` entries left behind
/// by games or apps that crashed or exited abruptly without closing their audio/camera session.
struct RunningProcs {
    paths: HashSet<String>,
    /// Lowercase exe filenames for elevated/protected processes whose full path couldn't be queried.
    unreadable_names: HashSet<String>,
}

fn running_procs() -> Option<RunningProcs> {
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut pe = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut paths = HashSet::new();
        let mut unreadable_names = HashSet::new();
        if Process32FirstW(snap, &mut pe).is_ok() {
            loop {
                if let Some(p) = crate::util::process_path(pe.th32ProcessID) {
                    paths.insert(p.to_ascii_lowercase());
                } else {
                    let len = pe.szExeFile.iter().position(|&c| c == 0).unwrap_or(pe.szExeFile.len());
                    let name = String::from_utf16_lossy(&pe.szExeFile[..len]).to_ascii_lowercase();
                    if !name.is_empty() {
                        unreadable_names.insert(name);
                    }
                }
                if Process32NextW(snap, &mut pe).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        Some(RunningProcs { paths, unreadable_names })
    }
}

fn is_nonpackaged_alive(path: &str, procs: &RunningProcs) -> bool {
    let low = path.to_ascii_lowercase();
    if procs.paths.contains(&low) {
        return true;
    }
    let name = low.rsplit(['\\', '/']).next().unwrap_or(&low);
    procs.unreadable_names.contains(name)
}

fn children(path: &str) -> Vec<String> {
    unsafe {
        let mut k = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(path), None, KEY_READ, &mut k).is_err() {
            return vec![];
        }
        let mut out = vec![];
        for i in 0.. {
            let (mut b, mut n) = ([0u16; 256], 256u32);
            if RegEnumKeyExW(k, i, Some(PWSTR(b.as_mut_ptr())), &mut n, None, None, None, None).is_err() {
                break;
            }
            out.push(String::from_utf16_lossy(&b[..n as usize]));
        }
        let _ = RegCloseKey(k);
        out
    }
}
fn using(what: &str, procs: Option<&RunningProcs>) -> Vec<String> {
    let base = format!("{STORE}\\{what}");
    let active = |p: &str| {
        let q = |n: &str| crate::util::reg_bytes(HKEY_CURRENT_USER, p, n).filter(|b| b.len() == 8).map(|b| u64::from_le_bytes(b.try_into().unwrap()));
        q("LastUsedTimeStart").is_some_and(|v| v > 0) && q("LastUsedTimeStop") == Some(0)
    };
    let mut out: Vec<String> = children(&base).into_iter().filter(|c| c != "NonPackaged" && active(&format!("{base}\\{c}"))).collect();
    let desktop = format!("{base}\\NonPackaged");
    let nonpackaged: Vec<String> = children(&desktop)
        .into_iter()
        .filter(|c| active(&format!("{desktop}\\{c}")))
        .map(|c| c.replace('#', "\\"))
        .filter(|p| procs.is_none_or(|r| is_nonpackaged_alive(p, r)))
        .collect();
    out.extend(nonpackaged);
    // Windows' own parts are not worth an alert.
    out.retain(|p| !p.to_lowercase().contains("\\windows\\system32\\"));
    out
}

static STOP_EVENT: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// Reports now and on every change; sleeps in between.
pub fn watch(post: Post<InUse>) {
    if STOP_EVENT.load(std::sync::atomic::Ordering::Relaxed) != 0 {
        return;
    }
    let Ok(stop) = (unsafe { CreateEventW(None, true, false, None) }) else { return };
    let stop_raw = stop.0 as isize;
    if STOP_EVENT.compare_exchange(0, stop_raw, std::sync::atomic::Ordering::SeqCst, std::sync::atomic::Ordering::Relaxed).is_err() {
        unsafe { let _ = CloseHandle(stop); }
        return;
    }
    crate::util::thread("privacy", move || unsafe {
        let stop = HANDLE(stop_raw as _);
        let mut k = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(STORE), None, KEY_NOTIFY | KEY_READ, &mut k).is_err() {
            STOP_EVENT.store(0, std::sync::atomic::Ordering::SeqCst);
            let _ = CloseHandle(stop);
            return;
        }
        let Ok(e) = CreateEventW(None, false, false, None) else {
            let _ = RegCloseKey(k);
            STOP_EVENT.store(0, std::sync::atomic::Ordering::SeqCst);
            let _ = CloseHandle(stop);
            return;
        };
        let mut last = InUse::default();
        let mut armed = false;
        loop {
            if !armed {
                if RegNotifyChangeKeyValue(k, true, REG_NOTIFY_CHANGE_NAME | REG_NOTIFY_CHANGE_LAST_SET, Some(e), true).is_err() {
                    break;
                }
                armed = true;
            }
            let procs = running_procs();
            let now = InUse {
                microphone: using("microphone", procs.as_ref()),
                camera: using("webcam", procs.as_ref()),
            };
            if now != last {
                last = now.clone();
                post(now);
            }
            // When idle, block indefinitely (0% CPU); while an app is reported active, re-verify
            // liveness every 5 s so a crashed app clears its indicator even without a registry write.
            let timeout = if last.microphone.is_empty() && last.camera.is_empty() { INFINITE } else { 5_000 };
            let w = WaitForMultipleObjects(&[e, stop], false, timeout);
            if w == WAIT_OBJECT_0 {
                armed = false;
            } else if w == WAIT_TIMEOUT {
                continue;
            } else {
                break;
            }
        }
        let _ = RegCloseKey(k);
        let _ = CloseHandle(e);
        STOP_EVENT.store(0, std::sync::atomic::Ordering::SeqCst);
        let _ = CloseHandle(stop);
    });
}

/// Stop the privacy watcher thread cleanly.
pub fn stop_watch() {
    let raw = STOP_EVENT.load(std::sync::atomic::Ordering::SeqCst);
    if raw != 0 {
        unsafe {
            let _ = SetEvent(HANDLE(raw as _));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_stale_dead_game_and_old_version_entries() {
        let procs = RunningProcs {
            paths: [
                r"c:\users\alex\appdata\local\discord\app-1.0.9225\discord.exe".to_string(),
            ]
            .into_iter()
            .collect(),
            unreadable_names: ["protectedapp.exe".to_string()].into_iter().collect(),
        };
        assert!(!is_nonpackaged_alive(r"C:\Program Files (x86)\Steam\steamapps\common\Deadlock\game\bin\win64\deadlock.exe", &procs));
        assert!(!is_nonpackaged_alive(r"C:\Users\Alex\AppData\Local\Discord\app-1.0.9217\Discord.exe", &procs));
        assert!(is_nonpackaged_alive(r"C:\Users\Alex\AppData\Local\Discord\app-1.0.9225\Discord.exe", &procs));
        assert!(is_nonpackaged_alive(r"C:\Program Files\Protected\ProtectedApp.exe", &procs));
    }
}
