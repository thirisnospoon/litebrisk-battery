//! The level at which battery saver turns on by itself, a setting of the active power plan
//! on battery. 100% keeps it on whenever the laptop runs on battery
//! (docs/adr/0007-battery-saver.md).

use std::io;

use windows::Win32::Foundation::{ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Power::{
    PowerReadDCValueIndex, PowerSetActiveScheme, PowerWriteDCValueIndex,
};
use windows::Win32::System::SystemServices::{
    GUID_ENERGY_SAVER_BATTERY_THRESHOLD, GUID_ENERGY_SAVER_SUBGROUP,
};

use crate::power::active_scheme;

/// The level that keeps battery saver on whenever the laptop runs on battery.
pub const ALWAYS: u32 = 100;
/// The level Windows ships with.
pub const DEFAULT: u32 = 20;

/// The level of the active plan, in percent.
pub fn level() -> io::Result<u32> {
    let scheme = active_scheme()?;
    let mut value = 0u32;
    // SAFETY: the GUIDs outlive the call and `value` is writable.
    check(WIN32_ERROR(unsafe {
        PowerReadDCValueIndex(
            None,
            Some(&scheme),
            Some(&GUID_ENERGY_SAVER_SUBGROUP),
            Some(&GUID_ENERGY_SAVER_BATTERY_THRESHOLD),
            &mut value,
        )
    }))?;
    Ok(value.min(100))
}

/// Writes the level to the active plan and has Windows apply it. Read it back with
/// [`level`].
pub fn set_level(percent: u32) -> io::Result<()> {
    let scheme = active_scheme()?;
    // SAFETY: the GUIDs outlive the call.
    check(WIN32_ERROR(unsafe {
        PowerWriteDCValueIndex(
            None,
            &scheme,
            Some(&GUID_ENERGY_SAVER_SUBGROUP),
            Some(&GUID_ENERGY_SAVER_BATTERY_THRESHOLD),
            percent.min(100),
        )
    }))?;
    // Setting the same plan active again is how Windows applies a changed value at once.
    // SAFETY: the GUID outlives the call.
    check(unsafe { PowerSetActiveScheme(None, Some(&scheme)) })
}

fn check(result: WIN32_ERROR) -> io::Result<()> {
    if result == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(result.0 as i32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_level_reads() {
        assert!(level().unwrap() <= 100);
    }

    /// Writes the level it read and reads it back: no change to the plan, but a write all
    /// the same, so it runs only with `--ignored`.
    #[test]
    #[ignore = "writes the battery saver level (the same value)"]
    fn writing_the_level_reads_back() {
        let before = level().unwrap();
        set_level(before).unwrap();
        assert_eq!(level().unwrap(), before);
    }
}
