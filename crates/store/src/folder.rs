use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const FOLDER_NAME: &str = "Litebrisk Battery";
const OVERRIDE_VAR: &str = "LITEBRISK_BATTERY_DATA";
const PORTABLE_MARKER: &str = "portable";
const POINTER_FILE: &str = "location";
/// The pointer holds one path; anything larger is not a pointer.
const POINTER_MAX: u64 = 32 * 1024;

/// Where the places the data folder can come from are on this computer.
#[derive(Debug, Clone, Default)]
pub struct Environment {
    /// `LITEBRISK_BATTERY_DATA`, for development and tests.
    pub override_dir: Option<PathBuf>,
    /// The folder holding the executable, where a `portable` marker may sit.
    pub exe_dir: Option<PathBuf>,
    /// `%USERPROFILE%`.
    pub user_profile: Option<PathBuf>,
    /// `%LOCALAPPDATA%`, where the pointer to a moved folder lives.
    pub local_app_data: Option<PathBuf>,
}

impl Environment {
    pub fn current() -> Self {
        let var = |name: &str| {
            std::env::var_os(name)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        Self {
            override_dir: var(OVERRIDE_VAR),
            exe_dir: std::env::current_exe()
                .ok()
                .and_then(|exe| exe.parent().map(Path::to_path_buf)),
            user_profile: var("USERPROFILE"),
            local_app_data: var("LOCALAPPDATA"),
        }
    }
}

/// How the data folder was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Override,
    Portable,
    /// The user moved the folder; `%LOCALAPPDATA%\Litebrisk Battery\location` says where.
    Moved,
    Default,
}

#[derive(Debug, thiserror::Error)]
pub enum FolderError {
    #[error("{OVERRIDE_VAR} must be a full path")]
    RelativeOverride,
    #[error("the data folder was moved to {path}, which is not there now")]
    MovedFolderMissing { path: PathBuf },
    #[error("cannot read {pointer}: {error}")]
    PointerUnreadable { pointer: PathBuf, error: io::Error },
    #[error("{pointer} does not hold a full path to a folder")]
    PointerInvalid { pointer: PathBuf },
    #[error("USERPROFILE is not set, so there is no default place for the data folder")]
    NoProfile,
    #[error("{path} exists but is not a folder")]
    NotAFolder { path: PathBuf },
    #[error("cannot create {path}: {error}")]
    Create { path: PathBuf, error: io::Error },
}

/// The folder that holds everything the app stores.
#[derive(Debug, Clone)]
pub struct DataFolder {
    root: PathBuf,
    source: Source,
}

impl DataFolder {
    /// Finds the data folder: `LITEBRISK_BATTERY_DATA`, then a `portable` marker next to
    /// the executable, then the pointer left by a move, then
    /// `%USERPROFILE%\Litebrisk Battery`.
    ///
    /// The override, portable and default folders are created when missing. A moved folder
    /// is not: if its drive is gone the user decides what to do, and the app never starts
    /// over in an empty folder without saying so.
    pub fn resolve(env: &Environment) -> Result<Self, FolderError> {
        if let Some(dir) = &env.override_dir {
            if !dir.is_absolute() {
                return Err(FolderError::RelativeOverride);
            }
            return Self::create(dir.clone(), Source::Override);
        }
        if let Some(exe_dir) = &env.exe_dir
            && exe_dir.join(PORTABLE_MARKER).is_file()
        {
            return Self::create(exe_dir.join(FOLDER_NAME), Source::Portable);
        }
        if let Some(local) = &env.local_app_data {
            let pointer = local.join(FOLDER_NAME).join(POINTER_FILE);
            if let Some(path) = read_pointer(&pointer)? {
                return match fs::metadata(&path) {
                    Ok(meta) if meta.is_dir() => Ok(Self {
                        root: path,
                        source: Source::Moved,
                    }),
                    Ok(_) => Err(FolderError::NotAFolder { path }),
                    Err(_) => Err(FolderError::MovedFolderMissing { path }),
                };
            }
        }
        let profile = env.user_profile.as_ref().ok_or(FolderError::NoProfile)?;
        Self::create(profile.join(FOLDER_NAME), Source::Default)
    }

