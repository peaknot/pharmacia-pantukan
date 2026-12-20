mod backup;
mod migrations;
mod query;
mod sql_types;

pub mod eload;
pub mod product;
pub mod refund;
pub mod sale;
pub mod stock;

pub use backup::{
    DEFAULT_DAILY_BACKUP_KEEP, backup_to, create_manual_backup, default_backups_dir,
    ensure_daily_backup,
};

use rusqlite::Connection;
use std::io;
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum DbError {
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("database file error at {}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("database path is not valid UTF-8: {}", .0.display())]
    NonUtf8Path(PathBuf),
    #[error("database schema version {found} is newer than supported version {supported}")]
    SchemaTooNew { found: i64, supported: i64 },
}

pub fn open(path: impl AsRef<Path>) -> Result<Connection, DbError> {
    let path = path.as_ref();
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|source| DbError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    let mut conn = Connection::open(path)?;
    configure(&mut conn)?;

    let schema_version = migrations::migrate_file(&mut conn, path, chrono::Utc::now())?;
    let path_str = path.display().to_string();
    tracing::info!(
        mode = "file",
        path = path_str.as_str(),
        schema_version,
        "database opened",
    );

    Ok(conn)
}

pub fn open_in_memory() -> Result<Connection, DbError> {
    let mut conn = Connection::open_in_memory()?;
    configure(&mut conn)?;

    let schema_version = migrations::migrate(&mut conn)?;
    tracing::info!(
        mode = "in_memory",
        path = ":memory:",
        schema_version,
        "database opened",
    );

    Ok(conn)
}

fn configure(conn: &mut Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        "PRAGMA foreign_keys = ON;
         PRAGMA journal_mode = WAL;
         PRAGMA synchronous = FULL;
         PRAGMA busy_timeout = 5000;",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("{prefix}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create temp test dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn open_configures_foreign_keys_wal_synchronous_full_and_busy_timeout() {
        let dir = TempDirGuard::new("pharmacia-db-pragmas");
        let db_path = dir.path().join("pragmas.db");
        let conn = open(&db_path).expect("open file db");

        let fk: i64 = conn
            .query_row("PRAGMA foreign_keys;", [], |r| r.get(0))
            .unwrap();
        let mode: String = conn
            .query_row("PRAGMA journal_mode;", [], |r| r.get(0))
            .unwrap();
        let sync: i64 = conn
            .query_row("PRAGMA synchronous;", [], |r| r.get(0))
            .unwrap();
        let timeout: i64 = conn
            .query_row("PRAGMA busy_timeout;", [], |r| r.get(0))
            .unwrap();

        assert_eq!(fk, 1);
        assert_eq!(mode.to_ascii_lowercase(), "wal");
        assert_eq!(sync, 2);
        assert_eq!(timeout, 5000);

        let mem = open_in_memory().expect("open in-memory db");
        let mem_fk: i64 = mem
            .query_row("PRAGMA foreign_keys;", [], |r| r.get(0))
            .unwrap();
        let mem_sync: i64 = mem
            .query_row("PRAGMA synchronous;", [], |r| r.get(0))
            .unwrap();
        let mem_timeout: i64 = mem
            .query_row("PRAGMA busy_timeout;", [], |r| r.get(0))
            .unwrap();

        assert_eq!(mem_fk, 1);
        assert_eq!(mem_sync, 2);
        assert_eq!(mem_timeout, 5000);
    }
}
