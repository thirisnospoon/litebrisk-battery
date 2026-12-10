//! Installing the app for the current user, updating it in place and removing it
//! (docs/adr/0009-installer.md). The setup program drives these steps; the app reads
//! [`installed`] to know whether it can update itself.

pub mod payload;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use platform::install::{self as os, Folder, UserKey};

use crate::payload::Payload;

/// The product's names, in one place.
pub mod product {
    /// As shown in Windows: Apps & features, shortcuts, the setup window.
    pub const NAME: &str = "Litebrisk Battery";
    /// The app's executable.
    pub const EXE: &str = "litebrisk-battery.exe";
    /// The uninstaller in the install folder: the setup without its payload.
    pub const UNINSTALLER: &str = "uninstall.exe";
    /// Everything a release installs besides the uninstaller.
    pub const FILES: [&str; 4] = [
        EXE,
        "LICENSE-MIT",
        "LICENSE-APACHE",
        "THIRD-PARTY-NOTICES.txt",
    ];
    /// Where the source, releases and issues are.
    pub const REPOSITORY: &str = "https://github.com/thirisnospoon/litebrisk-battery";
}

const APP_KEY: &str = r"Software\Litebrisk Battery";
const UNINSTALL_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Litebrisk Battery";
const SHORTCUT: &str = "Litebrisk Battery.lnk";

/// Why a step failed, in words the setup shows.
#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    #[error("Cannot write {path}: {source}.")]
    Write { path: PathBuf, source: io::Error },
    #[error("Cannot register the app with Windows: {0}.")]
    Registry(io::Error),
    #[error("This setup is damaged: {0}. Download it again.")]
    Payload(String),
    #[error("Cannot delete {path}: {source}.")]
    Delete { path: PathBuf, source: io::Error },
}

/// What the user chose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub start_menu: bool,
    pub desktop: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            start_menu: true,
            desktop: false,
        }
    }
}

/// An install found in the registry whose executable is still there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    pub dir: PathBuf,
    pub version: String,
    pub options: Options,
}

/// `%LOCALAPPDATA%\Programs\Litebrisk Battery`.
pub fn default_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(|d| PathBuf::from(d).join("Programs").join(product::NAME))
}

/// The current install, if any.
pub fn installed() -> Option<Installed> {
    let dir = PathBuf::from(os::read_string(APP_KEY, "InstallDir")?);
    if !dir.join(product::EXE).is_file() {
        return None;
    }
    let flag =
        |name: &str, default: bool| os::read_number(APP_KEY, name).map_or(default, |v| v != 0);
    let defaults = Options::default();
    Some(Installed {
        version: os::read_string(APP_KEY, "Version").unwrap_or_default(),
        options: Options {
            start_menu: flag("StartMenu", defaults.start_menu),
            desktop: flag("Desktop", defaults.desktop),
        },
        dir,
    })
}

/// Whether `exe` is the installed app's executable.
pub fn is_installed_exe(exe: &Path) -> bool {
    installed().is_some_and(|i| same_path(&i.dir.join(product::EXE), exe))
}

