//! Batteries, read through the battery class driver.
//!
//! Each battery is a device with the battery interface class. Opening one and asking for its
//! tag gives a number that stays valid until the battery is removed or replaced; every other
//! query names that tag, and a stale tag fails with [`Error::TagChanged`] so the caller can
//! open the device again.
//!
//! Values the driver marks as unknown come back as `None`, never as zero.
//! <https://learn.microsoft.com/en-us/windows/win32/power/battery-information>

use std::ffi::c_void;
use std::io;
use std::mem::size_of;

use windows::Win32::Devices::DeviceAndDriverInstallation::{
    DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, HDEVINFO, SP_DEVICE_INTERFACE_DATA,
    SP_DEVICE_INTERFACE_DETAIL_DATA_W, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces,
    SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
};
use windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_FUNCTION, ERROR_IO_PENDING,
    ERROR_NO_MORE_ITEMS, ERROR_NO_SUCH_DEVICE, ERROR_NOT_SUPPORTED, ERROR_OPERATION_ABORTED,
    GENERIC_READ, GENERIC_WRITE, HANDLE, WAIT_OBJECT_0, WIN32_ERROR,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_OVERLAPPED, FILE_FLAGS_AND_ATTRIBUTES,
    FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::IO::{CancelIoEx, DeviceIoControl, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Power::{
    BATTERY_CAPACITY_RELATIVE, BATTERY_CHARGING, BATTERY_INFORMATION, BATTERY_MANUFACTURE_DATE,
    BATTERY_POWER_ON_LINE, BATTERY_QUERY_INFORMATION, BATTERY_QUERY_INFORMATION_LEVEL,
    BATTERY_STATUS, BATTERY_SYSTEM_BATTERY, BATTERY_UNKNOWN_CAPACITY, BATTERY_UNKNOWN_RATE,
    BATTERY_UNKNOWN_TIME, BATTERY_UNKNOWN_VOLTAGE, BATTERY_WAIT_STATUS, BatteryDeviceName,
    BatteryEstimatedTime, BatteryInformation, BatteryManufactureDate, BatteryManufactureName,
    BatterySerialNumber, BatteryTemperature, BatteryUniqueID, IOCTL_BATTERY_QUERY_INFORMATION,
    IOCTL_BATTERY_QUERY_STATUS, IOCTL_BATTERY_QUERY_TAG,
};
use windows::Win32::System::Threading::{
    CreateEventW, ResetEvent, SetEvent, WaitForMultipleObjects,
};
use windows::core::{GUID, PCWSTR};

use crate::handle::OwnedHandle;

/// GUID_DEVINTERFACE_BATTERY from `poclass.h`, which the `windows` crate does not carry.
const BATTERY_INTERFACE: GUID = GUID::from_u128(0x72631e54_78a4_11d0_bcf7_00aa00b7b32a);
/// More batteries than this in one machine means the enumeration is broken.
const MAX_BATTERIES: u32 = 16;
/// Device paths and battery strings are short; anything longer is not trusted.
const MAX_TEXT_UNITS: usize = 512;
const BATTERY_DISCHARGING: u32 = 2;
const BATTERY_CRITICAL: u32 = 8;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The battery was removed or replaced since it was opened; open it again.
    #[error("the battery changed since it was opened")]
    TagChanged,
    /// The device is there but holds no battery (an empty bay).
    #[error("no battery in this slot")]
    Empty,
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// The device path of a battery, as Windows enumerates it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DevicePath(Vec<u16>);

impl DevicePath {
    /// The path as text, for diagnostics. It names the device, not the user.
    pub fn display(&self) -> String {
        String::from_utf16_lossy(&self.0)
    }
}

/// The batteries present now, in the order Windows lists them.
pub fn list() -> io::Result<Vec<DevicePath>> {
    // SAFETY: a class GUID and flags only; no enumerator string and no window.
    let set = unsafe {
        SetupDiGetClassDevsW(
            Some(&BATTERY_INTERFACE),
            PCWSTR::null(),
            None,
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        )
    }?;
    let set = DeviceSet(set);

    let mut paths = Vec::new();
    for index in 0..MAX_BATTERIES {
        let mut interface = SP_DEVICE_INTERFACE_DATA {
            cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
            ..Default::default()
        };
        // SAFETY: `set` is a live device information set and `interface` is writable with
        // its size set, as the API requires.
        let found = unsafe {
            SetupDiEnumDeviceInterfaces(set.0, None, &BATTERY_INTERFACE, index, &mut interface)
        };
        match found {
            Ok(()) => paths.push(interface_path(&set, &interface)?),
            Err(e) if e.code() == ERROR_NO_MORE_ITEMS.to_hresult() => break,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(paths)
}

fn interface_path(set: &DeviceSet, interface: &SP_DEVICE_INTERFACE_DATA) -> io::Result<DevicePath> {
    let mut required = 0u32;
    // SAFETY: a size query: no output buffer, `required` is writable. It fails with
    // ERROR_INSUFFICIENT_BUFFER by design.
    let sized = unsafe {
        SetupDiGetDeviceInterfaceDetailW(set.0, interface, None, 0, Some(&mut required), None)
    };
    match sized {
        Err(e) if e.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult() => {}
        Err(e) => return Err(e.into()),
        Ok(()) => return Err(io::Error::other("the device interface has no path")),
    }
    let header = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
    let required = required as usize;
    if required < header || required > header + MAX_TEXT_UNITS * 2 {
        return Err(io::Error::other(format!(
            "unexpected device path size: {required} bytes"
        )));
    }
    // u32 elements keep the buffer aligned for the structure's cbSize field.
    let mut buffer = vec![0u32; required.div_ceil(4)];
    let detail = buffer
        .as_mut_ptr()
        .cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
    // SAFETY: `buffer` is at least `header` bytes and aligned for the structure; cbSize is the
    // size of the fixed part, as the API requires.
    unsafe { (*detail).cbSize = header as u32 };
    // SAFETY: `detail` points to `required` writable bytes, as passed.
    unsafe {
        SetupDiGetDeviceInterfaceDetailW(
            set.0,
            interface,
            Some(detail),
            required as u32,
            None,
            None,
        )
    }?;
    let path_offset = std::mem::offset_of!(SP_DEVICE_INTERFACE_DETAIL_DATA_W, DevicePath);
    let bytes: Vec<u8> = buffer.iter().flat_map(|word| word.to_ne_bytes()).collect();
    let path: Vec<u16> = bytes[path_offset..required]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| u16::from_ne_bytes(pair))
        .take_while(|&unit| unit != 0)
        .collect();
    if path.is_empty() {
        return Err(io::Error::other("the device interface has an empty path"));
    }
    Ok(DevicePath(path))
}

struct DeviceSet(HDEVINFO);

impl Drop for DeviceSet {
    fn drop(&mut self) {
        // SAFETY: the set came from SetupDiGetClassDevsW and is destroyed once, here.
        let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

/// An open battery device and the tag of the battery in it.
#[derive(Debug)]
pub struct Battery {
    path: DevicePath,
    device: OwnedHandle,
    tag: u32,
}

/// What a battery reports about itself; it changes rarely.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Information {
    /// The battery powers the system (as opposed to a UPS or a peripheral's battery).
    pub system_battery: bool,
    /// Capacities and rates are in the battery's own relative units, not mWh and mW.
    pub relative: bool,
    pub rechargeable: bool,
    /// The chemistry code the controller reports, such as "LION" or "LiP".
    pub chemistry: Option<String>,
    pub designed_capacity: Option<u32>,
    pub full_charged_capacity: Option<u32>,
    /// Charge cycles counted by the controller. A battery without a counter and a battery
    /// with no cycles yet both report zero, so zero is `None`.
    pub cycle_count: Option<u32>,
    /// Capacity at which the system warns, then hibernates, in the same unit.
    pub default_alert1: Option<u32>,
    pub default_alert2: Option<u32>,
}

/// The battery's state now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    pub power_online: bool,
    pub charging: bool,
    pub discharging: bool,
    pub critical: bool,
    /// Remaining capacity, in mWh or relative units (see [`Information::relative`]).
    pub capacity: Option<u32>,
    pub voltage_mv: Option<u32>,
    /// Rate of charge in mW (or relative units per hour): positive while charging,
    /// negative while discharging.
    pub rate: Option<i32>,
}

/// What [`Waiter::wait`] waits for: it returns as soon as the power state differs
/// from `power_state`, the capacity leaves `low..=high`, or `timeout_ms` passes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wait {
    /// Zero returns the status at once; [`Wait::FOREVER`] waits until the condition is met
    /// or the wait is cancelled.
    pub timeout_ms: u32,
    pub power_state: u32,
    pub low: u32,
    pub high: u32,
}

impl Wait {
    pub const FOREVER: u32 = u32::MAX;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ManufactureDate {
    pub year: u16,
    pub month: u8,
    pub day: u8,
}

/// Opens a battery device. Read and write access are what the battery IOCTLs need; nothing is
/// written to the battery.
fn open_device(path: &DevicePath, flags: FILE_FLAGS_AND_ATTRIBUTES) -> io::Result<OwnedHandle> {
    let mut wide = path.0.clone();
    wide.push(0);
    // SAFETY: `wide` is a NUL-terminated UTF-16 path that outlives the call; no security
    // attributes and no template.
    let raw = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            GENERIC_READ.0 | GENERIC_WRITE.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            flags,
            None,
        )
    }?;
    // SAFETY: `raw` was just opened and nothing else holds it.
    Ok(unsafe { OwnedHandle::new(raw) })
}

