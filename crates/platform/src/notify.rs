//! Power notifications delivered to a callback, without a window or a message loop.
//!
//! Windows calls the callback on a thread of its own, once with the current value right after
//! a setting is subscribed and then on every change.
//! <https://learn.microsoft.com/en-us/windows/win32/api/powersetting/nf-powersetting-powersettingregisternotification>

use std::ffi::c_void;
use std::io;
use std::mem::{offset_of, size_of};

use windows::Win32::Foundation::{ERROR_SUCCESS, HANDLE, WIN32_ERROR};
use windows::Win32::System::Power::{
    DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, HPOWERNOTIFY, POWERBROADCAST_SETTING,
    PowerRegisterSuspendResumeNotification, PowerSettingRegisterNotification,
    PowerSettingUnregisterNotification, PowerUnregisterSuspendResumeNotification,
};
use windows::Win32::System::SystemServices::{
    GUID_ACDC_POWER_SOURCE, GUID_ACTIVE_POWERSCHEME, GUID_BATTERY_PERCENTAGE_REMAINING,
    GUID_POWER_SAVING_STATUS,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DEVICE_NOTIFY_CALLBACK, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND,
    PBT_POWERSETTINGCHANGE,
};
use windows::core::GUID;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerSource {
    Ac,
    Battery,
    /// A short-term source such as a UPS.
    ShortTerm,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerEvent {
    Source(PowerSource),
    /// The charge of all batteries together, in percent.
    BatteryPercent(u8),
    BatterySaver(bool),
    ActiveScheme(GUID),
    /// The machine is about to sleep or hibernate.
    Suspend,
    /// The machine woke up, by itself or because of the user.
    Resume,
}

type Handler = Box<dyn Fn(PowerEvent) + Send + Sync>;

/// Live subscriptions; dropping it unsubscribes.
pub struct Subscription {
    settings: Vec<*mut c_void>,
    suspend_resume: *mut c_void,
    /// The parameters and the handler they point to. Freed only after every registration
    /// is gone, which also waits for callbacks in progress.
    context: Box<(DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, Handler)>,
}

impl std::fmt::Debug for Subscription {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Subscription")
            .field("settings", &self.settings.len())
            .finish_non_exhaustive()
    }
}

// SAFETY: the raw pointers are registration handles the system owns; they are only passed back
// to the unregister calls, which any thread may make. The handler is Send + Sync.
unsafe impl Send for Subscription {}

/// Calls `handler` on every power event until the returned value is dropped.
///
/// `handler` runs on a system thread, possibly on several at once, and must return quickly.
/// It must not panic: a panic cannot unwind into the system.
pub fn subscribe(handler: impl Fn(PowerEvent) + Send + Sync + 'static) -> io::Result<Subscription> {
    let mut context: Box<(DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, Handler)> = Box::new((
        DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS::default(),
        Box::new(handler),
    ));
    let handler_ptr: *const Handler = &context.1;
    context.0 = DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
        Callback: Some(callback),
        Context: handler_ptr.cast_mut().cast(),
    };
    let mut subscription = Subscription {
        settings: Vec::new(),
        suspend_resume: std::ptr::null_mut(),
        context,
    };
    let recipient = HANDLE((&raw const subscription.context.0).cast_mut().cast());

    for setting in [
        GUID_ACDC_POWER_SOURCE,
        GUID_BATTERY_PERCENTAGE_REMAINING,
        GUID_POWER_SAVING_STATUS,
        GUID_ACTIVE_POWERSCHEME,
    ] {
        let mut handle = std::ptr::null_mut();
        // SAFETY: `recipient` points to subscribe parameters inside `subscription.context`, a
        // box that stays put until every registration is undone in `Drop`.
        let result = unsafe {
            PowerSettingRegisterNotification(
                &setting,
                DEVICE_NOTIFY_CALLBACK,
                recipient,
                &mut handle,
            )
        };
        check(result)?;
        subscription.settings.push(handle);
    }
    let mut handle = std::ptr::null_mut();
    // SAFETY: as above.
    let result = unsafe {
        PowerRegisterSuspendResumeNotification(DEVICE_NOTIFY_CALLBACK, recipient, &mut handle)
    };
    check(result)?;
    subscription.suspend_resume = handle;
    Ok(subscription)
}

impl Drop for Subscription {
    fn drop(&mut self) {
        for handle in self.settings.drain(..) {
            // SAFETY: `handle` came from PowerSettingRegisterNotification and is released once.
            let _ = unsafe { PowerSettingUnregisterNotification(HPOWERNOTIFY(handle as isize)) };
        }
        if !self.suspend_resume.is_null() {
            // SAFETY: the handle came from PowerRegisterSuspendResumeNotification and is
            // released once.
            let _ = unsafe {
                PowerUnregisterSuspendResumeNotification(HPOWERNOTIFY(self.suspend_resume as isize))
            };
        }
        // `context` is dropped after this, when no callback can reach it any more.
    }
}

unsafe extern "system" fn callback(
    context: *const c_void,
    kind: u32,
    setting: *const c_void,
) -> u32 {
    // SAFETY: `context` is the handler inside the subscription's box, alive until every
    // registration is undone.
    let handler = unsafe { &*context.cast::<Handler>() };
    let event = match kind {
        PBT_APMSUSPEND => Some(PowerEvent::Suspend),
        PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => Some(PowerEvent::Resume),
        PBT_POWERSETTINGCHANGE if !setting.is_null() => {
            // SAFETY: for this kind the system passes a POWERBROADCAST_SETTING followed by
            // `DataLength` bytes of data; `read_setting` reads within that length only.
            unsafe { read_setting(setting.cast()) }
        }
        _ => None,
    };
    if let Some(event) = event {
        handler(event);
    }
    ERROR_SUCCESS.0
}

