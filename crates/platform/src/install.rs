//! What a per-user install needs from Windows (docs/adr/0009-installer.md): values under
//! `HKEY_CURRENT_USER`, shell shortcuts, the processes running from a folder, and the
//! setup's own manifest. The install crate decides what goes where.

use std::ffi::c_void;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, WAIT_OBJECT_0, WIN32_ERROR};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize, IPersistFile,
};
use windows::Win32::System::LibraryLoader::{
    BeginUpdateResourceW, EndUpdateResourceW, UpdateResourceW,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ,
    REG_VALUE_TYPE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteKeyW,
    RegDeleteTreeW, RegGetValueW, RegSetValueExW,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    QueryFullProcessImageNameW, WaitForSingleObject,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Programs, IShellLinkW, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
    ShellLink,
};
use windows::core::{HSTRING, Interface, PCWSTR, PWSTR};

use crate::handle::OwnedHandle;

fn wide_path(path: &Path) -> HSTRING {
    HSTRING::from_wide(&path.as_os_str().encode_wide().collect::<Vec<u16>>())
}

fn win32(code: WIN32_ERROR) -> io::Result<()> {
    if code.is_ok() {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code.0 as i32))
    }
}

/// A key under `HKEY_CURRENT_USER`, opened for reading and writing; closed on drop.
#[derive(Debug)]
pub struct UserKey(HKEY);

impl UserKey {
    /// Opens `path`, creating it and its parents when missing.
    pub fn create(path: &str) -> io::Result<Self> {
        let mut key = HKEY::default();
        // SAFETY: a valid key path and out pointer; the handle is closed by `UserKey`.
        win32(unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                &HSTRING::from(path),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_READ | KEY_WRITE,
                None,
                &mut key,
                None,
            )
        })?;
        Ok(Self(key))
    }

    fn set(&self, name: Option<&str>, kind: REG_VALUE_TYPE, data: &[u8]) -> io::Result<()> {
        let name = name.map(HSTRING::from);
        let name = name.as_ref().map_or(PCWSTR::null(), |n| PCWSTR(n.as_ptr()));
        // SAFETY: the key is open for writing; the data slice is read within the call.
        win32(unsafe { RegSetValueExW(self.0, name, None, kind, Some(data)) })
    }

    /// Sets a string value; `None` is the key's default value.
    pub fn set_string(&self, name: Option<&str>, value: &str) -> io::Result<()> {
        let bytes: Vec<u8> = value
            .encode_utf16()
            .chain(Some(0))
            .flat_map(u16::to_le_bytes)
            .collect();
        self.set(name, REG_SZ, &bytes)
    }

    /// Sets a number value.
    pub fn set_number(&self, name: &str, value: u32) -> io::Result<()> {
        self.set(Some(name), REG_DWORD, &value.to_le_bytes())
    }
}

impl Drop for UserKey {
    fn drop(&mut self) {
        // SAFETY: the key came from RegCreateKeyExW and is closed once.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

/// A string value under `HKEY_CURRENT_USER\path`, if it is there.
pub fn read_string(path: &str, name: &str) -> Option<String> {
    let (path, name) = (HSTRING::from(path), HSTRING::from(name));
    let mut size = 0u32;
    // SAFETY: a size query: no buffer, the size comes back in `size`.
    let found = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &path,
            &name,
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        )
    };
    if found.is_err() || size > 64 * 1024 {
        return None;
    }
    let mut buffer = vec![0u16; (size as usize).div_ceil(2) + 1];
    let mut size = (buffer.len() * 2) as u32;
    // SAFETY: `buffer` is writable for `size` bytes.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &path,
            &name,
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast::<c_void>()),
            Some(&mut size),
        )
    }
    .ok()
    .ok()?;
    let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..len]))
}

/// A number value under `HKEY_CURRENT_USER\path`, if it is there.
pub fn read_number(path: &str, name: &str) -> Option<u32> {
    let mut value = 0u32;
    let mut size = 4u32;
    // SAFETY: four writable bytes, their size passed in.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(path),
            &HSTRING::from(name),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast::<c_void>()),
            Some(&mut size),
        )
    }
    .ok()
    .ok()
    .map(|()| value)
}