impl Battery {
    /// Opens the battery at `path`. Fails with [`Error::Empty`] when the slot holds none.
    pub fn open(path: &DevicePath) -> Result<Self, Error> {
        let device = open_device(path, FILE_ATTRIBUTE_NORMAL)?;
        let wait_ms = 0u32;
        let mut tag = 0u32;
        ioctl(&device, IOCTL_BATTERY_QUERY_TAG, &wait_ms, &mut tag).map_err(|e| {
            if is_gone(&e) {
                Error::Empty
            } else {
                Error::Io(e)
            }
        })?;
        if tag == 0 {
            return Err(Error::Empty);
        }
        Ok(Self {
            path: path.clone(),
            device,
            tag,
        })
    }

    /// A second handle to the device for waiting on status changes from another thread.
    pub fn waiter(&self) -> Result<Waiter, Error> {
        let device = open_device(&self.path, FILE_FLAG_OVERLAPPED)?;
        Ok(Waiter {
            device,
            done: Event::new()?,
            tag: self.tag,
        })
    }

    pub fn tag(&self) -> u32 {
        self.tag
    }

    pub fn information(&self) -> Result<Information, Error> {
        let mut info = BATTERY_INFORMATION::default();
        self.query(BatteryInformation, &mut info)?;
        let relative = info.Capabilities & BATTERY_CAPACITY_RELATIVE != 0;
        let capacity = |v: u32| (v != BATTERY_UNKNOWN_CAPACITY && v != 0).then_some(v);
        Ok(Information {
            system_battery: info.Capabilities & BATTERY_SYSTEM_BATTERY != 0,
            relative,
            rechargeable: info.Technology == 1,
            chemistry: ascii(&info.Chemistry),
            designed_capacity: capacity(info.DesignedCapacity),
            full_charged_capacity: capacity(info.FullChargedCapacity),
            cycle_count: (info.CycleCount != 0).then_some(info.CycleCount),
            default_alert1: capacity(info.DefaultAlert1),
            default_alert2: capacity(info.DefaultAlert2),
        })
    }

