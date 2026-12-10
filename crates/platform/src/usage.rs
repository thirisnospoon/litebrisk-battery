//! How much processor and graphics time each process has used (docs/adr/0004-app-usage.md).

use std::collections::HashMap;
use std::io;
use std::time::Duration;

use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Performance::{
    PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA, PDH_RAW_COUNTER_ITEM_W, PdhAddEnglishCounterW,
    PdhCloseQuery, PdhCollectQueryData, PdhGetRawCounterArrayW, PdhOpenQueryW,
};
use windows::Win32::System::Threading::{
    GetProcessTimes, GetSystemTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::core::{PCWSTR, w};

use crate::handle::OwnedHandle;

/// The most processes read at once; a machine with more is not one this app is for, and the
/// rest are left out rather than growing without bound.
pub const MAX_PROCESSES: usize = 4_096;

/// One process at the moment it was read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessTimes {
    pub pid: u32,
    /// When the process started, in 100 ns units: with the PID, it tells a process apart
    /// from a later one that got the same PID. Zero when the process could not be opened.
    pub created: u64,
    /// The executable's file name, without its folder.
    pub name: String,
    /// Kernel and user time so far; `None` when the process refused to be opened.
    pub cpu: Option<Duration>,
}

/// Every process the system lists now, with its processor time.
pub fn processes() -> io::Result<Vec<ProcessTimes>> {
    // SAFETY: plain call; the snapshot handle is owned below.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }?;
    // SAFETY: a valid handle nothing else closes.
    let snapshot = unsafe { OwnedHandle::new(snapshot) };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut out = Vec::new();
    // SAFETY: `entry` is a PROCESSENTRY32W with its size set.
    let mut more = unsafe { Process32FirstW(snapshot.raw(), &mut entry) }.is_ok();
    while more && out.len() < MAX_PROCESSES {
        let len = entry
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.szExeFile.len());
        let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
        let (created, cpu) = times(entry.th32ProcessID).unzip();
        out.push(ProcessTimes {
            pid: entry.th32ProcessID,
            created: created.unwrap_or(0),
            name,
            cpu,
        });
        // SAFETY: as above.
        more = unsafe { Process32NextW(snapshot.raw(), &mut entry) }.is_ok();
    }
    Ok(out)
}

/// Processor time every core has spent busy since the system started, all processes
/// together: the processes that cannot be opened are what remains after the others.
pub fn system_busy() -> io::Result<Duration> {
    let (mut idle, mut kernel, mut user) = Default::default();
    // SAFETY: three distinct, writable FILETIMEs.
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }?;
    // Kernel time includes the idle time.
    let busy = ticks(kernel)
        .saturating_add(ticks(user))
        .saturating_sub(ticks(idle));
    Ok(Duration::from_nanos(busy.saturating_mul(100)))
}

