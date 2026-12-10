use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::atomic;

/// A settings file larger than this is not one the app wrote.
const MAX_SIZE: u64 = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Closing the window hides it and keeps the app in the notification area
    /// (docs/adr/0005-tray.md).
    pub keep_in_tray: bool,
    /// A notification when a program keeps the laptop busy on battery
    /// (docs/adr/0004-app-usage.md).
    pub busy_notifications: bool,
    /// The level battery saver had before the switch turned it on for all of the time on
    /// battery, put back when it is turned off (docs/adr/0007-battery-saver.md).
    pub saver_level: Option<u32>,
    /// Once a day, ask GitHub whether a newer version is out (docs/adr/0010-updates.md).
    /// Off until the user turns it on.
    pub check_updates: bool,
    /// When the last check was made, in seconds since 1970.
    pub update_checked_at: Option<i64>,
    /// Keys this version does not know, kept so that saving does not drop what a newer
    /// version wrote.
    #[serde(flatten)]
    other: serde_json::Map<String, serde_json::Value>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            keep_in_tray: true,
            busy_notifications: true,
            saver_level: None,
            check_updates: false,
            update_checked_at: None,
            other: serde_json::Map::new(),
        }
    }
}

/// Settings as read at startup.
#[derive(Debug)]
pub struct Loaded {
    pub settings: Settings,
    /// Set when the file could not be used and defaults were loaded instead.
    pub problem: Option<SettingsProblem>,
}

/// Why the settings file was not used. The file itself is kept for the user.
#[derive(Debug, thiserror::Error)]
pub enum SettingsProblem {
    #[error(
        "Your settings could not be read, so the defaults are in use. The file was kept as {} \
         in the data folder. ({reason})",
        kept.file_name().unwrap_or_default().display()
    )]
    Invalid { reason: String, kept: PathBuf },
    #[error(
        "Your settings could not be read, so the defaults are in use. The file could not be set \
         aside ({error}), so changing a setting will replace it. ({reason})"
    )]
    InvalidNotMoved { reason: String, error: io::Error },
}

#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error("cannot read {}: {error}", path.display())]
    Read { path: PathBuf, error: io::Error },
    #[error("cannot save {}: {error}", path.display())]
    Write { path: PathBuf, error: io::Error },
}

impl Settings {
    /// Reads the settings file. A missing file gives the defaults. A file that is too large
    /// or not valid settings also gives the defaults, and is renamed to
    /// `settings.invalid.json` so that the next save does not overwrite it.
    pub fn load(path: &Path) -> Result<Loaded, SettingsError> {
        let read_error = |error| SettingsError::Read {
            path: path.to_path_buf(),
            error,
        };
        let file = match fs::File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Loaded {
                    settings: Settings::default(),
                    problem: None,
                });
            }
            Err(error) => return Err(read_error(error)),
        };
        let mut bytes = Vec::new();
        file.take(MAX_SIZE + 1)
            .read_to_end(&mut bytes)
            .map_err(read_error)?;
        let parsed = if bytes.len() as u64 > MAX_SIZE {
            Err(format!("larger than {} KB", MAX_SIZE / 1024))
        } else {
            serde_json::from_slice::<Settings>(&bytes).map_err(|e| e.to_string())
        };
        match parsed {
            Ok(settings) => Ok(Loaded {
                settings,
                problem: None,
            }),
            Err(reason) => {
                let kept = path.with_file_name("settings.invalid.json");
                let problem = match fs::rename(path, &kept) {
                    Ok(()) => SettingsProblem::Invalid { reason, kept },
                    Err(error) => SettingsProblem::InvalidNotMoved { reason, error },
                };
                Ok(Loaded {
                    settings: Settings::default(),
                    problem: Some(problem),
                })
            }
        }
    }
}

/// Saves settings from any thread, in the order they were changed.
///
/// Every change gets a generation number on the UI thread. Saves run in the background and
/// may finish in any order; a save older than the last one written is skipped, so a slow
/// write never replaces newer settings.
#[derive(Debug)]
pub struct SettingsWriter {
    path: PathBuf,
    written: Mutex<u64>,
}