    /// Where the data folder is, found as `resolve` finds it but without creating anything:
    /// for the uninstaller, which says where the data stays and may delete it. Also the
    /// pointer file left by a move, when there is one.
    pub fn locate(env: &Environment) -> Option<(PathBuf, Option<PathBuf>)> {
        if let Some(dir) = &env.override_dir {
            return dir.is_absolute().then(|| (dir.clone(), None));
        }
        if let Some(exe_dir) = &env.exe_dir
            && exe_dir.join(PORTABLE_MARKER).is_file()
        {
            return Some((exe_dir.join(FOLDER_NAME), None));
        }
        if let Some(local) = &env.local_app_data {
            let pointer = local.join(FOLDER_NAME).join(POINTER_FILE);
            if let Ok(Some(path)) = read_pointer(&pointer) {
                return Some((path, Some(pointer)));
            }
        }
        env.user_profile
            .as_ref()
            .map(|profile| (profile.join(FOLDER_NAME), None))
    }

    fn create(root: PathBuf, source: Source) -> Result<Self, FolderError> {
        match fs::metadata(&root) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Err(FolderError::NotAFolder { path: root }),
            Err(_) => {
                fs::create_dir_all(&root).map_err(|error| FolderError::Create {
                    path: root.clone(),
                    error,
                })?;
            }
        }
        Ok(Self { root, source })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn source(&self) -> Source {
        self.source
    }

    pub fn database_file(&self) -> PathBuf {
        self.root.join("history.sqlite3")
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.root.join("logs")
    }

    pub fn settings_file(&self) -> PathBuf {
        self.root.join("settings.json")
    }
}