fn times(pid: u32) -> Option<(u64, Duration)> {
    if pid == 0 {
        return None;
    }
    // SAFETY: plain call; the handle is owned below.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    // SAFETY: a valid handle nothing else closes.
    let process = unsafe { OwnedHandle::new(process) };
    let (mut created, mut exited, mut kernel, mut user) = Default::default();
    // SAFETY: the handle is open; the four out-pointers are distinct, writable FILETIMEs.
    unsafe {
        GetProcessTimes(
            process.raw(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    }
    .ok()?;
    let cpu = ticks(kernel)
        .saturating_add(ticks(user))
        .saturating_mul(100);
    Some((ticks(created), Duration::from_nanos(cpu)))
}

fn ticks(t: FILETIME) -> u64 {
    (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)
}

/// The GPU engine counters, kept open between readings.
#[derive(Debug)]
pub struct GpuCounters {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
}

// SAFETY: PDH query and counter handles may be used from any thread, one call at a time,
// which `&mut self` on every use ensures.
unsafe impl Send for GpuCounters {}

impl GpuCounters {
    /// Opens `\GPU Engine(*)\Running Time`. Fails on systems without the counters.
    pub fn open() -> io::Result<Self> {
        let mut query = PDH_HQUERY::default();
        // SAFETY: a null data source means live data; `query` is writable.
        pdh(unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) })?;
        let mut counter = PDH_HCOUNTER::default();
        // SAFETY: the query is open; the path is static and NUL-terminated.
        let added = pdh(unsafe {
            PdhAddEnglishCounterW(query, w!("\\GPU Engine(*)\\Running Time"), 0, &mut counter)
        });
        if let Err(e) = added {
            // SAFETY: the query was opened above and is closed once.
            unsafe { PdhCloseQuery(query) };
            return Err(e);
        }
        Ok(Self { query, counter })
    }

    /// Running time so far per process: of its busiest engine, as Task Manager shows it.
    pub fn read(&mut self) -> io::Result<HashMap<u32, Duration>> {
        // SAFETY: the query is open.
        pdh(unsafe { PdhCollectQueryData(self.query) })?;
        let (mut size, mut count) = (0u32, 0u32);
        // SAFETY: asks for the size only.
        let status = unsafe { PdhGetRawCounterArrayW(self.counter, &mut size, &mut count, None) };
        if status != PDH_MORE_DATA {
            pdh(status)?;
            return Ok(HashMap::new());
        }
        // The buffer holds the items followed by their names, so it is sized in bytes and
        // aligned for the items.
        let items = (size as usize).div_ceil(size_of::<PDH_RAW_COUNTER_ITEM_W>());
        let mut buffer = vec![PDH_RAW_COUNTER_ITEM_W::default(); items.max(1)];
        // SAFETY: `buffer` holds at least `size` bytes, aligned for the items.
        pdh(unsafe {
            PdhGetRawCounterArrayW(
                self.counter,
                &mut size,
                &mut count,
                Some(buffer.as_mut_ptr()),
            )
        })?;
        let mut busiest: HashMap<u32, Duration> = HashMap::new();
        for item in buffer.iter().take((count as usize).min(buffer.len())) {
            // SAFETY: PDH wrote a NUL-terminated name inside `buffer` for each item.
            let Ok(name) = (unsafe { item.szName.to_string() }) else {
                continue;
            };
            let (Some(pid), Ok(running)) =
                (engine_pid(&name), u64::try_from(item.RawValue.FirstValue))
            else {
                continue;
            };
            let running = Duration::from_nanos(running.saturating_mul(100));
            let entry = busiest.entry(pid).or_default();
            *entry = (*entry).max(running);
            if busiest.len() >= MAX_PROCESSES {
                break;
            }
        }
        Ok(busiest)
    }
}

impl Drop for GpuCounters {
    fn drop(&mut self) {
        // SAFETY: the query is open and closed once; closing it frees the counter.
        unsafe { PdhCloseQuery(self.query) };
    }
}

fn pdh(status: u32) -> io::Result<()> {
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::other(format!("PDH error 0x{status:08x}")))
    }
}

/// The PID in an engine instance name such as `pid_1234_luid_0x0_0xD1E8_phys_0_eng_0_engtype_3D`.
fn engine_pid(name: &str) -> Option<u32> {
    let rest = name.strip_prefix("pid_")?;
    rest.split('_').next()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_names_give_their_pid() {
        assert_eq!(
            engine_pid("pid_1234_luid_0x00000000_0x0000D1E8_phys_0_eng_0_engtype_3D"),
            Some(1234)
        );
        assert_eq!(engine_pid("pid__luid"), None);
        assert_eq!(engine_pid("_Total"), None);
        assert_eq!(engine_pid("pid_99999999999_x"), None);
    }

    #[test]
    fn this_process_is_listed_with_its_time() {
        let all = processes().unwrap();
        assert!(all.len() > 10 && all.len() <= MAX_PROCESSES);
        let me = all
            .iter()
            .find(|p| p.pid == std::process::id())
            .expect("the test process is listed");
        assert!(me.name.to_ascii_lowercase().ends_with(".exe"));
        assert!(me.cpu.is_some() && me.created > 0);
        // The idle process cannot be opened and is listed without times.
        let idle = all.iter().find(|p| p.pid == 0).unwrap();
        assert_eq!(idle.cpu, None);
    }

    #[test]
    fn system_busy_time_only_grows() {
        let a = system_busy().unwrap();
        let mut x = 0u64;
        for i in 0..2_000_000u64 {
            x = x.wrapping_mul(31).wrapping_add(i);
        }
        std::hint::black_box(x);
        assert!(system_busy().unwrap() >= a);
    }

    #[test]
    fn gpu_counters_read_twice() {
        // Machines without a GPU driver that publishes the counters fail to open them.
        let Ok(mut gpu) = GpuCounters::open() else {
            return;
        };
        let first = gpu.read().unwrap();
        let second = gpu.read().unwrap();
        for (pid, time) in &first {
            if let Some(later) = second.get(pid) {
                assert!(later >= time, "running time went back for {pid}");
            }
        }
    }
}
