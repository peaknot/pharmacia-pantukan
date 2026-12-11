mod migrations;
mod query;
mod sql_types;

pub mod eload;
pub mod product;
pub mod refund;
pub mod sale;
pub mod stock;

use rusqlite::Connection;
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum DbError {
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("database schema version {found} is newer than supported version {supported}")]
    SchemaTooNew { found: i64, supported: i64 },
}

pub fn open(path: impl AsRef<Path>) -> Result<Connection, DbError> {
    let mut conn = Connection::open(path)?;
    configure(&mut conn)?;

    migrations::migrate(&mut conn)?;

    Ok(conn)
}

pub fn open_in_memory() -> Result<Connection, DbError> {
    let mut conn = Connection::open_in_memory()?;
    configure(&mut conn)?;

    migrations::migrate(&mut conn)?;

    Ok(conn)
}

fn configure(conn: &mut Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        "PRAGMA foreign_keys = ON;
         PRAGMA journal_mode = WAL;
         PRAGMA busy_timeout = 5000;",
    )
}
