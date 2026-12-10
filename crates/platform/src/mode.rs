//! The Windows 11 power mode: Best power efficiency, Balanced or Best performance, kept by
//! Windows separately for battery and AC (docs/adr/0006-power-mode.md).
//!
//! Changes are heard through the documented effective power mode notification. The mode
//! itself is read and written with two functions `powrprof.dll` exports without documenting
//! them; they are looked up at run time, and their absence makes the mode read-only.

use std::ffi::c_void;
use std::io;
use std::sync::OnceLock;

use windows::Win32::Foundation::{ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::Win32::System::Power::{
    EFFECTIVE_POWER_MODE, EFFECTIVE_POWER_MODE_V2, PowerGetActiveScheme, PowerReadACValueIndex,
    PowerRegisterForEffectivePowerModeNotifications,
    PowerUnregisterFromEffectivePowerModeNotifications,
};
use windows::Win32::System::SystemServices::{GUID_POWERSCHEME_PERSONALITY, NO_SUBGROUP_GUID};
use windows::core::{GUID, s, w};

const EFFICIENCY: GUID = GUID::from_u128(0x961cc777_2547_4f9d_8174_7d86181b8a7a);
const PERFORMANCE: GUID = GUID::from_u128(0xded574b5_45a0_4f42_8737_46345c09c238);
/// Windows reports Balanced as no overlay at all, or as one of these.
const BALANCED: [GUID; 3] = [
    GUID::zeroed(),
    GUID::from_u128(0x3af9b8d9_7c97_431d_ad78_34a8bfea439f),
    GUID::from_u128(0x381b4222_f694_41f0_9685_ff5bb260df2e),
];
/// The personality of a plan built on Balanced ("typical").
const PERSONALITY_BALANCED: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PowerMode {
    Efficiency,
    Balanced,
    Performance,
}

impl PowerMode {
    pub const ALL: [Self; 3] = [Self::Efficiency, Self::Balanced, Self::Performance];

    fn from_guid(guid: &GUID) -> Option<Self> {
        if *guid == EFFICIENCY {
            Some(Self::Efficiency)
        } else if *guid == PERFORMANCE {
            Some(Self::Performance)
        } else if BALANCED.contains(guid) {
            Some(Self::Balanced)
        } else {
            None
        }
    }

    fn guid(self) -> GUID {
        match self {
            Self::Efficiency => EFFICIENCY,
            // Windows writes the all-zero GUID for Balanced itself.
            Self::Balanced => BALANCED[0],
            Self::Performance => PERFORMANCE,
        }
    }
}

type GetOverlay = unsafe extern "system" fn(*mut GUID) -> u32;
type SetOverlay = unsafe extern "system" fn(*const GUID) -> u32;

struct Overlay {
    get: GetOverlay,
    set: SetOverlay,
}

/// The two functions, looked up once; `None` when this Windows does not have them.
fn overlay() -> Option<&'static Overlay> {
    static OVERLAY: OnceLock<Option<Overlay>> = OnceLock::new();
    OVERLAY
        .get_or_init(|| {
            // SAFETY: loads a system DLL from System32 only; the module stays loaded for the
            // life of the process, which the function pointers below rely on.
            let module =
                unsafe { LoadLibraryExW(w!("powrprof.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
                    .ok()?;
            // SAFETY: a static, NUL-terminated name.
            let get = unsafe { GetProcAddress(module, s!("PowerGetActualOverlayScheme")) }?;
            // SAFETY: as above.
            let set = unsafe { GetProcAddress(module, s!("PowerSetActiveOverlayScheme")) }?;
            Some(Overlay {
                // SAFETY: both take one GUID pointer and return a Win32 error code, as every
                // caller of them relies on; the module is never unloaded.
                get: unsafe {
                    std::mem::transmute::<unsafe extern "system" fn() -> isize, GetOverlay>(get)
                },
                // SAFETY: as above.
                set: unsafe {
                    std::mem::transmute::<unsafe extern "system" fn() -> isize, SetOverlay>(set)
                },
            })
        })
        .as_ref()
}

/// Whether the mode can be changed from here: the functions exist and the active plan is one
/// Windows shows the power mode for (Balanced, or a plan made from it).
pub fn can_change() -> bool {
    overlay().is_some() && plan_has_modes().unwrap_or(true)
}

fn plan_has_modes() -> io::Result<bool> {
    let mut scheme: *mut GUID = std::ptr::null_mut();
    // SAFETY: Windows allocates the GUID with LocalAlloc; it is freed below.
    check(unsafe { PowerGetActiveScheme(None, &mut scheme) })?;
    // SAFETY: on success `scheme` points to a GUID.
    let guid = unsafe { *scheme };
    // SAFETY: allocated by PowerGetActiveScheme with LocalAlloc and freed once.
    let _ = unsafe {
        windows::Win32::Foundation::LocalFree(Some(windows::Win32::Foundation::HLOCAL(
            scheme.cast(),
        )))
    };
    let mut personality = 0u32;
    // SAFETY: the GUIDs outlive the call and `personality` is writable.
    check(unsafe {
        PowerReadACValueIndex(
            None,
            Some(&guid),
            Some(&NO_SUBGROUP_GUID),
            Some(&GUID_POWERSCHEME_PERSONALITY),
            &mut personality,
        )
    })?;
    Ok(personality == PERSONALITY_BALANCED)
}

/// The mode for the power source in use. `Ok(None)` when Windows reports a mode this app does
/// not know; an error when it cannot be read here.
pub fn current() -> io::Result<Option<PowerMode>> {
    let overlay = overlay().ok_or_else(|| io::Error::from(io::ErrorKind::Unsupported))?;
    let mut guid = GUID::zeroed();
    // SAFETY: `guid` is writable for the call.
    check(WIN32_ERROR(unsafe { (overlay.get)(&mut guid) }))?;
    Ok(PowerMode::from_guid(&guid))
}

/// Sets the mode for the power source in use. Read it back with [`current`]: Windows may keep
/// another one.
pub fn set(mode: PowerMode) -> io::Result<()> {
    let overlay = overlay().ok_or_else(|| io::Error::from(io::ErrorKind::Unsupported))?;
    let guid = mode.guid();
    // SAFETY: `guid` outlives the call.
    check(WIN32_ERROR(unsafe { (overlay.set)(&guid) }))
}

/// The mode Windows applies in the end, battery saver and game mode included.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effective {
    BatterySaver,
    Efficiency,
    Balanced,
    Performance,
    /// Game mode, mixed reality, or a mode newer than this app.
    Other,
}

type Handler = Box<dyn Fn(Effective) + Send + Sync>;

/// Calls a handler whenever the effective mode changes, and once at the start; dropping it
/// unsubscribes.
pub struct ModeWatch {
    handle: *mut c_void,
    handler: Box<Handler>,
}

impl std::fmt::Debug for ModeWatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModeWatch").finish_non_exhaustive()
    }
}