/// Deletes `HKEY_CURRENT_USER\path` with everything under it. A missing key is fine.
pub fn delete_key(path: &str) -> io::Result<()> {
    let wide = HSTRING::from(path);
    // SAFETY: a valid key path under the user's hive.
    let emptied = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &wide) };
    if emptied == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    win32(emptied)?;
    // SAFETY: as above; RegDeleteTreeW leaves the key itself.
    let deleted = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, &wide) };
    if deleted == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    win32(deleted)
}

/// A folder of the user's shell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Folder {
    /// The Start menu's Programs folder.
    StartMenu,
    /// The Desktop, wherever the user moved it.
    Desktop,
}

/// Where `folder` is.
pub fn folder(folder: Folder) -> io::Result<PathBuf> {
    let id = match folder {
        Folder::StartMenu => FOLDERID_Programs,
        Folder::Desktop => FOLDERID_Desktop,
    };
    // SAFETY: a known folder id; the returned string is freed below.
    let path: PWSTR = unsafe { SHGetKnownFolderPath(&id, KF_FLAG_DEFAULT, None) }?;
    // SAFETY: the shell returned a terminated string it allocated.
    let text = unsafe { path.to_hstring() };
    // SAFETY: the string came from the shell's allocator and is freed once.
    unsafe { CoTaskMemFree(Some(path.0 as *const c_void)) };
    Ok(PathBuf::from(text.to_os_string()))
}

struct Com;

impl Com {
    fn start() -> io::Result<Self> {
        // SAFETY: initializes COM on this thread; balanced by `drop`. S_FALSE (already
        // initialized) still needs the matching uninitialize.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok()?;
        Ok(Self)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: balances the successful CoInitializeEx in `start`.
        unsafe { CoUninitialize() };
    }
}

/// Creates or replaces the shortcut `link` to `target`, with its icon.
pub fn create_shortcut(link: &Path, target: &Path, description: &str) -> io::Result<()> {
    let _com = Com::start()?;
    // SAFETY: COM is initialized on this thread; the shell link object is released when
    // the interface is dropped.
    let shell_link: IShellLinkW =
        unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }?;
    let target_wide = wide_path(target);
    // SAFETY: the interface is live; the string outlives the call.
    unsafe { shell_link.SetPath(&target_wide) }?;
    if let Some(dir) = target.parent() {
        // SAFETY: as above.
        unsafe { shell_link.SetWorkingDirectory(&wide_path(dir)) }?;
    }
    // SAFETY: as above.
    unsafe { shell_link.SetIconLocation(&target_wide, 0) }?;
    // SAFETY: as above.
    unsafe { shell_link.SetDescription(&HSTRING::from(description)) }?;
    let file: IPersistFile = shell_link.cast()?;
    // SAFETY: the interface is live; the path outlives the call.
    unsafe { file.Save(&wide_path(link), true) }?;
    Ok(())
}

/// The processes, other than this one, whose executable is in `dir` or below it.
pub fn processes_in(dir: &Path) -> Vec<u32> {
    let own = std::process::id();
    let Ok(all) = crate::usage::processes() else {
        return Vec::new();
    };
    all.into_iter()
        .filter(|p| p.pid != own && p.name.to_ascii_lowercase().ends_with(".exe"))
        .filter(|p| exe_of(p.pid).is_some_and(|exe| is_under(&exe, dir)))
        .map(|p| p.pid)
        .collect()
}

fn is_under(path: &Path, dir: &Path) -> bool {
    let lower = |p: &Path| p.to_string_lossy().to_lowercase().replace('/', "\\");
    let (path, dir) = (lower(path), lower(dir));
    let dir = dir.trim_end_matches('\\');
    path.strip_prefix(dir)
        .is_some_and(|rest| rest.starts_with('\\'))
}

/// The full path of process `pid`'s executable.
pub fn exe_of(pid: u32) -> Option<PathBuf> {
    // SAFETY: plain call; the handle is owned below.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    // SAFETY: a valid handle nothing else closes.
    let process = unsafe { OwnedHandle::new(process) };
    let mut buffer = [0u16; 1024];
    let mut len = buffer.len() as u32;
    // SAFETY: `buffer` holds `len` characters; the length written comes back in `len`.
    unsafe {
        QueryFullProcessImageNameW(
            process.raw(),
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut len,
        )
    }
    .ok()?;
    Some(PathBuf::from(String::from_utf16_lossy(
        &buffer[..(len as usize).min(buffer.len())],
    )))
}

