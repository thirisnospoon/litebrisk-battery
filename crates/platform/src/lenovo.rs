//! The Lenovo performance mode (Intelligent cooling, Battery saving, Extreme performance),
//! the one Fn+Q switches on IdeaPad, Yoga and Slim laptops. Read and set through Lenovo's
//! energy driver, which passes Dynamic Thermal Control commands to the firmware
//! (docs/adr/0008-lenovo-mode.md).

use std::io;
use std::thread::JoinHandle;

use windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, GENERIC_READ, GENERIC_WRITE, HANDLE, WAIT_OBJECT_0,
    WIN32_ERROR,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_NOTIFY, REG_NOTIFY_CHANGE_LAST_SET, RegCloseKey,
    RegNotifyChangeKeyValue, RegOpenKeyExW,
};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects};
use windows::core::{PCWSTR, w};

use crate::handle::OwnedHandle;

const DEVICE: PCWSTR = w!(r"\\.\EnergyDrv");
const IOCTL_DYTC: u32 = 0x8310_213C;

const CMD_GET: u32 = 2;
const CMD_CAPABILITIES: u32 = 3;
const CMD_RESET: u32 = 0x1FF;
const FUNCTION_MODE: u32 = 11;
const VALUE_PERFORMANCE: u32 = 2;
const VALUE_LOW_POWER: u32 = 3;

/// The ITS service writes this key when Fn+Q is pressed.
const ITS_KEY: PCWSTR = w!(r"SYSTEM\CurrentControlSet\Services\LITSSVC\LNBITS\IC\MMC");

/// The three modes, in the order Fn+Q steps through them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LenovoMode {
    IntelligentCooling,
    BatterySaving,
    ExtremePerformance,
}

impl LenovoMode {
    pub const ALL: [Self; 3] = [
        Self::IntelligentCooling,
        Self::BatterySaving,
        Self::ExtremePerformance,
    ];

    /// Decodes a GET result: bit 0 valid, bits 8-11 the active function, 12-15 its value.
    fn from_state(state: u32) -> Option<Self> {
        if state & 1 == 0 {
            return None;
        }
        match ((state >> 8) & 0xF, (state >> 12) & 0xF) {
            (0, _) => Some(Self::IntelligentCooling),
            (FUNCTION_MODE, VALUE_LOW_POWER) => Some(Self::BatterySaving),
            (FUNCTION_MODE, VALUE_PERFORMANCE) => Some(Self::ExtremePerformance),
            _ => None,
        }
    }

    fn command(self) -> u32 {
        match self {
            Self::IntelligentCooling => CMD_RESET,
            Self::BatterySaving => set_command(FUNCTION_MODE, VALUE_LOW_POWER),
            Self::ExtremePerformance => set_command(FUNCTION_MODE, VALUE_PERFORMANCE),
        }
    }
}

/// DYTC SET: command 1, the function in bits 12-15, its value in 16-19, on in bit 20.
const fn set_command(function: u32, value: u32) -> u32 {
    1 | (function << 12) | (value << 16) | (1 << 20)
}

/// Whether this machine has the driver and its firmware has the mode function.
pub fn available() -> bool {
    let Ok(device) = open() else {
        return false;
    };
    // Valid, and function 11 listed among the capabilities.
    call(&device, CMD_CAPABILITIES).is_ok_and(|c| c & 1 == 1 && c & (1 << 27) != 0)
}

/// The mode the firmware is in; `Ok(None)` when it is in a state this app does not know.
pub fn mode() -> io::Result<Option<LenovoMode>> {
    let device = open()?;
    Ok(LenovoMode::from_state(call(&device, CMD_GET)?))
}

/// Sets the mode, only from one of the three known states. Read it back with [`mode`].
pub fn set(mode: LenovoMode) -> io::Result<()> {
    let device = open()?;
    if LenovoMode::from_state(call(&device, CMD_GET)?).is_none() {
        return Err(io::Error::other(
            "the firmware is in a state this app does not change",
        ));
    }
    call(&device, mode.command()).map(|_| ())
}