/// # Safety
///
/// `setting` must point to a POWERBROADCAST_SETTING whose data holds `DataLength` bytes.
unsafe fn read_setting(setting: *const POWERBROADCAST_SETTING) -> Option<PowerEvent> {
    let base = setting.cast::<u8>();
    let guid_at = base
        .wrapping_add(offset_of!(POWERBROADCAST_SETTING, PowerSetting))
        .cast::<GUID>();
    let length_at = base
        .wrapping_add(offset_of!(POWERBROADCAST_SETTING, DataLength))
        .cast::<u32>();
    let data_at = base.wrapping_add(offset_of!(POWERBROADCAST_SETTING, Data));
    // SAFETY: the caller guarantees the header is readable; the field may be unaligned.
    let guid = unsafe { guid_at.read_unaligned() };
    // SAFETY: as above.
    let length = unsafe { length_at.read_unaligned() } as usize;
    // SAFETY: the data starts at the `Data` field and holds `length` bytes (the caller's
    // promise); no more than 64 of them are read.
    let data = unsafe { std::slice::from_raw_parts(data_at, length.min(64)) };
    parse(&guid, data)
}

fn parse(setting: &GUID, data: &[u8]) -> Option<PowerEvent> {
    let dword = || -> Option<u32> {
        let bytes: [u8; 4] = data.get(..4)?.try_into().ok()?;
        Some(u32::from_le_bytes(bytes))
    };
    if *setting == GUID_ACDC_POWER_SOURCE {
        Some(PowerEvent::Source(match dword()? {
            0 => PowerSource::Ac,
            1 => PowerSource::Battery,
            2 => PowerSource::ShortTerm,
            _ => return None,
        }))
    } else if *setting == GUID_BATTERY_PERCENTAGE_REMAINING {
        let percent = dword()?;
        (percent <= 100).then_some(PowerEvent::BatteryPercent(percent as u8))
    } else if *setting == GUID_POWER_SAVING_STATUS {
        Some(PowerEvent::BatterySaver(dword()? != 0))
    } else if *setting == GUID_ACTIVE_POWERSCHEME {
        let bytes: [u8; 16] = data.get(..size_of::<GUID>())?.try_into().ok()?;
        Some(PowerEvent::ActiveScheme(GUID::from_u128(
            u128::from_be_bytes(guid_bytes_to_be(bytes)),
        )))
    } else {
        None
    }
}

/// A GUID as stored in memory (first three fields little-endian) to the big-endian order
/// `GUID::from_u128` takes.
fn guid_bytes_to_be(b: [u8; 16]) -> [u8; 16] {
    [
        b[3], b[2], b[1], b[0], b[5], b[4], b[7], b[6], b[8], b[9], b[10], b[11], b[12], b[13],
        b[14], b[15],
    ]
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
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn settings_parse() {
        assert_eq!(
            parse(&GUID_ACDC_POWER_SOURCE, &1u32.to_le_bytes()),
            Some(PowerEvent::Source(PowerSource::Battery))
        );
        assert_eq!(parse(&GUID_ACDC_POWER_SOURCE, &7u32.to_le_bytes()), None);
        assert_eq!(
            parse(&GUID_BATTERY_PERCENTAGE_REMAINING, &57u32.to_le_bytes()),
            Some(PowerEvent::BatteryPercent(57))
        );
        assert_eq!(
            parse(&GUID_BATTERY_PERCENTAGE_REMAINING, &101u32.to_le_bytes()),
            None
        );
        assert_eq!(parse(&GUID_POWER_SAVING_STATUS, &[1, 0]), None, "too short");
        assert_eq!(
            parse(&GUID_POWER_SAVING_STATUS, &1u32.to_le_bytes()),
            Some(PowerEvent::BatterySaver(true))
        );
        assert_eq!(parse(&GUID::zeroed(), &0u32.to_le_bytes()), None);
    }

    #[test]
    fn a_scheme_guid_reads_back_from_its_memory_layout() {
        let scheme = GUID::from_u128(0x381b4222_f694_41f0_9685_ff5bb260df2e);
        // SAFETY: GUID is 16 bytes of plain data.
        let bytes: [u8; 16] = unsafe { std::mem::transmute(scheme) };
        assert_eq!(
            parse(&GUID_ACTIVE_POWERSCHEME, &bytes),
            Some(PowerEvent::ActiveScheme(scheme))
        );
    }

    #[test]
    fn subscribing_delivers_the_current_values() {
        let (tx, rx) = mpsc::channel();
        let tx = std::sync::Mutex::new(tx);
        let subscription = subscribe(move |event| {
            if let Ok(tx) = tx.lock() {
                let _ = tx.send(event);
            }
        })
        .unwrap();
        let mut source = false;
        let mut scheme = false;
        while let Ok(event) = rx.recv_timeout(Duration::from_secs(5)) {
            match event {
                PowerEvent::Source(_) => source = true,
                PowerEvent::ActiveScheme(_) => scheme = true,
                _ => {}
            }
            if source && scheme {
                break;
            }
        }
        drop(subscription);
        assert!(source, "no initial power source notification");
        assert!(scheme, "no initial active scheme notification");
    }
}