// SAFETY: the handle is only passed back to the unregister call, which any thread may make;
// the handler is Send + Sync.
unsafe impl Send for ModeWatch {}

impl ModeWatch {
    /// `handler` runs on a system thread and must return quickly without panicking.
    pub fn start(handler: impl Fn(Effective) + Send + Sync + 'static) -> io::Result<Self> {
        let handler: Box<Handler> = Box::new(Box::new(handler));
        let mut handle = std::ptr::null_mut();
        let context: *const Handler = &*handler;
        // SAFETY: `context` points into a box that lives until the registration is undone in
        // `Drop`, which waits for callbacks in progress.
        unsafe {
            PowerRegisterForEffectivePowerModeNotifications(
                EFFECTIVE_POWER_MODE_V2,
                Some(callback),
                Some(context.cast()),
                &mut handle,
            )
        }?;
        Ok(Self { handle, handler })
    }
}

impl Drop for ModeWatch {
    fn drop(&mut self) {
        // SAFETY: the handle came from the register call and is unregistered once; the call
        // returns after callbacks in progress finish, so `handler` is freed after it.
        let _ = unsafe { PowerUnregisterFromEffectivePowerModeNotifications(self.handle) };
        let _ = &self.handler;
    }
}

unsafe extern "system" fn callback(mode: EFFECTIVE_POWER_MODE, context: *const c_void) {
    // SAFETY: `context` is the `Handler` registered in `ModeWatch::start`, alive until the
    // registration is undone.
    let handler = unsafe { &*context.cast::<Handler>() };
    let effective = match mode.0 {
        0 => Effective::BatterySaver,
        1 => Effective::Efficiency,
        2 => Effective::Balanced,
        3 | 4 => Effective::Performance,
        _ => Effective::Other,
    };
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handler(effective)));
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
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;

    #[test]
    fn modes_round_trip_their_guids() {
        for mode in PowerMode::ALL {
            assert_eq!(PowerMode::from_guid(&mode.guid()), Some(mode));
        }
        assert_eq!(
            PowerMode::from_guid(&BALANCED[2]),
            Some(PowerMode::Balanced)
        );
        assert_eq!(PowerMode::from_guid(&GUID::from_u128(1)), None);
    }

    #[test]
    fn the_mode_reads_and_the_watch_reports_at_once() {
        // Reading only: tests never change the mode of the machine they run on.
        assert!(overlay().is_some(), "powrprof has no overlay functions");
        current().unwrap();
        let _ = can_change();
        let (tx, rx) = mpsc::channel();
        let watch = ModeWatch::start(move |m| {
            let _ = tx.send(m);
        })
        .unwrap();
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        drop(watch);
    }

    /// Writes the mode already in use and reads it back: no change to the machine, but a
    /// write all the same, so it runs only with `--ignored`.
    #[test]
    #[ignore = "writes the power mode (the same value)"]
    fn writing_the_current_mode_reads_back() {
        let Some(mode) = current().unwrap() else {
            return;
        };
        set(mode).unwrap();
        assert_eq!(current().unwrap(), Some(mode));
    }
}