/// Waits up to `timeout` for process `pid` to exit. True when it has (or was gone).
pub fn wait_for_exit(pid: u32, timeout: Duration) -> bool {
    // SAFETY: plain call; the handle is owned below.
    let Ok(process) = (unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }) else {
        return true;
    };
    // SAFETY: a valid handle nothing else closes.
    let process = unsafe { OwnedHandle::new(process) };
    let ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX - 1);
    // SAFETY: a process handle opened with SYNCHRONIZE.
    let waited = unsafe { WaitForSingleObject(process.raw(), ms) };
    waited == WAIT_OBJECT_0
}

/// Replaces the application manifest of the executable `exe` with `xml`.
pub fn set_manifest(exe: &Path, xml: &str) -> io::Result<()> {
    // RT_MANIFEST is 24 and the application manifest's id is 1, both integer resources;
    // 0x0409 is the language the manifest was compiled with, so this replaces it.
    const RT_MANIFEST: usize = 24;
    const APPLICATION: usize = 1;
    // SAFETY: a valid path; the update handle is ended on every path below.
    let update = unsafe { BeginUpdateResourceW(&wide_path(exe), false) }?;
    // SAFETY: integer resource ids passed as pointers, as the API defines; the data
    // outlives the call.
    let written = unsafe {
        UpdateResourceW(
            update,
            PCWSTR(std::ptr::without_provenance(RT_MANIFEST)),
            PCWSTR(std::ptr::without_provenance(APPLICATION)),
            0x0409,
            Some(xml.as_ptr().cast::<c_void>()),
            xml.len() as u32,
        )
    };
    // SAFETY: the handle from BeginUpdateResourceW, ended once; discarded on failure.
    let ended = unsafe { EndUpdateResourceW(update, written.is_err()) };
    written?;
    ended?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_under_its_folder_only() {
        let dir = Path::new(r"C:\Users\a\AppData\Local\Programs\App");
        assert!(is_under(
            Path::new(r"c:\users\A\appdata\local\programs\app\app.exe"),
            dir
        ));
        assert!(is_under(
            Path::new(r"C:\Users\a\AppData\Local\Programs\App\sub\x.exe"),
            dir
        ));
        assert!(!is_under(
            Path::new(r"C:\Users\a\AppData\Local\Programs\App2\app.exe"),
            dir
        ));
        assert!(!is_under(dir, dir));
    }

    #[test]
    fn registry_values_round_trip_under_a_test_key() {
        let path = format!(r"Software\Litebrisk test {}", std::process::id());
        {
            let key = UserKey::create(&format!(r"{path}\inner")).unwrap();
            key.set_string(Some("Text"), "Ünïcode \\ path").unwrap();
            key.set_number("Number", 7).unwrap();
        }
        let inner = format!(r"{path}\inner");
        assert_eq!(
            read_string(&inner, "Text").as_deref(),
            Some("Ünïcode \\ path")
        );
        assert_eq!(read_number(&inner, "Number"), Some(7));
        assert_eq!(read_string(&inner, "Missing"), None);
        delete_key(&path).unwrap();
        assert_eq!(read_number(&inner, "Number"), None);
        delete_key(&path).unwrap();
    }

    #[test]
    fn known_folders_exist() {
        assert!(folder(Folder::StartMenu).unwrap().is_dir());
        assert!(folder(Folder::Desktop).unwrap().is_dir());
    }

    #[test]
    fn a_shortcut_is_written() {
        let dir = std::env::temp_dir().join(format!("litebrisk-link-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let link = dir.join("Test.lnk");
        let target = std::env::current_exe().unwrap();
        create_shortcut(&link, &target, "Test").unwrap();
        assert!(std::fs::metadata(&link).unwrap().len() > 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn this_process_is_not_counted_and_a_gone_one_has_exited() {
        let exe = std::env::current_exe().unwrap();
        assert!(!processes_in(exe.parent().unwrap()).contains(&std::process::id()));
        assert!(wait_for_exit(u32::MAX - 3, Duration::from_millis(10)));
    }
}
