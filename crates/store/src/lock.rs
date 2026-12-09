use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;

use crate::DataFolder;

/// ERROR_SHARING_VIOLATION: another process has the file open.
const SHARING_VIOLATION: i32 = 32;

/// Held while this copy of the app uses the data folder. Windows releases it when the
/// process ends, however it ends, so a crash never leaves the folder locked.
#[derive(Debug)]
pub struct FolderLock {
    _file: File,
}

#[derive(Debug, thiserror::Error)]
pub enum LockError {
    #[error("Litebrisk Battery is already running with this data folder")]
    InUse,
    #[error("cannot open the lock file in the data folder: {0}")]
    Io(io::Error),
}

impl FolderLock {
    pub fn acquire(folder: &DataFolder) -> Result<Self, LockError> {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .open(folder.root().join("app.lock"))
            .map(|file| Self { _file: file })
            .map_err(|error| match error.raw_os_error() {
                Some(SHARING_VIOLATION) => LockError::InUse,
                _ => LockError::Io(error),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Environment, test_dir::TestDir};

    #[test]
    fn one_holder_at_a_time() {
        let dir = TestDir::new();
        let folder = DataFolder::resolve(&Environment {
            override_dir: Some(dir.path().join("data")),
            ..Environment::default()
        })
        .unwrap();
        let first = FolderLock::acquire(&folder).unwrap();
        assert!(matches!(
            FolderLock::acquire(&folder),
            Err(LockError::InUse)
        ));
        drop(first);
        assert!(FolderLock::acquire(&folder).is_ok());
    }
}
