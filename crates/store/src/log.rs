//! A small log in the data folder's `logs` directory, for finding out later what went wrong.
//!
//! Lines carry error classes and ids, never user content, keys or paths: callers pass only
//! such text. Each file is capped, and two older files are kept, so the log never takes more
//! than about 3 MB.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use domain::Timestamp;

const FILE: &str = "app.log";
const OLDER: [&str; 2] = ["app.1.log", "app.2.log"];
const MAX_FILE: u64 = 1024 * 1024;
/// Longer lines are cut, so one bad caller cannot fill the file.
const MAX_LINE: usize = 400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Info,
    Warn,
    Error,
}

#[derive(Debug)]
pub struct Log {
    dir: PathBuf,
    max_file: u64,
    file: Mutex<Option<(File, u64)>>,
}

impl Log {
    /// Opens the log in `dir`, creating it. Lines are appended; a few writes a session, so
    /// they are written at once from whichever thread logs.
    pub fn open(dir: &Path) -> io::Result<Self> {
        Self::with_limit(dir, MAX_FILE)
    }

    fn with_limit(dir: &Path, max_file: u64) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        let file = open_append(&dir.join(FILE))?;
        Ok(Self {
            dir: dir.to_path_buf(),
            max_file,
            file: Mutex::new(Some(file)),
        })
    }

    /// Writes one line. A log that cannot be written is not worth stopping the app for, so
    /// failures are dropped.
    pub fn write(&self, level: Level, message: &str) {
        let at = Timestamp::from_system(SystemTime::now())
            .map(Timestamp::utc_text)
            .unwrap_or_default();
        let level = match level {
            Level::Info => "INFO",
            Level::Warn => "WARN",
            Level::Error => "ERROR",
        };
        let line = format!("{at} {level} {}\n", clean(message));
        let Ok(mut slot) = self.file.lock() else {
            return;
        };
        if let Some((_, size)) = slot.as_ref()
            && size + line.len() as u64 > self.max_file
        {
            *slot = None;
            self.rotate();
            *slot = open_append(&self.dir.join(FILE)).ok();
        }
        if let Some((file, size)) = slot.as_mut()
            && file.write_all(line.as_bytes()).is_ok()
        {
            *size += line.len() as u64;
        }
    }

    fn rotate(&self) {
        let _ = fs::remove_file(self.dir.join(OLDER[1]));
        let _ = fs::rename(self.dir.join(OLDER[0]), self.dir.join(OLDER[1]));
        let _ = fs::rename(self.dir.join(FILE), self.dir.join(OLDER[0]));
    }
}

fn open_append(path: &Path) -> io::Result<(File, u64)> {
    let file = OpenOptions::new().create(true).append(true).open(path)?;
    let size = file.metadata()?.len();
    Ok((file, size))
}

/// One line of at most [`MAX_LINE`] bytes, cut at a character boundary, with control
/// characters replaced so a message cannot forge lines.
fn clean(message: &str) -> String {
    let mut out = String::with_capacity(message.len().min(MAX_LINE));
    for c in message.chars() {
        let c = if c.is_control() { ' ' } else { c };
        if out.len() + c.len_utf8() > MAX_LINE {
            break;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    fn read(dir: &Path, name: &str) -> String {
        fs::read_to_string(dir.join(name)).unwrap_or_default()
    }

    #[test]
    fn lines_are_appended_with_time_and_level() {
        let dir = TestDir::new();
        let log = Log::open(dir.path()).unwrap();
        log.write(Level::Info, "start");
        log.write(Level::Error, "database: damaged");
        drop(log);
        Log::open(dir.path()).unwrap().write(Level::Warn, "again");
        let text = read(dir.path(), FILE);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].ends_with("Z INFO start"), "{}", lines[0]);
        assert!(lines[1].ends_with(" ERROR database: damaged"));
        assert!(lines[2].ends_with(" WARN again"));
    }

    #[test]
    fn a_message_cannot_add_lines_or_grow_without_bound() {
        let dir = TestDir::new();
        let log = Log::open(dir.path()).unwrap();
        log.write(Level::Info, "one\nERROR forged\r\x1b[2J");
        log.write(Level::Info, &"é".repeat(1_000));
        let text = read(dir.path(), FILE);
        assert_eq!(text.lines().count(), 2);
        assert!(text.contains("one ERROR forged  [2J"));
        let long = text.lines().nth(1).unwrap();
        assert!(long.len() < MAX_LINE + 40);
        assert!(long.ends_with('é'));
    }

    #[test]
    fn full_files_rotate_and_only_two_older_ones_are_kept() {
        let dir = TestDir::new();
        let log = Log::with_limit(dir.path(), 200).unwrap();
        for i in 0..40 {
            log.write(Level::Info, &format!("line {i:02} {}", "x".repeat(40)));
        }
        let names: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names.len(), 3, "{names:?}");
        for name in [FILE, OLDER[0], OLDER[1]] {
            let size = fs::metadata(dir.path().join(name)).unwrap().len();
            assert!(size <= 200, "{name}: {size} bytes");
        }
        assert!(read(dir.path(), FILE).contains("line 39"));
        assert!(read(dir.path(), OLDER[0]).contains("line 3"));
    }

    #[test]
    fn a_folder_that_cannot_be_made_is_an_error() {
        let dir = TestDir::new();
        let blocker = dir.path().join("file");
        fs::write(&blocker, b"").unwrap();
        assert!(Log::open(&blocker.join("logs")).is_err());
    }
}