/// The path in the pointer file, or `None` when there is no pointer.
fn read_pointer(pointer: &Path) -> Result<Option<PathBuf>, FolderError> {
    let unreadable = |error| FolderError::PointerUnreadable {
        pointer: pointer.to_path_buf(),
        error,
    };
    let meta = match fs::metadata(pointer) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(unreadable(error)),
    };
    if !meta.is_file() || meta.len() > POINTER_MAX {
        return Err(FolderError::PointerInvalid {
            pointer: pointer.to_path_buf(),
        });
    }
    let text = fs::read_to_string(pointer).map_err(unreadable)?;
    let path = PathBuf::from(text.trim());
    if path.as_os_str().is_empty() || !path.is_absolute() {
        return Err(FolderError::PointerInvalid {
            pointer: pointer.to_path_buf(),
        });
    }
    Ok(Some(path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    fn env(dir: &TestDir) -> Environment {
        let exe_dir = dir.path().join("app");
        let profile = dir.path().join("profile");
        let local = dir.path().join("local");
        for d in [&exe_dir, &profile, &local] {
            fs::create_dir_all(d).unwrap();
        }
        Environment {
            override_dir: None,
            exe_dir: Some(exe_dir),
            user_profile: Some(profile),
            local_app_data: Some(local),
        }
    }

    fn write_pointer(env: &Environment, text: &str) {
        let dir = env.local_app_data.as_ref().unwrap().join(FOLDER_NAME);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(POINTER_FILE), text).unwrap();
    }

    #[test]
    fn defaults_to_the_profile_and_creates_the_folder() {
        let dir = TestDir::new();
        let env = env(&dir);
        let folder = DataFolder::resolve(&env).unwrap();
        assert_eq!(folder.source(), Source::Default);
        assert_eq!(folder.root(), env.user_profile.unwrap().join(FOLDER_NAME));
        assert!(folder.root().is_dir());
    }

    #[test]
    fn locating_creates_nothing_and_finds_a_moved_folder() {
        let dir = TestDir::new();
        let env = env(&dir);
        let default = env.user_profile.clone().unwrap().join(FOLDER_NAME);
        assert_eq!(DataFolder::locate(&env), Some((default.clone(), None)));
        assert!(!default.exists());

        let moved = dir.path().join("elsewhere");
        fs::create_dir_all(&moved).unwrap();
        write_pointer(&env, moved.to_str().unwrap());
        let pointer = env
            .local_app_data
            .clone()
            .unwrap()
            .join(FOLDER_NAME)
            .join(POINTER_FILE);
        assert_eq!(DataFolder::locate(&env), Some((moved, Some(pointer))));
    }

    #[test]
    fn the_override_wins() {
        let dir = TestDir::new();
        let mut env = env(&dir);
        let data = dir.path().join("dev data");
        env.override_dir = Some(data.clone());
        fs::write(env.exe_dir.as_ref().unwrap().join(PORTABLE_MARKER), "").unwrap();
        let folder = DataFolder::resolve(&env).unwrap();
        assert_eq!(
            (folder.root(), folder.source()),
            (data.as_path(), Source::Override)
        );
    }

    #[test]
    fn a_relative_override_is_refused() {
        let dir = TestDir::new();
        let mut env = env(&dir);
        env.override_dir = Some(PathBuf::from("data"));
        assert!(matches!(
            DataFolder::resolve(&env),
            Err(FolderError::RelativeOverride)
        ));
    }

    #[test]
    fn a_portable_marker_keeps_the_folder_next_to_the_executable() {
        let dir = TestDir::new();
        let env = env(&dir);
        let exe_dir = env.exe_dir.clone().unwrap();
        fs::write(exe_dir.join(PORTABLE_MARKER), "").unwrap();
        write_pointer(&env, "D:\\elsewhere");
        let folder = DataFolder::resolve(&env).unwrap();
        assert_eq!(folder.source(), Source::Portable);
        assert_eq!(folder.root(), exe_dir.join(FOLDER_NAME));
    }

    #[test]
    fn a_pointer_names_a_moved_folder() {
        let dir = TestDir::new();
        let env = env(&dir);
        let moved = dir.path().join("moved");
        fs::create_dir(&moved).unwrap();
        write_pointer(&env, &format!("{}\r\n", moved.display()));
        let folder = DataFolder::resolve(&env).unwrap();
        assert_eq!(
            (folder.root(), folder.source()),
            (moved.as_path(), Source::Moved)
        );
    }

    #[test]
    fn a_moved_folder_that_is_gone_is_an_error_not_a_fresh_start() {
        let dir = TestDir::new();
        let env = env(&dir);
        let gone = dir.path().join("unplugged drive");
        write_pointer(&env, &gone.display().to_string());
        assert!(matches!(
            DataFolder::resolve(&env),
            Err(FolderError::MovedFolderMissing { path }) if path == gone
        ));
        assert!(!gone.exists());
        assert!(!env.user_profile.unwrap().join(FOLDER_NAME).exists());
    }

    #[test]
    fn a_pointer_that_is_not_a_full_path_is_refused() {
        let dir = TestDir::new();
        let env = env(&dir);
        for text in ["", "  \n", "relative\\folder"] {
            write_pointer(&env, text);
            assert!(
                matches!(
                    DataFolder::resolve(&env),
                    Err(FolderError::PointerInvalid { .. })
                ),
                "{text:?}"
            );
        }
    }

    #[test]
    fn an_oversized_pointer_is_refused_without_reading_it() {
        let dir = TestDir::new();
        let env = env(&dir);
        write_pointer(&env, &"C:\\a".repeat(10_000));
        assert!(matches!(
            DataFolder::resolve(&env),
            Err(FolderError::PointerInvalid { .. })
        ));
    }

    #[test]
    fn a_file_in_place_of_the_folder_is_an_error() {
        let dir = TestDir::new();
        let env = env(&dir);
        fs::write(env.user_profile.as_ref().unwrap().join(FOLDER_NAME), "").unwrap();
        assert!(matches!(
            DataFolder::resolve(&env),
            Err(FolderError::NotAFolder { .. })
        ));
    }

    #[test]
    fn no_profile_is_an_error() {
        let dir = TestDir::new();
        let mut env = env(&dir);
        env.user_profile = None;
        assert!(matches!(
            DataFolder::resolve(&env),
            Err(FolderError::NoProfile)
        ));
    }
}