    /// The state now, without waiting.
    pub fn status(&self) -> Result<Status, Error> {
        // A wait with a zero timeout returns at once.
        let input = BATTERY_WAIT_STATUS {
            BatteryTag: self.tag,
            ..Default::default()
        };
        let mut status = BATTERY_STATUS::default();
        ioctl(
            &self.device,
            IOCTL_BATTERY_QUERY_STATUS,
            &input,
            &mut status,
        )
        .map_err(error)?;
        Ok(convert(&status))
    }

    /// The raw power state flags of a status, for [`Wait::power_state`].
    pub fn power_state_flags(status: &Status) -> u32 {
        let mut flags = 0;
        if status.power_online {
            flags |= BATTERY_POWER_ON_LINE;
        }
        if status.discharging {
            flags |= BATTERY_DISCHARGING;
        }
        if status.charging {
            flags |= BATTERY_CHARGING;
        }
        if status.critical {
            flags |= BATTERY_CRITICAL;
        }
        flags
    }

    pub fn device_name(&self) -> Result<Option<String>, Error> {
        self.text(BatteryDeviceName)
    }

    pub fn manufacturer(&self) -> Result<Option<String>, Error> {
        self.text(BatteryManufactureName)
    }

    /// The serial number. Identifies the hardware: keep it out of logs and exports.
    pub fn serial_number(&self) -> Result<Option<String>, Error> {
        self.text(BatterySerialNumber)
    }

