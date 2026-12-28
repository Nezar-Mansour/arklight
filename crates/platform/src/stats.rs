//! Processor, memory, disks, network traffic. Read only while something shows them.
use std::ffi::c_void;
use std::time::Instant;
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::ProcessStatus::*;
use windows::Win32::System::SystemInformation::*;
use windows::Win32::System::Threading::*;

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Disk {
    pub letter: char,
    pub label: String,
    pub free: u64,
    pub total: u64,
}
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Stats {
    /// 0–1.
    pub cpu: f32,
    pub mem_used: u64,
    pub mem_total: u64,
    pub disks: Vec<Disk>,
    /// Bytes per second.
    pub down: f64,
    pub up: f64,
}
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Process {
    /// Empty for what Windows does not say the program of.
    pub exe: String,
    pub cpu: f32,
    pub memory: u64,
    /// Bytes per second, down and up together: Windows does not tell them apart.
    pub net: f64,
}
/// What programs are compared by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    Cpu,
    Memory,
    Network,
}

/// What a process has used since it started.
#[derive(Clone, Copy, Default)]
struct Used {
    cpu: u64,
    net: Option<u64>,
}

#[derive(Default)]
pub struct Sampler {
    cpu: (u64, u64),
    net: Option<(u64, u64, Instant)>,
    /// All traffic of the computer, bytes per second.
    speed: f64,
    per_process: std::collections::HashMap<u32, Used>,
    process_total: u64,
    looked: Option<Instant>,
}

#[link(name = "ntdll", kind = "raw-dylib")]
extern "system" {
    fn NtQueryInformationProcess(process: HANDLE, what: i32, out: *mut c_void, len: u32, used: *mut u32) -> i32;
}
/// Bytes a process has sent and received since it started. This is what Windows counts for battery use, and it
/// needs no administrator, unlike the other ways. `None` where Windows does not have it.
fn traffic_of(p: HANDLE) -> Option<u64> {
    // PROCESS_ENERGY_VALUES: `NetworkTxRxBytes` is the twelfth number.
    const ENERGY: i32 = 76;
    let mut b = [0u64; 34];
    let ok = unsafe { NtQueryInformationProcess(p, ENERGY, b.as_mut_ptr() as _, size_of_val(&b) as u32, std::ptr::null_mut()) } == 0;
    ok.then_some(b[11])
}

/// Every process that can be looked at: its number, a handle, and the path of its program.
pub(crate) fn each_process(mut f: impl FnMut(u32, HANDLE, String)) {
    unsafe {
        let Ok(s) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return };
        let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(s, &mut e).is_ok();
        while more {
            let pid = e.th32ProcessID;
            if let Some(p) = (pid > 4).then(|| OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()).flatten() {
                let (mut buf, mut len) = ([0u16; 1024], 1024u32);
                let exe = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).map(|_| String::from_utf16_lossy(&buf[..len as usize])).unwrap_or_default();
                f(pid, p, exe);
                let _ = CloseHandle(p);
            }
            more = Process32NextW(s, &mut e).is_ok();
        }
        let _ = CloseHandle(s);
    }
}

/// Current physical RAM privately held by a process (matches Windows Task Manager & Argus
/// "Memory (active private working set)"), rather than virtual commit (`PrivateUsage`).
fn private_working_set(p: HANDLE) -> u64 {
    let mut ex2 = PROCESS_MEMORY_COUNTERS_EX2 {
        cb: size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32,
        ..Default::default()
    };
    if unsafe { GetProcessMemoryInfo(p, &mut ex2 as *mut _ as _, size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32) }.is_ok() {
        return ex2.PrivateWorkingSetSize as u64;
    }
    let mut ex = PROCESS_MEMORY_COUNTERS_EX {
        cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        ..Default::default()
    };
    if unsafe { GetProcessMemoryInfo(p, &mut ex as *mut _ as _, size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32) }.is_ok() {
        return (ex.PrivateUsage as u64).min(ex.WorkingSetSize as u64);
    }
    0
}