fn same_path(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Processes running from `dir` (the app, most likely), which an install or uninstall
/// waits for.
pub fn running_in(dir: &Path) -> Vec<u32> {
    os::processes_in(dir)
}

fn side(dir: &Path, name: &str, suffix: &str) -> PathBuf {
    dir.join(format!("{name}.{suffix}"))
}

/// Puts every `<name>.new` in place of `<name>`, all or none: a failure puts back what was
/// already swapped.
fn swap_in(dir: &Path, names: &[&str]) -> Result<(), InstallError> {
    let mut done: Vec<&str> = Vec::new();
    let mut failure = None;
    for &name in names {
        let (target, new, old) = (
            dir.join(name),
            side(dir, name, "new"),
            side(dir, name, "old"),
        );
        let _ = fs::remove_file(&old);
        let had = target.exists();
        if had && let Err(source) = fs::rename(&target, &old) {
            failure = Some(InstallError::Write {
                path: target,
                source,
            });
            break;
        }
        if let Err(source) = fs::rename(&new, &target) {
            if had {
                let _ = fs::rename(&old, &target);
            }
            failure = Some(InstallError::Write {
                path: target,
                source,
            });
            break;
        }
        done.push(name);
    }
    if let Some(error) = failure {
        for name in done {
            let (target, old) = (dir.join(name), side(dir, name, "old"));
            if old.exists() {
                let _ = fs::remove_file(&target);
                let _ = fs::rename(&old, &target);
            }
        }
        for &name in names {
            let _ = fs::remove_file(side(dir, name, "new"));
        }
        return Err(error);
    }
    // An old file still open somewhere stays; the next install removes it first.
    for name in names {
        let _ = fs::remove_file(side(dir, name, "old"));
    }
    Ok(())
}

/// Installs or updates the app in `dir` from the setup `setup_exe` and its `payload`.
/// `report` gets the fraction done and the current step.
pub fn install(
    setup_exe: &Path,
    payload: &Payload,
    dir: &Path,
    version: &str,
    options: Options,
    report: &dyn Fn(f32, &str),
) -> Result<(), InstallError> {
    for name in product::FILES {
        if !payload.entries.iter().any(|e| e.name == name) {
            return Err(InstallError::Payload(format!("{name} is missing")));
        }
    }
    report(0.05, "Creating the folder");
    fs::create_dir_all(dir).map_err(|source| InstallError::Write {
        path: dir.to_path_buf(),
        source,
    })?;

    let total = payload.size().max(1) as f32;
    let mut copied = 0u64;
    let mut names: Vec<&str> = Vec::new();
    let mut result = Ok(());
    for name in product::FILES {
        let Some(entry) = payload.entries.iter().find(|e| e.name == name) else {
            continue;
        };
        report(
            0.1 + 0.6 * copied as f32 / total,
            &format!("Copying {name}"),
        );
        let new = side(dir, name, "new");
        if let Err(source) = payload::copy_range(setup_exe, entry.offset, entry.size, &new) {
            result = Err(InstallError::Write { path: new, source });
            break;
        }
        copied += entry.size;
        names.push(name);
    }
    if result.is_ok() {
        report(0.72, "Copying the uninstaller");
        let new = side(dir, product::UNINSTALLER, "new");
        match payload::copy_range(setup_exe, 0, payload.head, &new) {
            Ok(()) => names.push(product::UNINSTALLER),
            Err(source) => result = Err(InstallError::Write { path: new, source }),
        }
    }
    if let Err(error) = result {
        for name in product::FILES.iter().chain([&product::UNINSTALLER]) {
            let _ = fs::remove_file(side(dir, name, "new"));
        }
        return Err(error);
    }
    report(0.8, "Replacing the files");
    swap_in(dir, &names)?;

    report(0.88, "Registering with Windows");
    register(dir, version, options, copied + payload.head)?;
    report(0.95, "Creating shortcuts");
    shortcuts(dir, options)?;
    report(1.0, "Done");
    Ok(())
}

fn today() -> String {
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() / 86_400) as i64;
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}{month:02}{day:02}")
}

fn register(dir: &Path, version: &str, options: Options, size: u64) -> Result<(), InstallError> {
    let exe = dir.join(product::EXE).display().to_string();
    let uninstaller = dir.join(product::UNINSTALLER).display().to_string();
    let dir_text = dir.display().to_string();
    let write = || -> io::Result<()> {
        let app = UserKey::create(APP_KEY)?;
        app.set_string(Some("InstallDir"), &dir_text)?;
        app.set_string(Some("Version"), version)?;
        app.set_number("StartMenu", options.start_menu.into())?;
        app.set_number("Desktop", options.desktop.into())?;

        let entry = UserKey::create(UNINSTALL_KEY)?;
        entry.set_string(Some("DisplayName"), product::NAME)?;
        entry.set_string(Some("DisplayVersion"), version)?;
        entry.set_string(Some("Publisher"), "Litebrisk")?;
        entry.set_string(Some("DisplayIcon"), &format!("{exe},0"))?;
        entry.set_string(Some("InstallLocation"), &dir_text)?;
        entry.set_string(Some("UninstallString"), &format!("\"{uninstaller}\""))?;
        entry.set_string(
            Some("QuietUninstallString"),
            &format!("\"{uninstaller}\" --silent"),
        )?;
        entry.set_string(Some("ModifyPath"), &format!("\"{uninstaller}\" --modify"))?;
        entry.set_string(Some("URLInfoAbout"), product::REPOSITORY)?;
        entry.set_string(Some("HelpLink"), &format!("{}/issues", product::REPOSITORY))?;
        entry.set_string(Some("InstallDate"), &today())?;
        entry.set_number(
            "EstimatedSize",
            u32::try_from(size / 1024).unwrap_or(u32::MAX),
        )?;
        entry.set_number("NoRepair", 1)?;
        Ok(())
    };
    write().map_err(InstallError::Registry)
}

