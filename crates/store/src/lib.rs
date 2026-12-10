//! The data folder and the history database (docs/adr/0003-storage.md).

mod atomic;
mod db;
mod folder;
mod lock;
mod log;
mod settings;

pub use db::{Batch, ChargePoint, Db, DbError, Registered, StoredBattery, USAGE_KEPT};
pub use folder::{DataFolder, Environment, FolderError, Source};
pub use lock::{FolderLock, LockError};
pub use log::{Level, Log};
pub use settings::{Loaded, Settings, SettingsError, SettingsProblem, SettingsWriter};

#[cfg(test)]
pub(crate) mod test_dir {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A fresh directory under the system temp folder, removed when dropped.
    pub(crate) struct TestDir(PathBuf);

    impl TestDir {
        pub(crate) fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join("litebrisk-battery-store-tests")
                .join(format!("{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        pub(crate) fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}
