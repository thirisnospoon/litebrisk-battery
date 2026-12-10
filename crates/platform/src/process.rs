//! Facts about running processes: memory, windows and start time.

use std::io;
use std::mem::size_of;
use std::os::windows::io::AsRawHandle;
use std::process::Child;
use std::time::{Duration, SystemTime};

use windows::Win32::Foundation::{FILETIME, HANDLE, HWND, LPARAM, POINT};
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2,
};
use windows::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GA_ROOT, GetAncestor, GetCursorPos, GetForegroundWindow, GetWindowThreadProcessId,
    IsWindowVisible, SW_HIDE, ShowWindow, WindowFromPoint,
};
use windows::core::BOOL;

use crate::handle::OwnedHandle;

/// Memory of one process, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcessMemory {
    /// Physical memory the process uses, pages shared with other processes included.
    pub working_set: u64,
    /// The part of the working set no other process can share: what Task Manager shows as
    /// "Memory".
    pub private_working_set: u64,
    /// Memory committed for the process alone, resident or paged out.
    pub private_commit: u64,
}

/// The memory of process `pid`.
pub fn memory(pid: u32) -> io::Result<ProcessMemory> {
    let process = open(pid)?;
    let mut counters = PROCESS_MEMORY_COUNTERS_EX2 {
        cb: size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32,
        ..Default::default()
    };
    // SAFETY: `counters` is a writable PROCESS_MEMORY_COUNTERS_EX2 whose size is passed as
    // `cb`, which is how the API tells the extended layout from the basic one.
    unsafe {
        GetProcessMemoryInfo(
            process.raw(),
            (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>(),
            counters.cb,
        )
    }?;
    Ok(ProcessMemory {
        working_set: counters.WorkingSetSize as u64,
        private_working_set: counters.PrivateWorkingSetSize as u64,
        private_commit: counters.PrivateUsage as u64,
    })
}

/// When the system created `child`.
pub fn start_time(child: &Child) -> io::Result<SystemTime> {
    let process = HANDLE(child.as_raw_handle());
    let (mut created, mut exited, mut kernel, mut user) = Default::default();
    // SAFETY: `process` is borrowed from `child`, which outlives the call; the four
    // out-pointers are distinct, writable FILETIMEs.
    unsafe { GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) }?;
    Ok(system_time(created))
}

/// CPU time `child` has used so far, in kernel and user mode together.
pub fn cpu_time(child: &Child) -> io::Result<Duration> {
    let process = HANDLE(child.as_raw_handle());
    let (mut created, mut exited, mut kernel, mut user) = Default::default();
    // SAFETY: as in `start_time`.
    unsafe { GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) }?;
    Ok(Duration::from_nanos(
        (ticks(kernel) + ticks(user)).saturating_mul(100),
    ))
}

/// Whether process `pid` owns a visible top-level window.
pub fn has_visible_window(pid: u32) -> bool {
    !visible_windows(pid).is_empty()
}

/// Hides the visible top-level windows of process `pid`, as a window closed to the tray is
/// hidden, and returns how many there were. For measuring the app from outside.
pub fn hide_windows(pid: u32) -> usize {
    let windows = visible_windows(pid);
    for &window in &windows {
        // SAFETY: `window` is a top-level window handle; hiding a window that has gone since
        // the enumeration fails harmlessly.
        let _ = unsafe { ShowWindow(window, SW_HIDE) };
    }
    windows.len()
}

/// What the user is doing that a measurement of process `pid` could be disturbed by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UserInput {
    /// Where the mouse pointer is, in screen pixels.
    pub cursor: (i32, i32),
    /// Whether the pointer is over one of the process's windows.
    pub over_process: bool,
    /// Whether one of the process's windows is in the foreground, receiving keys.
    pub process_in_front: bool,
    /// The system's count of the last keyboard or mouse input, in milliseconds.
    pub last_input_ms: u32,
}

