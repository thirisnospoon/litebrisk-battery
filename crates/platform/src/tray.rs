//! A notification area ("tray") icon with a menu, on a thread of its own.
//!
//! The icon belongs to a hidden top-level window that exists only to receive the icon's
//! messages. It is a top-level window rather than a message-only one so that it hears
//! `TaskbarCreated` and puts the icon back after Explorer restarts. The thread sleeps in
//! `GetMessageW` and wakes only for the icon's own messages.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;

use windows::Win32::Foundation::{
    ERROR_CLASS_ALREADY_EXISTS, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_INFO, NIIF_RESPECT_QUIET_TIME,
    NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NIN_BALLOONUSERCLICK, NIN_SELECT,
    NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GWLP_USERDATA, GetMessageW, GetSystemMetrics, GetWindowLongPtrW, HICON,
    IDI_APPLICATION, IMAGE_ICON, LR_SHARED, LoadIconW, LoadImageW, MF_STRING, MSG, PostMessageW,
    PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SM_CXSMICON, SM_CYSMICON,
    SetForegroundWindow, SetWindowLongPtrW, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    TrackPopupMenu, TranslateMessage, WINDOW_EX_STYLE, WM_APP, WM_CLOSE, WM_CONTEXTMENU,
    WM_DESTROY, WM_NULL, WNDCLASSW, WS_OVERLAPPED,
};
use windows::core::{PCWSTR, w};