fn shortcut_paths() -> Vec<(Folder, PathBuf)> {
    [Folder::StartMenu, Folder::Desktop]
        .into_iter()
        .filter_map(|f| os::folder(f).ok().map(|dir| (f, dir.join(SHORTCUT))))
        .collect()
}

fn shortcuts(dir: &Path, options: Options) -> Result<(), InstallError> {
    let exe = dir.join(product::EXE);
    for (folder, link) in shortcut_paths() {
        let wanted = match folder {
            Folder::StartMenu => options.start_menu,
            Folder::Desktop => options.desktop,
        };
        if wanted {
            os::create_shortcut(&link, &exe, product::NAME).map_err(|source| {
                InstallError::Write {
                    path: link.clone(),
                    source,
                }
            })?;
        } else if link.exists() {
            fs::remove_file(&link).map_err(|source| InstallError::Delete {
                path: link.clone(),
                source,
            })?;
        }
    }
    Ok(())
}

/// Changes the shortcuts of the install in `dir`.
pub fn modify(dir: &Path, options: Options) -> Result<(), InstallError> {
    shortcuts(dir, options)?;
    let app = UserKey::create(APP_KEY).map_err(InstallError::Registry)?;
    app.set_number("StartMenu", options.start_menu.into())
        .and_then(|()| app.set_number("Desktop", options.desktop.into()))
        .map_err(InstallError::Registry)
}

/// Removes the install in `dir`: shortcuts, files, then the registry entries, so an
/// uninstall that stops halfway can be run again from Apps & features.
pub fn uninstall(dir: &Path, report: &dyn Fn(f32, &str)) -> Result<(), InstallError> {
    report(0.1, "Removing shortcuts");
    let mut first_error = None;
    for (_, link) in shortcut_paths() {
        if link.exists()
            && let Err(source) = fs::remove_file(&link)
        {
            first_error.get_or_insert(InstallError::Delete { path: link, source });
        }
    }
    report(0.3, "Removing files");
    let names = product::FILES.iter().chain([&product::UNINSTALLER]);
    for name in names {
        for path in [
            dir.join(name),
            side(dir, name, "new"),
            side(dir, name, "old"),
        ] {
            if path.exists()
                && let Err(source) = fs::remove_file(&path)
            {
                first_error.get_or_insert(InstallError::Delete { path, source });
            }
        }
    }
    // Only when empty: anything the user put there stays.
    let _ = fs::remove_dir(dir);
    report(0.8, "Removing the Windows entries");
    if let Err(source) = os::delete_key(UNINSTALL_KEY).and_then(|()| os::delete_key(APP_KEY)) {
        first_error.get_or_insert(InstallError::Registry(source));
    }
    report(1.0, "Done");
    first_error.map_or(Ok(()), Err)
}

/// Where the app keeps its data for the install in `dir`, and the pointer file a move
/// left, if any. Nothing is created.
pub fn data_folder(dir: &Path) -> Option<(PathBuf, Option<PathBuf>)> {
    let env = store::Environment {
        exe_dir: Some(dir.to_path_buf()),
        ..store::Environment::current()
    };
    store::DataFolder::locate(&env)
}

/// Whether `folder` looks like the app's data folder and nothing bigger: not a drive or
/// the profile, and holding at least one file the app makes.
fn looks_like_data(folder: &Path) -> bool {
    let profile = std::env::var_os("USERPROFILE").map(PathBuf::from);
    folder.parent().is_some()
        && folder.parent() != Some(Path::new(""))
        && profile.as_deref() != Some(folder)
        && ["settings.json", "history.sqlite3", "logs"]
            .iter()
            .any(|name| folder.join(name).exists())
}