/// Reads, without changing anything, where the user's input goes relative to process
/// `pid`. For telling a measurement of the app apart from someone using it.
pub fn user_input(pid: u32) -> io::Result<UserInput> {
    let owner = |window: HWND| {
        if window.is_invalid() {
            return 0;
        }
        // SAFETY: plain call; the root of a window that has gone since is an invalid handle.
        let root = unsafe { GetAncestor(window, GA_ROOT) };
        let mut owner = 0;
        // SAFETY: `owner` is a writable u32; an invalid handle leaves it 0.
        unsafe { GetWindowThreadProcessId(root, Some(&mut owner)) };
        owner
    };
    let mut cursor = POINT::default();
    // SAFETY: `cursor` is a writable POINT.
    unsafe { GetCursorPos(&mut cursor) }?;
    // SAFETY: plain call.
    let under = unsafe { WindowFromPoint(cursor) };
    // SAFETY: plain call.
    let front = unsafe { GetForegroundWindow() };
    let mut last = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: `last` is a LASTINPUTINFO with its size set.
    if !unsafe { GetLastInputInfo(&mut last) }.as_bool() {
        return Err(io::Error::last_os_error());
    }
    Ok(UserInput {
        cursor: (cursor.x, cursor.y),
        over_process: owner(under) == pid,
        process_in_front: owner(front) == pid,
        last_input_ms: last.dwTime,
    })
}

fn visible_windows(pid: u32) -> Vec<HWND> {
    struct Search {
        pid: u32,
        found: Vec<HWND>,
    }

    unsafe extern "system" fn visit(window: HWND, data: LPARAM) -> BOOL {
        // SAFETY: `data` is the address of the `Search` below, alive for the whole
        // enumeration and touched by nothing else while it runs.
        let search = unsafe { &mut *(data.0 as *mut Search) };
        let mut owner = 0;
        // SAFETY: `window` comes from the enumeration; `owner` is a writable u32.
        unsafe { GetWindowThreadProcessId(window, Some(&mut owner)) };
        // SAFETY: as above.
        if owner == search.pid && unsafe { IsWindowVisible(window) }.as_bool() {
            search.found.push(window);
        }
        BOOL(1)
    }

    let mut search = Search {
        pid,
        found: Vec::new(),
    };
    // SAFETY: `visit` matches WNDENUMPROC and only touches the `Search` passed in `lparam`,
    // which outlives the call.
    let _ = unsafe { EnumWindows(Some(visit), LPARAM(&raw mut search as isize)) };
    search.found
}

fn open(pid: u32) -> io::Result<OwnedHandle> {
    // SAFETY: plain call; the handle it returns is owned by the guard below.
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }?;
    // SAFETY: `raw` was just opened and nothing else holds it.
    Ok(unsafe { OwnedHandle::new(raw) })
}

/// A file time or duration in 100 ns units.
fn ticks(time: FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

/// Windows file time (100 ns since 1601) as a `SystemTime`.
fn system_time(time: FILETIME) -> SystemTime {
    const UNIX_EPOCH_AS_FILETIME: u64 = 116_444_736_000_000_000;
    let since_unix = ticks(time).saturating_sub(UNIX_EPOCH_AS_FILETIME);
    SystemTime::UNIX_EPOCH + Duration::from_nanos(since_unix.saturating_mul(100))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_of_this_process_is_plausible() {
        let m = memory(std::process::id()).unwrap();
        assert!(m.private_working_set > 0);
        assert!(m.private_working_set <= m.working_set);
    }

    #[test]
    fn memory_of_a_missing_process_is_an_error() {
        // Process ids are multiples of four; this one is never assigned.
        assert!(memory(3).is_err());
    }

    #[test]
    fn file_time_converts_to_unix_time() {
        let epoch = FILETIME {
            dwLowDateTime: 0xD53E_8000,
            dwHighDateTime: 0x019D_B1DE,
        };
        assert_eq!(system_time(epoch), SystemTime::UNIX_EPOCH);
        assert_eq!(system_time(FILETIME::default()), SystemTime::UNIX_EPOCH);
    }

    #[test]
    fn a_child_has_a_recent_start_time() {
        let mut child = std::process::Command::new("cmd")
            .args(["/c", "exit"])
            .spawn()
            .unwrap();
        let started = start_time(&child).unwrap();
        child.wait().unwrap();
        let age = SystemTime::now().duration_since(started).unwrap();
        assert!(age < Duration::from_secs(60));
    }

    #[test]
    fn a_busy_child_uses_cpu_time() {
        let mut child = std::process::Command::new("cmd")
            .args(["/c", "for /l %i in (1,1,200000) do @rem"])
            .spawn()
            .unwrap();
        child.wait().unwrap();
        assert!(cpu_time(&child).unwrap() > Duration::ZERO);
    }

    #[test]
    fn a_console_child_has_no_visible_window() {
        assert!(!has_visible_window(std::process::id()));
    }

    #[test]
    fn user_input_is_read_for_a_process_without_windows() {
        // CI runners have a desktop; a locked or absent one is an error, not a panic.
        if let Ok(input) = user_input(u32::MAX - 1) {
            assert!(!input.over_process && !input.process_in_front);
        }
    }
}
