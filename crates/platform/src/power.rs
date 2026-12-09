//! The system power state and power schemes, read only.
//!
//! <https://learn.microsoft.com/en-us/windows/win32/power/power-management-functions>

use std::io;

use windows::Win32::Foundation::{
    ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS, HLOCAL, LocalFree, WIN32_ERROR,
};
use windows::Win32::System::Power::{
    ACCESS_SCHEME, GetSystemPowerStatus, PowerEnumerate, PowerGetActiveScheme,
    PowerReadACValueIndex, PowerReadDCValueIndex, PowerReadFriendlyName, SYSTEM_POWER_STATUS,
};
use windows::Win32::System::SystemServices::{
    GUID_HIBERNATE_TIMEOUT, GUID_PROCESSOR_PERF_BOOST_MODE, GUID_PROCESSOR_SETTINGS_SUBGROUP,
    GUID_PROCESSOR_THROTTLE_MAXIMUM, GUID_PROCESSOR_THROTTLE_MINIMUM, GUID_SLEEP_SUBGROUP,
    GUID_STANDBY_TIMEOUT, GUID_VIDEO_POWERDOWN_TIMEOUT, GUID_VIDEO_SUBGROUP,
};
use windows::core::GUID;

/// Processor energy performance preference, which `windows` does not carry.
const GUID_PROCESSOR_PERF_ENERGY_PREFERENCE: GUID =
    GUID::from_u128(0x36687f9e_e3a5_4dbf_b1dc_15eb381c6863);
/// More schemes than this means the enumeration is broken.
const MAX_SCHEMES: u32 = 64;
const MAX_NAME_BYTES: u32 = 1024;

/// The power state as Windows sums it up over all batteries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SystemStatus {
    /// `None` when Windows does not know.
    pub on_ac: Option<bool>,
    /// The machine reports no system battery.
    pub no_battery: bool,
    pub charging: bool,
    pub percent: Option<u8>,
    /// Battery saver is on.
    pub saver: bool,
    /// Windows' own estimate of the seconds left, on battery only.
    pub seconds_left: Option<u32>,
}

pub fn system_status() -> io::Result<SystemStatus> {
    let mut s = SYSTEM_POWER_STATUS::default();
    // SAFETY: `s` is a writable SYSTEM_POWER_STATUS.
    unsafe { GetSystemPowerStatus(&mut s) }?;
    Ok(SystemStatus {
        on_ac: match s.ACLineStatus {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        },
        no_battery: s.BatteryFlag != 255 && s.BatteryFlag & 128 != 0,
        charging: s.BatteryFlag != 255 && s.BatteryFlag & 8 != 0,
        percent: (s.BatteryLifePercent <= 100).then_some(s.BatteryLifePercent),
        saver: s.SystemStatusFlag == 1,
        seconds_left: (s.BatteryLifeTime != u32::MAX).then_some(s.BatteryLifeTime),
    })
}

/// A power scheme ("power plan").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scheme {
    pub guid: GUID,
    pub name: Option<String>,
}

pub fn active_scheme() -> io::Result<GUID> {
    let mut raw: *mut GUID = std::ptr::null_mut();
    // SAFETY: `raw` is a writable pointer; on success the API stores a LocalAlloc'd GUID in it,
    // and on failure it stores nothing, so a retry leaks nothing.
    check(retrying(|| unsafe { PowerGetActiveScheme(None, &mut raw) }))?;
    if raw.is_null() {
        return Err(io::Error::other("no active power scheme"));
    }
    // SAFETY: `raw` points to the GUID the API allocated; it is copied out before it is freed.
    let guid = unsafe { *raw };
    // SAFETY: `raw` came from LocalAlloc inside PowerGetActiveScheme and is freed once.
    unsafe { LocalFree(Some(HLOCAL(raw.cast()))) };
    Ok(guid)
}

pub fn schemes() -> io::Result<Vec<Scheme>> {
    let mut found = Vec::new();
    for index in 0..MAX_SCHEMES {
        let mut guid = GUID::zeroed();
        let result = retrying(|| {
            let mut size = size_of::<GUID>() as u32;
            // SAFETY: `guid` is a writable GUID and `size` holds its size in bytes.
            unsafe {
                PowerEnumerate(
                    None,
                    None,
                    None,
                    ACCESS_SCHEME,
                    index,
                    Some((&raw mut guid).cast::<u8>()),
                    &mut size,
                )
            }
        });
        if result == ERROR_NO_MORE_ITEMS {
            break;
        }
        check(result)?;
        found.push(Scheme {
            guid,
            name: friendly_name(&guid)?,
        });
    }
    Ok(found)
}

fn friendly_name(scheme: &GUID) -> io::Result<Option<String>> {
    let mut buffer = vec![0u8; MAX_NAME_BYTES as usize];
    let mut size = MAX_NAME_BYTES;
    let result = retrying(|| {
        size = MAX_NAME_BYTES;
        // SAFETY: `buffer` has `size` writable bytes; the scheme GUID outlives the call.
        unsafe {
            PowerReadFriendlyName(
                None,
                Some(scheme),
                None,
                None,
                Some(buffer.as_mut_ptr()),
                &mut size,
            )
        }
    });
    if result == ERROR_MORE_DATA {
        return Ok(None);
    }
    check(result)?;
    let units: Vec<u16> = buffer[..(size.min(MAX_NAME_BYTES) as usize)]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| u16::from_le_bytes(pair))
        .take_while(|&u| u != 0)
        .collect();
    let name = String::from_utf16_lossy(&units);
    Ok((!name.is_empty()).then_some(name))
}