    /// An id the driver promises to keep for this battery; it usually contains the serial
    /// number, so it is as sensitive.
    pub fn unique_id(&self) -> Result<Option<String>, Error> {
        self.text(BatteryUniqueID)
    }

    /// Temperature in tenths of a kelvin, when the controller reports it.
    pub fn temperature_decikelvin(&self) -> Result<Option<u32>, Error> {
        let mut value = 0u32;
        match self.query(BatteryTemperature, &mut value) {
            Ok(()) => Ok((value != 0).then_some(value)),
            Err(Error::Io(e)) if is_unsupported(&e) => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn manufacture_date(&self) -> Result<Option<ManufactureDate>, Error> {
        let mut date = BATTERY_MANUFACTURE_DATE::default();
        match self.query(BatteryManufactureDate, &mut date) {
            Ok(()) if date.Year != 0 && (1..=12).contains(&date.Month) => {
                Ok(Some(ManufactureDate {
                    year: date.Year,
                    month: date.Month,
                    day: date.Day,
                }))
            }
            Ok(()) => Ok(None),
            Err(Error::Io(e)) if is_unsupported(&e) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// The driver's own estimate of seconds left at the current rate.
    pub fn estimated_seconds(&self) -> Result<Option<u32>, Error> {
        let mut value = 0u32;
        match self.query(BatteryEstimatedTime, &mut value) {
            Ok(()) => Ok((value != BATTERY_UNKNOWN_TIME).then_some(value)),
            Err(Error::Io(e)) if is_unsupported(&e) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn text(&self, level: BATTERY_QUERY_INFORMATION_LEVEL) -> Result<Option<String>, Error> {
        let mut buffer = [0u16; MAX_TEXT_UNITS];
        match self.query(level, &mut buffer) {
            Ok(()) => {
                let end = buffer.iter().position(|&u| u == 0).unwrap_or(buffer.len());
                let text = String::from_utf16_lossy(&buffer[..end]);
                let text = text.trim();
                Ok((!text.is_empty()).then(|| text.to_string()))
            }
            Err(Error::Io(e)) if is_unsupported(&e) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn query<T>(&self, level: BATTERY_QUERY_INFORMATION_LEVEL, out: &mut T) -> Result<(), Error> {
        let input = BATTERY_QUERY_INFORMATION {
            BatteryTag: self.tag,
            InformationLevel: level,
            AtRate: 0,
        };
        ioctl(&self.device, IOCTL_BATTERY_QUERY_INFORMATION, &input, out).map_err(error)
    }
}

/// Waits for a battery's status to change, on a thread of its own, until cancelled.
#[derive(Debug)]
pub struct Waiter {
    device: OwnedHandle,
    done: Event,
    tag: u32,
}

/// Ends a [`Waiter::wait`] in progress on another thread, and every later one until
/// [`Cancel::reset`].
#[derive(Debug)]
pub struct Cancel(Event);

impl Cancel {
    pub fn new() -> io::Result<Self> {
        Ok(Self(Event::new()?))
    }

    pub fn cancel(&self) {
        self.0.set();
    }

    pub fn reset(&self) {
        self.0.reset();
    }
}

/// How much longer than the driver's own timeout a wait may take before it is abandoned.
const WAIT_GRACE_MS: u32 = 5_000;

impl Waiter {
    /// Blocks until `wait` is met (see [`Wait`]) and returns the status then, or returns
    /// `None` once `cancel` is set. A driver that overruns the timeout by more than a few
    /// seconds is treated like a cancel.
    pub fn wait(&mut self, wait: Wait, cancel: &Cancel) -> Result<Option<Status>, Error> {
        let input = BATTERY_WAIT_STATUS {
            BatteryTag: self.tag,
            Timeout: wait.timeout_ms,
            PowerState: wait.power_state,
            LowCapacity: wait.low,
            HighCapacity: wait.high,
        };
        let mut status = BATTERY_STATUS::default();
        self.done.reset();
        let mut overlapped = OVERLAPPED {
            hEvent: self.done.raw(),
            ..Default::default()
        };

        // SAFETY: `input`, `status` and `overlapped` live on this frame, and this function does
        // not return before the request is complete: either it finishes by itself, or it is
        // cancelled and `GetOverlappedResult` below waits for it to end.
        let started = unsafe {
            DeviceIoControl(
                self.device.raw(),
                IOCTL_BATTERY_QUERY_STATUS,
                Some((&raw const input).cast::<c_void>()),
                size_of::<BATTERY_WAIT_STATUS>() as u32,
                Some((&raw mut status).cast::<c_void>()),
                size_of::<BATTERY_STATUS>() as u32,
                None,
                Some(&mut overlapped),
            )
        };
        let mut cancelled = false;
        match started {
            Ok(()) => {}
            Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => {
                let limit = wait.timeout_ms.saturating_add(WAIT_GRACE_MS);
                // SAFETY: both handles are live events owned by `self` and `cancel`.
                let woke = unsafe {
                    WaitForMultipleObjects(&[self.done.raw(), cancel.0.raw()], false, limit)
                };
                if woke != WAIT_OBJECT_0 {
                    cancelled = true;
                    // SAFETY: cancels only this request; it may have finished meanwhile, which
                    // makes the call fail harmlessly.
                    let _ = unsafe { CancelIoEx(self.device.raw(), Some(&overlapped)) };
                }
            }
            Err(e) => return Err(error(e.into())),
        }
        let mut returned = 0u32;
        // SAFETY: `overlapped` belongs to the request started above; waiting makes sure the
        // driver no longer touches the buffers on this frame.
        let finished =
            unsafe { GetOverlappedResult(self.device.raw(), &overlapped, &mut returned, true) };
        match finished {
            Ok(()) if !cancelled => Ok(Some(convert(&status))),
            Ok(()) => Ok(None),
            Err(e) if e.code() == ERROR_OPERATION_ABORTED.to_hresult() => Ok(None),
            Err(e) => Err(error(e.into())),
        }
    }
}

/// A manual-reset event.
#[derive(Debug)]
struct Event(OwnedHandle);

impl Event {
    fn new() -> io::Result<Self> {
        // SAFETY: an unnamed, manual-reset event, initially not set.
        let raw = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }?;
        // SAFETY: `raw` was just created and nothing else holds it.
        Ok(Self(unsafe { OwnedHandle::new(raw) }))
    }

    fn raw(&self) -> HANDLE {
        self.0.raw()
    }

    fn set(&self) {
        // SAFETY: the event is live; setting it cannot fail for a valid handle.
        let _ = unsafe { SetEvent(self.0.raw()) };
    }

    fn reset(&self) {
        // SAFETY: as for `set`.
        let _ = unsafe { ResetEvent(self.0.raw()) };
    }
}

fn convert(status: &BATTERY_STATUS) -> Status {
    Status {
        power_online: status.PowerState & BATTERY_POWER_ON_LINE != 0,
        charging: status.PowerState & BATTERY_CHARGING != 0,
        discharging: status.PowerState & BATTERY_DISCHARGING != 0,
        critical: status.PowerState & BATTERY_CRITICAL != 0,
        capacity: (status.Capacity != BATTERY_UNKNOWN_CAPACITY).then_some(status.Capacity),
        voltage_mv: (status.Voltage != BATTERY_UNKNOWN_VOLTAGE).then_some(status.Voltage),
        // BATTERY_UNKNOWN_RATE is 0x8000_0000, i32::MIN once read as the signed field.
        rate: (status.Rate as u32 != BATTERY_UNKNOWN_RATE).then_some(status.Rate),
    }
}

fn error(e: io::Error) -> Error {
    if is_gone(&e) {
        Error::TagChanged
    } else {
        Error::Io(e)
    }
}

/// One synchronous IOCTL with a plain-data input and output.
fn ioctl<I, O>(device: &OwnedHandle, code: u32, input: &I, output: &mut O) -> io::Result<()> {
    let mut returned = 0u32;
    // SAFETY: `input` and `output` are live, properly sized values of plain-data types the
    // control code expects; their sizes are passed with them. The handle is synchronous, so
    // the call completes before the borrows end.
    unsafe {
        DeviceIoControl(
            device.raw(),
            code,
            Some((input as *const I).cast::<c_void>()),
            size_of::<I>() as u32,
            Some((output as *mut O).cast::<c_void>()),
            size_of::<O>() as u32,
            Some(&mut returned),
            None,
        )
    }?;
    Ok(())
}

/// The Win32 error code of `e`. Errors converted from `windows::core::Error` carry it as an
/// HRESULT (`0x8007xxxx`), others as the plain code.
fn win32(e: &io::Error) -> Option<WIN32_ERROR> {
    const FACILITY_WIN32: u32 = 0x8007_0000;
    e.raw_os_error().map(|code| {
        let code = code as u32;
        if code & 0xFFFF_0000 == FACILITY_WIN32 {
            WIN32_ERROR(code & 0xFFFF)
        } else {
            WIN32_ERROR(code)
        }
    })
}

/// The battery behind the tag is gone.
fn is_gone(e: &io::Error) -> bool {
    matches!(win32(e), Some(ERROR_FILE_NOT_FOUND | ERROR_NO_SUCH_DEVICE))
}

/// The driver does not answer this query.
fn is_unsupported(e: &io::Error) -> bool {
    matches!(win32(e), Some(ERROR_INVALID_FUNCTION | ERROR_NOT_SUPPORTED))
}

fn ascii(bytes: &[u8]) -> Option<String> {
    let text: String = bytes
        .iter()
        .take_while(|&&b| b != 0)
        .filter(|b| b.is_ascii_graphic() || **b == b' ')
        .map(|&b| char::from(b))
        .collect();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chemistry_codes_are_trimmed_ascii() {
        assert_eq!(ascii(b"LION").as_deref(), Some("LION"));
        assert_eq!(ascii(b"LiP ").as_deref(), Some("LiP"));
        assert_eq!(ascii(b"Li\0\0").as_deref(), Some("Li"));
        assert_eq!(ascii(b"\0\0\0\0"), None);
        assert_eq!(ascii(&[0xff, 0x01, b'A', 0]).as_deref(), Some("A"));
    }

    #[test]
    fn win32_codes_are_read_from_hresults_and_plain_codes() {
        let unsupported = io::Error::from(windows::core::Error::from(ERROR_INVALID_FUNCTION));
        assert!(is_unsupported(&unsupported));
        assert!(is_unsupported(&io::Error::from_raw_os_error(1)));
        assert!(is_gone(&io::Error::from_raw_os_error(2)));
        assert!(!is_gone(&io::Error::from_raw_os_error(5)));
        assert!(!is_unsupported(&io::Error::from_raw_os_error(5)));
    }

    #[test]
    fn power_state_flags_round_trip() {
        let status = Status {
            power_online: true,
            charging: true,
            discharging: false,
            critical: false,
            capacity: None,
            voltage_mv: None,
            rate: None,
        };
        assert_eq!(
            Battery::power_state_flags(&status),
            BATTERY_POWER_ON_LINE | BATTERY_CHARGING
        );
    }

    #[test]
    fn listing_batteries_does_not_fail() {
        // A desktop has none; a laptop has at least one. Either way the call succeeds.
        let paths = list().unwrap();
        assert!(paths.len() <= MAX_BATTERIES as usize);
        assert!(paths.iter().all(|p| !p.display().is_empty()));
    }

    fn first_battery() -> Option<Battery> {
        list().unwrap().iter().find_map(|p| Battery::open(p).ok())
    }

    /// A wait that nothing in a test run ends early: the current power state and a band the
    /// capacity cannot leave.
    fn unchanged(battery: &Battery) -> Wait {
        let now = battery.status().unwrap();
        Wait {
            timeout_ms: 0,
            power_state: Battery::power_state_flags(&now),
            low: 0,
            high: u32::MAX - 1,
        }
    }

    #[test]
    fn a_wait_ends_at_its_timeout_with_the_status() {
        let Some(battery) = first_battery() else {
            return;
        };
        let mut waiter = battery.waiter().unwrap();
        let cancel = Cancel::new().unwrap();
        let wait = Wait {
            timeout_ms: 300,
            ..unchanged(&battery)
        };
        let started = std::time::Instant::now();
        let status = waiter.wait(wait, &cancel).unwrap();
        let took = started.elapsed();
        assert!(status.is_some());
        assert!(took < std::time::Duration::from_secs(5), "took {took:?}");
    }

    #[test]
    fn a_cancelled_wait_returns_promptly() {
        let Some(battery) = first_battery() else {
            return;
        };
        let mut waiter = battery.waiter().unwrap();
        let cancel = std::sync::Arc::new(Cancel::new().unwrap());
        let wait = Wait {
            timeout_ms: Wait::FOREVER,
            ..unchanged(&battery)
        };
        let canceller = {
            let cancel = cancel.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(200));
                cancel.cancel();
            })
        };
        let started = std::time::Instant::now();
        // While charging the driver ends a wait on any change of its own status, which can
        // come before the cancel; such a wait is started again from the new status.
        let mut wait = wait;
        loop {
            match waiter.wait(wait, &cancel).unwrap() {
                None => break,
                Some(_) => {
                    assert!(started.elapsed() < std::time::Duration::from_secs(5));
                    wait = Wait {
                        timeout_ms: Wait::FOREVER,
                        ..unchanged(&battery)
                    };
                }
            }
        }
        canceller.join().unwrap();
        assert!(started.elapsed() < std::time::Duration::from_secs(5));

        // Still cancelled: the next wait returns at once.
        assert_eq!(waiter.wait(wait, &cancel).unwrap(), None);
        cancel.reset();
        let short = Wait {
            timeout_ms: 100,
            ..wait
        };
        assert!(waiter.wait(short, &cancel).unwrap().is_some());
    }

    #[test]
    fn every_listed_battery_opens_and_reports() {
        for path in list().unwrap() {
            let battery = match Battery::open(&path) {
                Ok(battery) => battery,
                Err(Error::Empty) => continue,
                Err(e) => panic!("cannot open a listed battery: {e}"),
            };
            assert_ne!(battery.tag(), 0);
            battery.information().unwrap();
            battery.status().unwrap();
        }
    }
}
