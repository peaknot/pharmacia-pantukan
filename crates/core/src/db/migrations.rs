use rusqlite::Connection;

use super::DbError;

const MIGRATIONS: &[&str] = &[include_str!("../../migrations/0001_init.sql")];

pub(super) fn migrate(conn: &mut Connection) -> Result<(), DbError> {
    let current: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    let supported = MIGRATIONS.len() as i64;

    if current > supported {
        return Err(DbError::SchemaTooNew {
            found: current,
            supported,
        });
    }

    for (i, sql) in MIGRATIONS.iter().enumerate().skip(current as usize) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", (i + 1) as i64)?;
        tx.commit()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_in_memory;

    #[test]
    fn migrations_apply_once() {
        let mut conn = open_in_memory().unwrap();

        let version: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(version, 1);

        let markup_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM eload_markup", [], |r| r.get(0))
            .unwrap();
        assert_eq!(markup_count, 2);

        // Running migrate again is a no-op.
        migrate(&mut conn).unwrap();
        let version_after: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(version_after, 1);
    }

    #[test]
    fn rejects_newer_schema() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "user_version", 99_i64).unwrap();

        let err = migrate(&mut conn).unwrap_err();

        assert!(matches!(
            err,
            DbError::SchemaTooNew {
                found: 99,
                supported: 1
            }
        ));
    }
}