/// Deletes the data folder and the pointer to it. Refuses a folder that does not look like
/// the app's.
pub fn delete_data(folder: &Path, pointer: Option<&Path>) -> Result<(), InstallError> {
    if folder.exists() {
        if !looks_like_data(folder) {
            return Err(InstallError::Delete {
                path: folder.to_path_buf(),
                source: io::Error::other("it does not look like Litebrisk Battery's data folder"),
            });
        }
        fs::remove_dir_all(folder).map_err(|source| InstallError::Delete {
            path: folder.to_path_buf(),
            source,
        })?;
    }
    if let Some(pointer) = pointer {
        let _ = fs::remove_file(pointer);
        if let Some(parent) = pointer.parent() {
            let _ = fs::remove_dir(parent);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);

    impl Dir {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("litebrisk-install-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn swapping_replaces_all_files() {
        let d = Dir::new("swap");
        for (name, old, new) in [("a.exe", "old a", "new a"), ("b.txt", "old b", "new b")] {
            fs::write(d.0.join(name), old).unwrap();
            fs::write(side(&d.0, name, "new"), new).unwrap();
        }
        fs::write(side(&d.0, "c.txt", "new"), "new c").unwrap();
        swap_in(&d.0, &["a.exe", "b.txt", "c.txt"]).unwrap();
        assert_eq!(fs::read_to_string(d.0.join("a.exe")).unwrap(), "new a");
        assert_eq!(fs::read_to_string(d.0.join("c.txt")).unwrap(), "new c");
        assert!(!side(&d.0, "a.exe", "old").exists());
        assert!(!side(&d.0, "a.exe", "new").exists());
    }

    #[test]
    fn a_failed_swap_puts_the_old_files_back() {
        let d = Dir::new("rollback");
        fs::write(d.0.join("a.exe"), "old a").unwrap();
        fs::write(side(&d.0, "a.exe", "new"), "new a").unwrap();
        fs::write(d.0.join("b.txt"), "old b").unwrap();
        // b.txt.new is missing: the second rename fails.
        let error = swap_in(&d.0, &["a.exe", "b.txt"]).unwrap_err();
        assert!(matches!(error, InstallError::Write { .. }));
        assert_eq!(fs::read_to_string(d.0.join("a.exe")).unwrap(), "old a");
        assert_eq!(fs::read_to_string(d.0.join("b.txt")).unwrap(), "old b");
        assert!(!side(&d.0, "a.exe", "new").exists());
    }

    #[test]
    fn a_payload_without_the_app_is_refused_before_anything_is_written() {
        let d = Dir::new("missing");
        let target = d.0.join("target");
        let payload = Payload {
            head: 0,
            entries: Vec::new(),
        };
        let error = install(
            &d.0.join("setup.exe"),
            &payload,
            &target,
            "1.0.0",
            Options::default(),
            &|_, _| {},
        )
        .unwrap_err();
        assert!(matches!(error, InstallError::Payload(_)));
        assert!(!target.exists());
    }

    #[test]
    fn only_a_data_folder_is_deleted() {
        let d = Dir::new("data");
        let data = d.0.join("Litebrisk Battery");
        fs::create_dir_all(data.join("logs")).unwrap();
        fs::write(data.join("settings.json"), "{}").unwrap();
        let other = d.0.join("Documents");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("thesis.docx"), "mine").unwrap();

        assert!(delete_data(&other, None).is_err());
        assert!(other.join("thesis.docx").exists());
        assert!(delete_data(Path::new("C:\\"), None).is_err());
        delete_data(&data, None).unwrap();
        assert!(!data.exists());
        delete_data(&data, None).unwrap();
    }

    #[test]
    fn today_is_a_date() {
        let t = today();
        assert_eq!(t.len(), 8);
        assert!(t.starts_with("20"));
        let month: u32 = t[4..6].parse().unwrap();
        let day: u32 = t[6..].parse().unwrap();
        assert!((1..=12).contains(&month) && (1..=31).contains(&day));
    }
}
