use std::path::Path;

use crate::db::{DbError, backup};
use chrono::{DateTime, Utc};
use rusqlite::Connection;

const MIGRATIONS: &[&str] = &[include_str!("../../migrations/0001_init.sql")];

pub(super) fn migrate(conn: &mut Connection) -> Result<i64, DbError> {
    migrate_with_list(conn, None, MIGRATIONS, Utc::now())
}

pub(super) fn migrate_file(
    conn: &mut Connection,
    db_path: &Path,
    now_utc: DateTime<Utc>,
) -> Result<i64, DbError> {
    migrate_with_list(conn, Some(db_path), MIGRATIONS, now_utc)
}

#[tracing::instrument(
    name = "schema_migration",
    skip_all,
    fields(
        db_path = db_path.map_or_else(|| ":memory:".to_owned(), |p| p.display().to_string()),
        version = tracing::field::Empty,
    ),
    err(Display),
)]
fn migrate_with_list(
    conn: &mut Connection,
    db_path: Option<&Path>,
    migrations: &[&str],
    now_utc: DateTime<Utc>,
) -> Result<i64, DbError> {
    let current: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    let supported = migrations.len() as i64;

    if current > supported {
        tracing::Span::current().record("version", current);
        return Err(DbError::SchemaTooNew {
            found: current,
            supported,
        });
    }

    if current > 0
        && current < supported
        && let Some(path) = db_path
    {
        tracing::Span::current().record("version", current + 1);
        backup::create_pre_migration_backup(conn, path, current, supported, now_utc)?;
    }

    for (i, sql) in migrations.iter().enumerate().skip(current as usize) {
        let version = (i + 1) as i64;
        tracing::Span::current().record("version", version);
        tracing::info!(version, "applying schema migration");

        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", version)?;
        tx.commit()?;
    }
    Ok(supported)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{backup, open_in_memory};
    use std::{env, fs, process, sync};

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

    struct TempDirGuard(std::path::PathBuf);

    impl TempDirGuard {
        fn new(tag: &str) -> Self {
            static COUNTER: sync::atomic::AtomicUsize = sync::atomic::AtomicUsize::new(0);
            let n = COUNTER.fetch_add(1, sync::atomic::Ordering::Relaxed);
            let dir = env::temp_dir().join(format!(
                "pharmacia-migration-test-{}-{}-{n}",
                tag,
                process::id()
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
    fn upgrading_existing_file_db_creates_pre_migration_backup_with_prior_schema_and_data() {
        use chrono::TimeZone;

        let dir = TempDirGuard::new("pre-backup");
        let db_path = dir.path().join("pharmacia.db");
        let mut conn = crate::db::open(&db_path).unwrap();

        assert!(
            !dir.path().join("backups").exists(),
            "fresh v0 -> v1 init must not create a pre-migration backup"
        );

        conn.execute(
            "INSERT INTO product (name, category, markup_bp) VALUES ('Alcohol', 'misc', 2500)",
            [],
        )
        .unwrap();

        let fixed_utc = Utc.with_ymd_and_hms(2026, 12, 13, 12, 0, 0).unwrap();
        let two_migrations = [MIGRATIONS[0], "ALTER TABLE product ADD COLUMN notes TEXT;"];
        migrate_with_list(&mut conn, Some(&db_path), &two_migrations, fixed_utc).unwrap();

        let version: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(version, 2);

        let backup_path = dir
            .path()
            .join("backups/pharmacia-pre-v1-to-v2-20261213-120000Z.db");
        assert!(
            backup_path.exists(),
            "expected pre-migration backup at {backup_path:?}"
        );

        let backup_conn = Connection::open(&backup_path).unwrap();
        let backup_version: i64 = backup_conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(backup_version, 1);

        let name: String = backup_conn
            .query_row("SELECT name FROM product", [], |r| r.get(0))
            .unwrap();
        assert_eq!(name, "Alcohol");
    }

    #[test]
    fn failed_pre_migration_backup_aborts_before_applying_new_migration() {
        use chrono::TimeZone;

        let dir = TempDirGuard::new("pre-backup-fail");
        let db_path = dir.path().join("pharmacia.db");
        let mut conn = crate::db::open(&db_path).unwrap();

        // Create a regular file at `backups` so creating the backups directory fails.
        fs::write(dir.path().join("backups"), b"not a directory").unwrap();

        let fixed_utc = Utc.with_ymd_and_hms(2026, 12, 13, 12, 0, 0).unwrap();
        let two_migrations = [MIGRATIONS[0], "ALTER TABLE product ADD COLUMN notes TEXT;"];
        let err =
            migrate_with_list(&mut conn, Some(&db_path), &two_migrations, fixed_utc).unwrap_err();
        assert!(matches!(err, DbError::Io { .. }), "unexpected error: {err}");

        let version: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(version, 1);

        let has_notes: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('product') WHERE name = 'notes')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!has_notes);
    }
}
