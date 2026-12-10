//! The app's own top-level window: its title bar color and whether it can be seen.

use std::num::NonZeroIsize;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    IsIconic, IsWindowVisible, WM_NCDESTROY, WM_SHOWWINDOW, WM_SIZE, WM_WINDOWPOSCHANGED,
};
use windows::core::BOOL;

/// Draws the title bar of the top-level window `hwnd` dark or light.
///
/// Windows draws it from the system setting; an app that follows the setting itself must
/// still say which one it shows. Fails only if `hwnd` is not a window.
pub fn set_dark_title_bar(hwnd: NonZeroIsize, dark: bool) -> std::io::Result<()> {
    let value = BOOL::from(dark);
    // SAFETY: DwmSetWindowAttribute reads `size_of::<BOOL>()` bytes from `value`, which lives
    // for the call; an invalid `hwnd` makes it return an error, not misbehave.
    unsafe {
        DwmSetWindowAttribute(
            HWND(hwnd.get() as *mut _),
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&raw const value).cast(),
            size_of::<BOOL>() as u32,
        )
    }?;
    Ok(())
}

/// Any value unique to this module, so the subclass is told apart from others on the window.
const SUBCLASS_ID: usize = 0x4c42_7669;

struct Watch {
    on_change: Box<dyn Fn(bool)>,
    last: std::cell::Cell<Option<bool>>,
}

/// Tells when a window is shown or hidden, minimized or restored, while it is alive.
///
/// The callback runs on the window's thread, from inside its message handling: it should
/// note the change and return. Dropping the watch, on the window's thread, ends it.
pub struct VisibilityWatch {
    hwnd: HWND,
    watch: *mut Watch,
}

impl std::fmt::Debug for VisibilityWatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VisibilityWatch").finish_non_exhaustive()
    }
}

impl VisibilityWatch {
    /// Starts watching `hwnd`, a window of the calling thread. `on_change` is called with the
    /// current state at once and then on every change: `true` when the window is shown and
    /// not minimized.
    pub fn start(hwnd: NonZeroIsize, on_change: impl Fn(bool) + 'static) -> std::io::Result<Self> {
        let hwnd = HWND(hwnd.get() as *mut _);
        let watch = Box::into_raw(Box::new(Watch {
            on_change: Box::new(on_change),
            last: std::cell::Cell::new(None),
        }));
        // SAFETY: `watch` stays valid until the subclass is removed, here on failure, in
        // `Drop`, or in WM_NCDESTROY when the window goes first; only one of those frees it.
        let added =
            unsafe { SetWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID, watch as usize) };
        if !added.as_bool() {
            // SAFETY: the subclass was not added, so nothing else holds the pointer.
            drop(unsafe { Box::from_raw(watch) });
            return Err(std::io::Error::other("the window cannot be watched"));
        }
        // SAFETY: plain calls on a window handle.
        let shown =
            unsafe { IsWindowVisible(hwnd) }.as_bool() && !unsafe { IsIconic(hwnd) }.as_bool();
        // SAFETY: the subclass holds `watch` and runs on this thread only, so nothing else
        // uses it during this call.
        report(unsafe { &*watch }, shown);
        Ok(Self { hwnd, watch })
    }
}

impl Drop for VisibilityWatch {
    fn drop(&mut self) {
        // SAFETY: removes only this module's subclass. It fails when the window is gone, and
        // then WM_NCDESTROY has freed `watch` already.
        let removed = unsafe { RemoveWindowSubclass(self.hwnd, Some(subclass_proc), SUBCLASS_ID) };
        if removed.as_bool() {
            // SAFETY: the subclass is removed, so this is the only holder of the pointer.
            drop(unsafe { Box::from_raw(self.watch) });
        }
    }
}

fn report(watch: &Watch, shown: bool) {
    if watch.last.replace(Some(shown)) != Some(shown) {
        (watch.on_change)(shown);
    }
}