fn open() -> io::Result<OwnedHandle> {
    // SAFETY: a constant device path; the handle is owned and closed by `OwnedHandle`.
    let raw = unsafe {
        CreateFileW(
            DEVICE,
            (GENERIC_READ | GENERIC_WRITE).0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }?;
    // SAFETY: just opened, owned by nothing else.
    Ok(unsafe { OwnedHandle::new(raw) })
}

fn call(device: &OwnedHandle, command: u32) -> io::Result<u32> {
    let mut out = 0u32;
    let mut returned = 0u32;
    // SAFETY: input and output are 4-byte locals that outlive the synchronous call.
    unsafe {
        DeviceIoControl(
            device.raw(),
            IOCTL_DYTC,
            Some((&raw const command).cast()),
            4,
            Some((&raw mut out).cast()),
            4,
            Some(&mut returned),
            None,
        )
    }?;
    if returned != 4 {
        return Err(io::Error::other("short reply from the Lenovo driver"));
    }
    Ok(out)
}

/// Calls a handler on its own thread whenever Lenovo's ITS service writes its state, as it
/// does on Fn+Q; dropping it stops the thread, which sleeps in a wait between changes.
#[derive(Debug)]
pub struct ItsWatch {
    stop: OwnedHandle,
    thread: Option<JoinHandle<()>>,
}

impl ItsWatch {
    /// `NotFound` when there is no ITS service. `handler` must return quickly.
    pub fn start(handler: impl Fn() + Send + 'static) -> io::Result<Self> {
        drop(Key::open()?);
        let stop = event()?;
        let stop_raw = SendHandle(stop.raw());
        let thread = std::thread::Builder::new()
            .name("its-watch".into())
            .spawn(move || {
                let stop = stop_raw;
                let (Ok(key), Ok(changed)) = (Key::open(), event()) else {
                    return;
                };
                loop {
                    // SAFETY: the key and the event live until the loop ends; the request
                    // signals the event once.
                    let armed = unsafe {
                        RegNotifyChangeKeyValue(
                            key.0,
                            false,
                            REG_NOTIFY_CHANGE_LAST_SET,
                            Some(changed.raw()),
                            true,
                        )
                    };
                    if armed != ERROR_SUCCESS {
                        return;
                    }
                    // SAFETY: both handles are live events; `stop` outlives the thread
                    // because `Drop` joins it before closing.
                    let woke = unsafe {
                        WaitForMultipleObjects(&[changed.raw(), stop.0], false, INFINITE)
                    };
                    if woke != WAIT_OBJECT_0 {
                        return;
                    }
                    handler();
                }
            })?;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for ItsWatch {
    fn drop(&mut self) {
        // SAFETY: the event is live until `self` is dropped.
        let _ = unsafe { SetEvent(self.stop.raw()) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct SendHandle(HANDLE);

// SAFETY: an event handle may be waited on from any thread.
unsafe impl Send for SendHandle {}

struct Key(HKEY);

impl Key {
    fn open() -> io::Result<Self> {
        let mut key = HKEY::default();
        // SAFETY: a constant key path; `key` is writable and closed in `Drop`.
        check(unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, ITS_KEY, None, KEY_NOTIFY, &mut key) })?;
        Ok(Self(key))
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: opened by `Key::open` and closed once.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

fn event() -> io::Result<OwnedHandle> {
    // SAFETY: an unnamed auto-reset event, initially not set.
    let raw = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }?;
    // SAFETY: just created, owned by nothing else.
    Ok(unsafe { OwnedHandle::new(raw) })
}

fn check(result: WIN32_ERROR) -> io::Result<()> {
    match result {
        ERROR_SUCCESS => Ok(()),
        ERROR_FILE_NOT_FOUND => Err(io::Error::from(io::ErrorKind::NotFound)),
        other => Err(io::Error::from_raw_os_error(other.0 as i32)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_seen_on_fn_q_decode() {
        assert_eq!(
            LenovoMode::from_state(0x0001_F001),
            Some(LenovoMode::IntelligentCooling)
        );
        assert_eq!(
            LenovoMode::from_state(0x0801_3B01),
            Some(LenovoMode::BatterySaving)
        );
        assert_eq!(
            LenovoMode::from_state(0x0801_2B01),
            Some(LenovoMode::ExtremePerformance)
        );
        assert_eq!(LenovoMode::from_state(0x0801_3B00), None, "not valid");
        assert_eq!(
            LenovoMode::from_state(0x0000_0501),
            None,
            "another function"
        );
    }

    #[test]
    fn set_commands_are_the_ones_checked_on_hardware() {
        assert_eq!(LenovoMode::BatterySaving.command(), 0x0013_B001);
        assert_eq!(LenovoMode::ExtremePerformance.command(), 0x0012_B001);
        assert_eq!(LenovoMode::IntelligentCooling.command(), 0x1FF);
    }

    #[test]
    fn the_mode_reads_where_the_driver_is() {
        if available() {
            mode().unwrap();
            drop(ItsWatch::start(|| {}).unwrap());
        }
    }

    /// Sets the mode the firmware is in and reads it back: no change, but a command to the
    /// firmware all the same, so it runs only with `--ignored`.
    #[test]
    #[ignore = "sends a Lenovo mode command (the current mode)"]
    fn setting_the_current_mode_reads_back() {
        let Some(now) = mode().unwrap() else {
            return;
        };
        set(now).unwrap();
        assert_eq!(mode().unwrap(), Some(now));
    }
}