const CLASS: PCWSTR = w!("NotifyIconOwner");
const WM_ICON: u32 = WM_APP + 1;
const WM_TOOLTIP: u32 = WM_APP + 2;
const WM_BALLOON: u32 = WM_APP + 3;
/// A balloon's title holds 64 UTF-16 units and its text 256, NULs included.
const TITLE_UNITS: usize = 63;
const TEXT_UNITS: usize = 255;
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;
const ICON_ID: u32 = 1;
/// The tooltip holds 128 UTF-16 units, the terminating NUL included.
const TIP_UNITS: usize = 127;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayEvent {
    /// The icon was clicked, or selected with the keyboard.
    Activate,
    /// A menu item was chosen.
    Menu(u32),
    /// The notification last shown was clicked.
    Notification,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuItem {
    /// Not zero: zero means the menu was dismissed.
    pub id: u32,
    pub label: String,
}

/// The icon; dropping it removes the icon and ends its thread.
#[derive(Debug)]
pub struct Tray {
    window: isize,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

#[derive(Debug)]
struct Shared {
    tooltip: Mutex<String>,
    /// The notification waiting for the tray thread to show it: title and text.
    balloon: Mutex<Option<(String, String)>>,
    shown: AtomicBool,
}

struct State {
    on_event: Box<dyn Fn(TrayEvent) + Send>,
    menu: Vec<MenuItem>,
    shared: Arc<Shared>,
    taskbar_created: u32,
    /// The icon's handle as a number, so the state can move to the tray thread; it is a
    /// shared icon, valid for the life of the process.
    icon: isize,
}

impl Tray {
    /// Shows an icon with `tooltip`, calling `on_event` on the tray's thread when the user
    /// clicks it or picks an item from `menu`. Without a running Explorer the icon appears
    /// once Explorer starts.
    pub fn new(
        tooltip: &str,
        menu: Vec<MenuItem>,
        on_event: impl Fn(TrayEvent) + Send + 'static,
    ) -> io::Result<Self> {
        if menu.iter().any(|item| item.id == 0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "menu item ids must not be zero",
            ));
        }
        let shared = Arc::new(Shared {
            tooltip: Mutex::new(tooltip.to_string()),
            balloon: Mutex::new(None),
            shown: AtomicBool::new(false),
        });
        let state = State {
            on_event: Box::new(on_event),
            menu,
            shared: shared.clone(),
            taskbar_created: 0,
            icon: 0,
        };
        let (ready, started) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("tray".into())
            .spawn(move || run(state, &ready))?;
        let window = match started.recv() {
            Ok(Ok(window)) => window,
            Ok(Err(e)) => {
                let _ = thread.join();
                return Err(e);
            }
            Err(_) => {
                let _ = thread.join();
                return Err(io::Error::other("the tray thread ended during startup"));
            }
        };
        Ok(Self {
            window,
            shared,
            thread: Some(thread),
        })
    }

    /// Replaces the tooltip; text past 127 UTF-16 units is cut.
    pub fn set_tooltip(&self, text: &str) {
        if let Ok(mut tooltip) = self.shared.tooltip.lock() {
            *tooltip = text.to_string();
        }
        // SAFETY: the window lives until this value is dropped; posting to it is thread-safe.
        let _ = unsafe { PostMessageW(Some(self.hwnd()), WM_TOOLTIP, WPARAM(0), LPARAM(0)) };
    }

    /// Shows a notification from the icon; Windows 11 shows it as an ordinary notification
    /// under the app's name, and holds it back during Focus or a presentation. Text past the
    /// limits Windows sets is cut.
    pub fn notify(&self, title: &str, text: &str) {
        if let Ok(mut balloon) = self.shared.balloon.lock() {
            *balloon = Some((title.to_string(), text.to_string()));
        }
        // SAFETY: as in `set_tooltip`.
        let _ = unsafe { PostMessageW(Some(self.hwnd()), WM_BALLOON, WPARAM(0), LPARAM(0)) };
    }

    /// Whether the icon is in the notification area now.
    pub fn shown(&self) -> bool {
        self.shared.shown.load(Ordering::Acquire)
    }

    fn hwnd(&self) -> HWND {
        HWND(self.window as *mut _)
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        // SAFETY: as in `set_tooltip`. The window destroys itself and ends the thread's loop.
        let _ = unsafe { PostMessageW(Some(self.hwnd()), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(state: State, ready: &mpsc::Sender<io::Result<isize>>) {
    let window = match create_window(state) {
        Ok(window) => window,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    if ready.send(Ok(window.0 as isize)).is_err() {
        // SAFETY: the window was created on this thread and is destroyed once.
        let _ = unsafe { DestroyWindow(window) };
    }
    let mut msg = MSG::default();
    // SAFETY: `msg` is writable; the loop ends when WM_DESTROY posts WM_QUIT or on error (-1).
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
        // SAFETY: `msg` was filled by GetMessageW.
        let _ = unsafe { TranslateMessage(&msg) };
        // SAFETY: as above.
        unsafe { DispatchMessageW(&msg) };
    }
}

fn create_window(mut state: State) -> io::Result<HWND> {
    // SAFETY: the handle of this executable; nothing to free.
    let instance = unsafe { GetModuleHandleW(PCWSTR::null()) }?;
    let class = WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        hInstance: instance.into(),
        lpszClassName: CLASS,
        ..Default::default()
    };
    // SAFETY: `class` is filled in and its strings are static. A second tray in the same
    // process finds the class registered already, which is fine.
    if unsafe { RegisterClassW(&class) } == 0 {
        let e = io::Error::last_os_error();
        if e.raw_os_error() != Some(ERROR_CLASS_ALREADY_EXISTS.0 as i32) {
            return Err(e);
        }
    }
    state.icon = app_icon(instance.into()).0 as isize;
    // SAFETY: a static, NUL-terminated message name.
    state.taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    // SAFETY: the class is registered; the window is never shown.
    let window = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            PCWSTR::null(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )
    }?;
    let state = Box::into_raw(Box::new(state));
    // SAFETY: the window belongs to this thread; the pointer is taken back in WM_DESTROY.
    unsafe { SetWindowLongPtrW(window, GWLP_USERDATA, state as isize) };
    // SAFETY: `state` was just stored and nothing else touches it outside this thread.
    add_icon(window, unsafe { &*state });
    Ok(window)
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: GWLP_USERDATA holds the `State` set in `create_window`, or zero before that and
    // after WM_DESTROY; only this thread reads or writes it.
    let state = unsafe { GetWindowLongPtrW(window, GWLP_USERDATA) } as *mut State;
    if state.is_null() {
        // SAFETY: default handling for messages before the state exists.
        return unsafe { DefWindowProcW(window, message, wparam, lparam) };
    }
    // SAFETY: non-null, so it is the live `State` owned by this window.
    let state_ref = unsafe { &*state };
    match message {
        WM_ICON => {
            let event = (lparam.0 & 0xFFFF) as u32;
            match event {
                NIN_SELECT | NIN_KEYSELECT => (state_ref.on_event)(TrayEvent::Activate),
                NIN_BALLOONUSERCLICK => (state_ref.on_event)(TrayEvent::Notification),
                WM_CONTEXTMENU => {
                    let x = (wparam.0 & 0xFFFF) as u16 as i16 as i32;
                    let y = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
                    if let Some(id) = show_menu(window, &state_ref.menu, x, y) {
                        (state_ref.on_event)(TrayEvent::Menu(id));
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_TOOLTIP => {
            modify_tip(window, state_ref);
            LRESULT(0)
        }
        WM_BALLOON => {
            show_balloon(window, state_ref);
            LRESULT(0)
        }
        WM_CLOSE => {
            // SAFETY: the window belongs to this thread.
            let _ = unsafe { DestroyWindow(window) };
            LRESULT(0)
        }
        WM_DESTROY => {
            remove_icon(window, state_ref);
            // SAFETY: clearing the slot first means no later message sees the freed state.
            unsafe { SetWindowLongPtrW(window, GWLP_USERDATA, 0) };
            // SAFETY: the pointer came from Box::into_raw in `create_window` and is freed once.
            drop(unsafe { Box::from_raw(state) });
            // SAFETY: plain call; ends this thread's message loop.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        m if m == state_ref.taskbar_created && m != 0 => {
            add_icon(window, state_ref);
            LRESULT(0)
        }
        // SAFETY: default handling.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

fn icon_data(window: HWND, state: &State) -> NOTIFYICONDATAW {
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: ICON_ID,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
        uCallbackMessage: WM_ICON,
        ..Default::default()
    };
    data.hIcon = HICON(state.icon as *mut _);
    let tooltip = state
        .shared
        .tooltip
        .lock()
        .map(|t| t.clone())
        .unwrap_or_default();
    let units: Vec<u16> = tooltip.encode_utf16().take(TIP_UNITS).collect();
    data.szTip[..units.len()].copy_from_slice(&units);
    data
}

/// The executable's own icon, resource 1, which Explorer and the window show too, at the
/// small-icon size; the stock application icon when the executable has none.
fn app_icon(module: HINSTANCE) -> HICON {
    // SAFETY: plain call.
    let width = unsafe { GetSystemMetrics(SM_CXSMICON) };
    // SAFETY: plain call.
    let height = unsafe { GetSystemMetrics(SM_CYSMICON) };
    // SAFETY: a pointer with the value 1 is MAKEINTRESOURCE(1), an ordinal that is never read
    // through.
    // A shared icon is owned by the system and never freed by us.
    let own = unsafe {
        LoadImageW(
            Some(module),
            PCWSTR(std::ptr::without_provenance(1)),
            IMAGE_ICON,
            width,
            height,
            LR_SHARED,
        )
    };
    match own {
        Ok(handle) => HICON(handle.0),
        // SAFETY: a stock icon, shared and never freed.
        Err(_) => unsafe { LoadIconW(None, IDI_APPLICATION) }.unwrap_or_default(),
    }
}

fn add_icon(window: HWND, state: &State) {
    let mut data = icon_data(window, state);
    // SAFETY: `data` is a filled NOTIFYICONDATAW with its size set.
    let added = unsafe { Shell_NotifyIconW(NIM_ADD, &data) }.as_bool();
    if added {
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        // SAFETY: as above.
        let _ = unsafe { Shell_NotifyIconW(NIM_SETVERSION, &data) };
    }
    state.shared.shown.store(added, Ordering::Release);
}

fn modify_tip(window: HWND, state: &State) {
    let data = icon_data(window, state);
    // SAFETY: as in `add_icon`.
    let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
}

fn show_balloon(window: HWND, state: &State) {
    let Some((title, text)) = state.shared.balloon.lock().ok().and_then(|mut b| b.take()) else {
        return;
    };
    let mut data = icon_data(window, state);
    data.uFlags |= NIF_INFO;
    data.dwInfoFlags = NIIF_INFO | NIIF_RESPECT_QUIET_TIME;
    let title: Vec<u16> = title.encode_utf16().take(TITLE_UNITS).collect();
    data.szInfoTitle[..title.len()].copy_from_slice(&title);
    let text: Vec<u16> = text.encode_utf16().take(TEXT_UNITS).collect();
    data.szInfo[..text.len()].copy_from_slice(&text);
    // SAFETY: as in `add_icon`.
    let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
}

fn remove_icon(window: HWND, state: &State) {
    let data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: ICON_ID,
        ..Default::default()
    };
    // SAFETY: as in `add_icon`.
    let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &data) };
    state.shared.shown.store(false, Ordering::Release);
}

/// Shows the menu at the given screen point and returns the chosen id.
fn show_menu(window: HWND, items: &[MenuItem], x: i32, y: i32) -> Option<u32> {
    if items.is_empty() {
        return None;
    }
    // SAFETY: plain call; the menu is destroyed below.
    let menu = unsafe { CreatePopupMenu() }.ok()?;
    for item in items {
        let label: Vec<u16> = item.label.encode_utf16().chain(Some(0)).collect();
        // SAFETY: `label` is NUL-terminated and outlives the call; the menu copies it.
        let _ = unsafe { AppendMenuW(menu, MF_STRING, item.id as usize, PCWSTR(label.as_ptr())) };
    }
    // The menu closes when the user clicks elsewhere only if the owner is in the foreground.
    // SAFETY: the window belongs to this thread.
    let _ = unsafe { SetForegroundWindow(window) };
    // SAFETY: `menu` and `window` are live; TPM_RETURNCMD returns the chosen id instead of
    // posting it.
    let chosen = unsafe {
        TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            x,
            y,
            None,
            window,
            None,
        )
    }
    .0;
    // SAFETY: as documented for TrackPopupMenu: lets the menu close cleanly next time.
    let _ = unsafe { PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0)) };
    // SAFETY: the menu was created above and is destroyed once.
    let _ = unsafe { DestroyMenu(menu) };
    (chosen > 0).then_some(chosen as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zero_menu_id_is_refused() {
        let menu = vec![MenuItem {
            id: 0,
            label: "Open".into(),
        }];
        assert!(Tray::new("tip", menu, |_| {}).is_err());
    }

    #[test]
    fn a_tray_starts_updates_and_stops() {
        let tray = Tray::new("Battery", Vec::new(), |_| {}).unwrap();
        tray.set_tooltip(&"x".repeat(500));
        drop(tray);
    }
}