/// A setting the profiles may change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    ProcessorMaximumPercent,
    ProcessorMinimumPercent,
    ProcessorBoostMode,
    ProcessorEnergyPreference,
    DisplayTimeoutSeconds,
    SleepTimeoutSeconds,
    HibernateTimeoutSeconds,
}

impl Setting {
    pub const ALL: [Setting; 7] = [
        Setting::ProcessorMaximumPercent,
        Setting::ProcessorMinimumPercent,
        Setting::ProcessorBoostMode,
        Setting::ProcessorEnergyPreference,
        Setting::DisplayTimeoutSeconds,
        Setting::SleepTimeoutSeconds,
        Setting::HibernateTimeoutSeconds,
    ];

    fn guids(self) -> (GUID, GUID) {
        match self {
            Setting::ProcessorMaximumPercent => (
                GUID_PROCESSOR_SETTINGS_SUBGROUP,
                GUID_PROCESSOR_THROTTLE_MAXIMUM,
            ),
            Setting::ProcessorMinimumPercent => (
                GUID_PROCESSOR_SETTINGS_SUBGROUP,
                GUID_PROCESSOR_THROTTLE_MINIMUM,
            ),
            Setting::ProcessorBoostMode => (
                GUID_PROCESSOR_SETTINGS_SUBGROUP,
                GUID_PROCESSOR_PERF_BOOST_MODE,
            ),
            Setting::ProcessorEnergyPreference => (
                GUID_PROCESSOR_SETTINGS_SUBGROUP,
                GUID_PROCESSOR_PERF_ENERGY_PREFERENCE,
            ),
            Setting::DisplayTimeoutSeconds => (GUID_VIDEO_SUBGROUP, GUID_VIDEO_POWERDOWN_TIMEOUT),
            Setting::SleepTimeoutSeconds => (GUID_SLEEP_SUBGROUP, GUID_STANDBY_TIMEOUT),
            Setting::HibernateTimeoutSeconds => (GUID_SLEEP_SUBGROUP, GUID_HIBERNATE_TIMEOUT),
        }
    }
}

/// A setting's value plugged in and on battery; `None` where the scheme has no value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AcDc {
    pub ac: Option<u32>,
    pub dc: Option<u32>,
}

pub fn read(scheme: &GUID, setting: Setting) -> io::Result<AcDc> {
    let (group, id) = setting.guids();
    let mut ac = 0u32;
    let mut dc = 0u32;
    let ac_result = retrying(|| {
        // SAFETY: the GUIDs outlive the call and `ac` is writable.
        unsafe { PowerReadACValueIndex(None, Some(scheme), Some(&group), Some(&id), &mut ac) }
    });
    let dc_result = retrying(|| {
        // SAFETY: as above, for `dc`.
        WIN32_ERROR(unsafe {
            PowerReadDCValueIndex(None, Some(scheme), Some(&group), Some(&id), &mut dc)
        })
    });
    Ok(AcDc {
        ac: present(ac_result, ac)?,
        dc: present(dc_result, dc)?,
    })
}

/// A value, `None` when the scheme or the machine does not have the setting.
fn present(result: WIN32_ERROR, value: u32) -> io::Result<Option<u32>> {
    const ERROR_FILE_NOT_FOUND: WIN32_ERROR = WIN32_ERROR(2);
    match result {
        ERROR_SUCCESS => Ok(Some(value)),
        ERROR_FILE_NOT_FOUND => Ok(None),
        other => Err(io::Error::from_raw_os_error(other.0 as i32)),
    }
}

/// Runs a power API call again when it fails with RPC_S_INVALID_BINDING. The power functions
/// talk to the power service over RPC; under concurrent use a call occasionally fails with
/// this error (seen about once in twenty test runs on the reference laptop) and succeeds when
/// repeated.
fn retrying(mut call: impl FnMut() -> WIN32_ERROR) -> WIN32_ERROR {
    const RPC_S_INVALID_BINDING: WIN32_ERROR = WIN32_ERROR(1702);
    const ATTEMPTS: u64 = 3;
    let mut attempt = 1;
    loop {
        let result = call();
        if result != RPC_S_INVALID_BINDING || attempt == ATTEMPTS {
            return result;
        }
        std::thread::sleep(std::time::Duration::from_millis(10 * attempt));
        attempt += 1;
    }
}

fn check(result: WIN32_ERROR) -> io::Result<()> {
    if result == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(result.0 as i32))
    }
}

/// A GUID as Windows writes it in `powercfg`, lowercase with dashes:
/// `381b4222-f694-41f0-9685-ff5bb260df2e`.
pub fn guid_text(guid: &GUID) -> String {
    let d = guid.data4;
    format!(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        guid.data1, guid.data2, guid.data3, d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guids_are_written_as_powercfg_writes_them() {
        let balanced = GUID::from_u128(0x381b4222_f694_41f0_9685_ff5bb260df2e);
        assert_eq!(guid_text(&balanced), "381b4222-f694-41f0-9685-ff5bb260df2e");
        assert_eq!(
            guid_text(&GUID::zeroed()),
            "00000000-0000-0000-0000-000000000000"
        );
    }

    #[test]
    fn system_status_reads() {
        let s = system_status().unwrap();
        assert!(s.percent.is_none_or(|p| p <= 100));
    }

    #[test]
    fn the_active_scheme_is_one_of_the_schemes() {
        let active = active_scheme().unwrap();
        let all = schemes().unwrap();
        assert!(!all.is_empty());
        assert!(all.iter().any(|s| s.guid == active));
    }

    #[test]
    fn every_setting_of_the_active_scheme_reads() {
        let active = active_scheme().unwrap();
        for setting in Setting::ALL {
            read(&active, setting).unwrap();
        }
    }
}