impl SettingsWriter {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            written: Mutex::new(0),
        }
    }

    /// Writes `settings` unless a later generation is already on disk. Returns whether it
    /// wrote.
    pub fn save(&self, generation: u64, settings: &Settings) -> Result<bool, SettingsError> {
        let mut written = self
            .written
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if generation <= *written {
            return Ok(false);
        }
        let write_error = |error| SettingsError::Write {
            path: self.path.clone(),
            error,
        };
        let mut bytes = serde_json::to_vec_pretty(settings)
            .map_err(|e| write_error(io::Error::new(io::ErrorKind::InvalidData, e)))?;
        bytes.push(b'\n');
        atomic::write(&self.path, &bytes).map_err(write_error)?;
        *written = generation;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    fn quiet() -> Settings {
        Settings {
            keep_in_tray: false,
            busy_notifications: false,
            ..Settings::default()
        }
    }

    #[test]
    fn a_missing_file_gives_defaults() {
        let dir = TestDir::new();
        let loaded = Settings::load(&dir.path().join("settings.json")).unwrap();
        assert_eq!(loaded.settings, Settings::default());
        assert!(loaded.settings.keep_in_tray && loaded.settings.busy_notifications);
        assert!(loaded.problem.is_none());
    }

    #[test]
    fn saved_settings_load_back() {
        let dir = TestDir::new();
        let path = dir.path().join("settings.json");
        assert!(SettingsWriter::new(path.clone()).save(1, &quiet()).unwrap());
        assert_eq!(Settings::load(&path).unwrap().settings, quiet());
    }

    #[test]
    fn keys_from_a_newer_version_survive_a_save() {
        let dir = TestDir::new();
        let path = dir.path().join("settings.json");
        fs::write(&path, r#"{"keep_in_tray":true,"future_key":{"a":1}}"#).unwrap();
        let mut settings = Settings::load(&path).unwrap().settings;
        settings.keep_in_tray = false;
        SettingsWriter::new(path.clone())
            .save(1, &settings)
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(json["keep_in_tray"], false);
        assert_eq!(json["future_key"]["a"], 1);
    }

    #[test]
    fn missing_keys_take_their_defaults() {
        let dir = TestDir::new();
        let path = dir.path().join("settings.json");
        fs::write(&path, r#"{"keep_in_tray":false}"#).unwrap();
        let settings = Settings::load(&path).unwrap().settings;
        assert!(!settings.keep_in_tray);
        assert!(settings.busy_notifications);
    }

    #[test]
    fn an_invalid_file_is_kept_aside_and_defaults_are_used() {
        let dir = TestDir::new();
        let path = dir.path().join("settings.json");
        for bad in [&b"{not json"[..], br#"{"keep_in_tray":"yes"}"#, b"\xff\xfe"] {
            fs::write(&path, bad).unwrap();
            let loaded = Settings::load(&path).unwrap();
            assert_eq!(loaded.settings, Settings::default());
            let Some(SettingsProblem::Invalid { kept, .. }) = loaded.problem else {
                panic!("expected the file to be kept aside");
            };
            assert_eq!(fs::read(&kept).unwrap(), bad);
            assert!(!path.exists());
        }
    }

    #[test]
    fn an_oversized_file_is_kept_aside_without_parsing() {
        let dir = TestDir::new();
        let path = dir.path().join("settings.json");
        fs::write(&path, vec![b' '; (MAX_SIZE + 1) as usize]).unwrap();
        let loaded = Settings::load(&path).unwrap();
        assert!(matches!(
            loaded.problem,
            Some(SettingsProblem::Invalid { .. })
        ));
    }

    #[test]
    fn an_older_save_never_replaces_a_newer_one() {
        let dir = TestDir::new();
        let path = dir.path().join("settings.json");
        let writer = SettingsWriter::new(path.clone());
        assert!(writer.save(2, &quiet()).unwrap());
        assert!(!writer.save(1, &Settings::default()).unwrap());
        assert_eq!(Settings::load(&path).unwrap().settings, quiet());
    }

    #[test]
    fn concurrent_saves_end_with_the_newest() {
        let dir = TestDir::new();
        let path = dir.path().join("settings.json");
        let writer = std::sync::Arc::new(SettingsWriter::new(path.clone()));
        let threads: Vec<_> = (1..=16u64)
            .map(|generation| {
                let writer = writer.clone();
                std::thread::spawn(move || {
                    let settings = if generation == 16 {
                        quiet()
                    } else {
                        Settings::default()
                    };
                    writer.save(generation, &settings).unwrap();
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        assert_eq!(Settings::load(&path).unwrap().settings, quiet());
    }

    #[test]
    fn a_failed_save_can_be_retried() {
        let dir = TestDir::new();
        let path = dir.path().join("settings.json");
        fs::create_dir(&path).unwrap();
        let writer = SettingsWriter::new(path.clone());
        assert!(writer.save(1, &Settings::default()).is_err());
        fs::remove_dir(&path).unwrap();
        assert!(writer.save(1, &Settings::default()).unwrap());
    }
}