unsafe extern "system" fn subclass_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    // SAFETY: passes the message on to the window's own procedure, as a subclass must.
    let result = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
    let watch = data as *mut Watch;
    match message {
        // WM_SHOWWINDOW comes before the change, so its own flag says what it will be; the
        // others come after it.
        WM_SHOWWINDOW | WM_SIZE | WM_WINDOWPOSCHANGED => {
            let visible = if message == WM_SHOWWINDOW {
                wparam.0 != 0
            } else {
                // SAFETY: plain call on the window being handled.
                unsafe { IsWindowVisible(hwnd) }.as_bool()
            };
            // SAFETY: plain call on the window being handled.
            let shown = visible && !unsafe { IsIconic(hwnd) }.as_bool();
            // SAFETY: `watch` lives until the subclass is removed, which has not happened
            // while its procedure runs.
            report(unsafe { &*watch }, shown);
        }
        WM_NCDESTROY => {
            // SAFETY: the window's last message: remove the subclass and free what it held,
            // so that `Drop` finds it removed and frees nothing.
            unsafe {
                let _ = RemoveWindowSubclass(hwnd, Some(subclass_proc), id);
            }
            // SAFETY: the subclass is gone, so this is the only holder of the pointer.
            drop(unsafe { Box::from_raw(watch) });
        }
        _ => {}
    }
    result
}

/// Hides a top-level window, as when it is closed to the notification area.
pub fn hide(hwnd: NonZeroIsize) {
    // SAFETY: ShowWindow accepts any value; a stale handle fails without effect.
    let _ = unsafe {
        windows::Win32::UI::WindowsAndMessaging::ShowWindow(
            HWND(hwnd.get() as *mut _),
            windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
        )
    };
}

/// Shows a window hidden by [`hide`] or minimized, and brings it to the front. Windows lets
/// a process take the foreground right after the user clicked its notification icon.
pub fn restore(hwnd: NonZeroIsize) {
    use windows::Win32::UI::WindowsAndMessaging::{
        IsIconic, SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow,
    };
    let hwnd = HWND(hwnd.get() as *mut _);
    // SAFETY: as in `hide`.
    let minimized = unsafe { IsIconic(hwnd) }.as_bool();
    // SAFETY: as in `hide`.
    let _ = unsafe { ShowWindow(hwnd, if minimized { SW_RESTORE } else { SW_SHOW }) };
    // SAFETY: as in `hide`.
    let _ = unsafe { SetForegroundWindow(hwnd) };
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SW_HIDE, SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE, ShowWindow,
        WINDOW_EX_STYLE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_OVERLAPPEDWINDOW,
    };
    use windows::core::w;

    use super::*;

    #[test]
    fn a_handle_that_is_not_a_window_is_an_error() {
        let bogus = NonZeroIsize::new(0x7ffe_0001).unwrap();
        assert!(set_dark_title_bar(bogus, true).is_err());
        assert!(VisibilityWatch::start(bogus, |_| {}).is_err());
    }

    fn window() -> NonZeroIsize {
        // SAFETY: a plain hidden window of a system class, destroyed by the test.
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0),
                w!("STATIC"),
                w!(""),
                WS_OVERLAPPEDWINDOW,
                -32_000,
                -32_000,
                100,
                100,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap();
        NonZeroIsize::new(hwnd.0 as isize).unwrap()
    }

    fn show(hwnd: NonZeroIsize, how: windows::Win32::UI::WindowsAndMessaging::SHOW_WINDOW_CMD) {
        // SAFETY: a window this test created.
        let _ = unsafe { ShowWindow(HWND(hwnd.get() as *mut _), how) };
    }

    #[test]
    fn showing_minimizing_and_hiding_are_reported_once_each() {
        let hwnd = window();
        let seen = Rc::new(RefCell::new(Vec::new()));
        let log = seen.clone();
        let watch =
            VisibilityWatch::start(hwnd, move |shown| log.borrow_mut().push(shown)).unwrap();
        // Off screen and never activated, so nothing the user is doing changes.
        show(hwnd, SW_SHOWNOACTIVATE);
        show(hwnd, SW_SHOWNOACTIVATE);
        show(hwnd, SW_SHOWMINNOACTIVE);
        show(hwnd, SW_SHOWNOACTIVATE);
        show(hwnd, SW_HIDE);
        assert_eq!(*seen.borrow(), [false, true, false, true, false]);
        drop(watch);
        show(hwnd, SW_SHOWNOACTIVATE);
        assert_eq!(seen.borrow().len(), 5, "reported after the watch ended");
        // SAFETY: the window this test created.
        unsafe { DestroyWindow(HWND(hwnd.get() as *mut _)) }.unwrap();
    }

    #[test]
    fn a_window_destroyed_before_the_watch_ends_is_handled() {
        let hwnd = window();
        let watch = VisibilityWatch::start(hwnd, |_| {}).unwrap();
        // SAFETY: the window this test created.
        unsafe { DestroyWindow(HWND(hwnd.get() as *mut _)) }.unwrap();
        drop(watch);
    }
}