fn ft(t: FILETIME) -> u64 {
    (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64
}
fn cpu_times() -> (u64, u64) {
    let (mut i, mut k, mut u) = Default::default();
    unsafe {
        let _ = GetSystemTimes(Some(&mut i), Some(&mut k), Some(&mut u));
    }
    // Kernel time includes idle time.
    (ft(i), ft(k) + ft(u))
}

impl Sampler {
    pub fn sample(&mut self) -> Stats {
        let (idle, total) = cpu_times();
        let (di, dt) = (idle.saturating_sub(self.cpu.0), total.saturating_sub(self.cpu.1));
        let first = self.cpu.1 == 0;
        self.cpu = (idle, total);
        let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        unsafe {
            let _ = GlobalMemoryStatusEx(&mut m);
        }
        let (rx, tx) = traffic();
        let now = Instant::now();
        let (mut down, mut up) = (0.0, 0.0);
        if let Some((r0, t0, at)) = self.net {
            let s = (now - at).as_secs_f64().max(0.001);
            (down, up) = (rx.saturating_sub(r0) as f64 / s, tx.saturating_sub(t0) as f64 / s);
        }
        self.net = Some((rx, tx, now));
        self.speed = down + up;
        Stats { cpu: if first || dt == 0 { 0.0 } else { 1.0 - di as f32 / dt as f32 }, mem_used: m.ullTotalPhys - m.ullAvailPhys, mem_total: m.ullTotalPhys, disks: disks(), down, up }
    }

    /// All programs, the hungriest first, processes of one program added together. By network only those that have
    /// used it, and what is left over: Windows itself, and programs that run as administrator.
    pub fn top(&mut self, by: By) -> Vec<Process> {
        let mut out: Vec<Process> = vec![];
        let mut seen = std::collections::HashMap::new();
        let (_, total) = cpu_times();
        let dt = total.saturating_sub(self.process_total).max(1);
        let now = Instant::now();
        let seconds = self.looked.map_or(1.0, |t| (now - t).as_secs_f64().max(0.001));
        each_process(|pid, p, exe| {
            let (mut a, mut b, mut k, mut u) = Default::default();
            unsafe {
                let _ = GetProcessTimes(p, &mut a, &mut b, &mut k, &mut u);
            }
            let used = Used { cpu: ft(k) + ft(u), net: if by == By::Network { traffic_of(p) } else { None } };
            let old = self.per_process.get(&pid).copied();
            seen.insert(pid, used);
            if exe.is_empty() || by == By::Network && used.net.unwrap_or(0) == 0 {
                return;
            }
            let cpu = old.map_or(0.0, |o| used.cpu.saturating_sub(o.cpu) as f32 / dt as f32);
            let net = old.and_then(|o| Some(used.net?.saturating_sub(o.net?) as f64 / seconds)).unwrap_or(0.0);
            let memory = private_working_set(p);
            match out.iter_mut().find(|o| o.exe == exe) {
                Some(o) => {
                    o.cpu += cpu;
                    o.memory += memory;
                    o.net += net;
                }
                None => out.push(Process { exe, cpu, memory, net }),
            }
        });
        (self.per_process, self.process_total, self.looked) = (seen, total, Some(now));
        if by == By::Network && !out.is_empty() {
            out.push(Process { net: left_over(self.speed, out.iter().map(|p| p.net).sum()), ..Default::default() });
        }
        match by {
            By::Cpu => out.sort_by(|a, b| b.cpu.total_cmp(&a.cpu).then(b.memory.cmp(&a.memory))),
            By::Memory => out.sort_by_key(|p| std::cmp::Reverse(p.memory)),
            By::Network => out.sort_by(|a, b| b.net.total_cmp(&a.net).then_with(|| a.exe.cmp(&b.exe))),
        }
        out
    }
}

/// Traffic that is not from the programs listed. Windows counts up to a sixth less for a program than goes over
/// the wire, so a small difference says nothing.
fn left_over(all: f64, listed: f64) -> f64 {
    (all - listed * 1.25).max(0.0)
}

/// New numbers in the order of the ones before, and what was not there after them. For a list that must not move.
pub fn in_order_of(old: &[Process], mut new: Vec<Process>) -> Vec<Process> {
    new.sort_by_key(|p| old.iter().position(|o| o.exe == p.exe).unwrap_or(usize::MAX));
    new
}

fn traffic() -> (u64, u64) {
    unsafe {
        // Only the interface that leads to the internet; virtual ones would count twice.
        let mut i = 0u32;
        if GetBestInterface(u32::from_le_bytes([1, 1, 1, 1]), &mut i) != 0 {
            return (0, 0);
        }
        let mut row = MIB_IF_ROW2 { InterfaceIndex: i, ..Default::default() };
        if GetIfEntry2(&mut row).is_err() {
            return (0, 0);
        }
        (row.InOctets, row.OutOctets)
    }
}

pub fn disks() -> Vec<Disk> {
    const FIXED: u32 = 3;
    let mask = unsafe { GetLogicalDrives() };
    (0..26u32)
        .filter(|i| mask & (1 << i) != 0)
        .filter_map(|i| unsafe {
            let letter = (b'A' + i as u8) as char;
            let root = HSTRING::from(format!("{letter}:\\"));
            if GetDriveTypeW(&root) != FIXED {
                return None;
            }
            let (mut free, mut total) = (0u64, 0u64);
            GetDiskFreeSpaceExW(&root, Some(&mut free), Some(&mut total), None).ok()?;
            let mut b = [0u16; 64];
            let _ = GetVolumeInformationW(&root, Some(&mut b), None, None, None, None);
            (total > 0).then(|| Disk { letter, label: crate::util::text(&b), free, total })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(exe: &str) -> Process {
        Process { exe: exe.into(), ..Default::default() }
    }

    #[test]
    fn a_list_that_is_held_still_only_grows_at_its_end() {
        let old = ["b", "a", "gone", "c"].map(program);
        let new = ["new", "c", "a", "b"].map(program).to_vec();
        let names: Vec<_> = in_order_of(&old, new).into_iter().map(|p| p.exe).collect();
        assert_eq!(names, ["b", "a", "c", "new"]);
    }

    #[test]
    fn what_windows_counts_short_is_nobodys_traffic() {
        // Measured: one download, nothing else.
        assert!(left_over(2210.0, 1830.0) == 0.0);
        assert!(left_over(6000.0, 1000.0) > 4500.0);
    }

    #[test]
    fn lists_every_program_once() {
        let mut s = Sampler::default();
        let own = std::env::current_exe().unwrap().to_string_lossy().into_owned();
        for by in [By::Cpu, By::Memory] {
            let v = s.top(by);
            assert_eq!(v.iter().filter(|p| p.exe.eq_ignore_ascii_case(&own)).count(), 1);
            assert!(v.iter().all(|p| !p.exe.is_empty()));
        }
        let v = s.top(By::Memory);
        assert!(v.windows(2).all(|w| w[0].memory >= w[1].memory));
        let me = v.iter().find(|p| p.exe.eq_ignore_ascii_case(&own)).expect("own process listed");
        assert!(me.memory > 0 && me.memory < 4 << 30, "private working set should be realistic RAM, got {}", me.memory);
    }

    #[test]
    fn ends_all_processes_of_one_program_and_no_other() {
        let dir = std::env::temp_dir().join(format!("arklight-end-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ping = std::path::Path::new(&std::env::var_os("SystemRoot").unwrap()).join(r"System32\PING.EXE");
        let start = |name: &str| {
            let exe = dir.join(name);
            std::fs::copy(&ping, &exe).unwrap();
            let run = || std::process::Command::new(&exe).args(["-n", "60", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
            let children = [run(), run()];
            (exe, children)
        };
        let (one, mut first) = start("one.exe");
        let (_, mut second) = start("two.exe");
        // The path as Windows gives it, which is what the list has.
        let mut path = None;
        each_process(|pid, _, exe| {
            if pid == first[0].id() {
                path = Some(exe);
            }
        });
        let path = path.expect("it runs");
        assert!(path.ends_with("one.exe"), "{path} instead of {one:?}");
        assert!(crate::wins::endable(&path));
        assert!(crate::wins::end_program(&path));
        assert!(first.iter_mut().all(|c| !c.wait().unwrap().success()));
        assert!(second.iter_mut().all(|c| c.try_wait().unwrap().is_none()), "another program was ended");
        for c in &mut second {
            let _ = c.kill();
            let _ = c.wait();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_desktop_and_this_program_cannot_be_ended() {
        let own = std::env::current_exe().unwrap().to_string_lossy().to_uppercase();
        for exe in ["", r"C:\Windows\explorer.exe", r"C:\WINDOWS\Explorer.EXE", r"C:\Windows\System32\svchost.exe", &own] {
            assert!(!crate::wins::endable(exe), "{exe}");
        }
        assert!(crate::wins::endable(r"C:\Windows\notepad.exe"));
    }
}
