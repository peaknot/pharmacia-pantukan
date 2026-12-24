use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::Write;
use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::paths::lock_path_for_db;

#[derive(Debug, Error)]
pub enum LockError {
    #[error("another instance is already using {} (lock: {})", db_path.display(), lock_path.display())]
    AlreadyRunning {
        db_path: PathBuf,
        lock_path: PathBuf,
    },
    #[error("failed to acquire database lock {}: {source}", lock_path.display())]
    Io {
        lock_path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug)]
pub struct InstanceLock {
    _file: File,
    lock_path: PathBuf,
}

impl InstanceLock {
    pub fn acquire_for_db(db_path: &Path) -> Result<Self, LockError> {
        let lock_path = lock_path_for_db(db_path);
        if let Some(parent) = lock_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent).map_err(|source| LockError::Io {
                lock_path: lock_path.clone(),
                source,
            })?;
        }

        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|source| LockError::Io {
                lock_path: lock_path.clone(),
                source,
            })?;

        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                return Err(LockError::AlreadyRunning {
                    db_path: db_path.to_path_buf(),
                    lock_path,
                });
            }
            Err(TryLockError::Error(source)) => {
                return Err(LockError::Io { lock_path, source });
            }
        }

        let _ = file.set_len(0);
        let _ = writeln!(file, "pid={}", std::process::id());
        let _ = file.flush();

        Ok(Self {
            _file: file,
            lock_path,
        })
    }

    pub fn lock_path(&self) -> &Path {
        &self.lock_path
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(tag: &str) -> Self {
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "pharmacia-lock-test-{}-{}-{n}",
                tag,
                std::process::id()
            ));
            fs::create_dir_all(&dir).expect("create temp test dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn acquire_for_db_creates_parent_dirs_and_blocks_second_instance_on_same_db() {
        let dir = TempDirGuard::new("same-db");
        let db_path = dir.path().join("nested/pharmacia.db");

        let lock = InstanceLock::acquire_for_db(&db_path).unwrap();
        let expected_lock = dir.path().join("nested/pharmacia.db.lock");
        assert_eq!(lock.lock_path(), expected_lock.as_path());
        assert!(expected_lock.exists());

        let err = InstanceLock::acquire_for_db(&db_path).unwrap_err();
        match err {
            LockError::AlreadyRunning {
                db_path: err_db,
                lock_path: err_lock,
            } => {
                assert_eq!(err_db, db_path);
                assert_eq!(err_lock, expected_lock);
            }
            other => panic!("expected AlreadyRunning, got {other:?}"),
        }
    }

    #[test]
    fn different_db_paths_can_lock_simultaneously_and_drop_releases_lock() {
        let dir = TempDirGuard::new("separate-db");
        let db_a = dir.path().join("a.db");
        let db_b = dir.path().join("b.db");

        let lock_a = InstanceLock::acquire_for_db(&db_a).unwrap();
        let _lock_b = InstanceLock::acquire_for_db(&db_b).unwrap();

        drop(lock_a);
        let _reacquired_a = InstanceLock::acquire_for_db(&db_a).unwrap();
    }
}
