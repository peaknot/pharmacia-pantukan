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
         PRAGMA busy_timeout = 5000;",
    )
}
