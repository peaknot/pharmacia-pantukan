use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{fs, io, process};

use chrono::{DateTime, FixedOffset, NaiveDate, Utc};
use rusqlite::Connection;

use super::DbError;

pub const DEFAULT_DAILY_BACKUP_KEEP: usize = 30;
static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct DailyFile {
    date: NaiveDate,
    path: PathBuf,
}

fn io_err(path: &Path, source: io::Error) -> DbError {
    DbError::Io {
        path: path.to_path_buf(),
        source,
    }
}

pub fn default_backups_dir(db_path: &Path) -> PathBuf {
    const BACKUP_DIR: &str = "backups";
    if let Some(dir) = db_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        dir.join(BACKUP_DIR)
    } else {
        PathBuf::from(BACKUP_DIR)
    }
}

pub fn backup_to(conn: &Connection, dest: &Path) -> Result<(), DbError> {
    let file_name = dest.file_name().and_then(|n| n.to_str()).ok_or_else(|| {
        io_err(
            dest,
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "backup destination must have a valid UTF-8 file name",
            ),
        )
    })?;

    if let Some(parent) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|e| io_err(parent, e))?;
    }

    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(".{file_name}.tmp.{}.{seq}", process::id());
    let tmp_path = if let Some(dir) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
        dir.join(tmp_name)
    } else {
        PathBuf::from(tmp_name)
    };

    let tmp_str = tmp_path
        .to_str()
        .ok_or_else(|| DbError::NonUtf8Path(tmp_path.clone()))?;

    if tmp_path.exists() {
        let _ = fs::remove_file(&tmp_path);
    }

    if let Err(err) = conn.execute("VACUUM INTO ?1", [tmp_str]) {
        let _ = fs::remove_file(&tmp_path);
        return Err(DbError::Sqlite(err));
    }

    if let Err(err) = fs::rename(&tmp_path, dest) {
        let _ = fs::remove_file(&tmp_path);
        return Err(io_err(dest, err));
    }

    Ok(())
}

pub fn ensure_daily_backup(
    conn: &Connection,
    backups_dir: &Path,
    local_today: NaiveDate,
    keep: usize,
) -> Result<Option<PathBuf>, DbError> {
    fs::create_dir_all(backups_dir).map_err(|e| io_err(backups_dir, e))?;

    let target = backups_dir.join(format!("pharmacia-daily-{local_today}.db"));
    let created = if !target.exists() {
        backup_to(conn, &target)?;
        Some(target)
    } else {
        None
    };

    cleanup_and_prune_daily(backups_dir, keep)?;
    Ok(created)
}

fn cleanup_and_prune_daily(backups_dir: &Path, keep: usize) -> Result<(), DbError> {
    let own_tmp_marker = format!(".tmp.{}.", process::id());
    let mut daily_files: Vec<DailyFile> = Vec::new();

    let entries = fs::read_dir(backups_dir).map_err(|e| io_err(backups_dir, e))?;
    for entry in entries {
        let entry = entry.map_err(|e| io_err(backups_dir, e))?;
        let path = entry.path();

        if !path.is_file() {
            continue;
        }

        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };

        if name.starts_with(".pharmacia-")
            && name.contains(".tmp.")
            && !name.contains(&own_tmp_marker)
        {
            let _ = fs::remove_file(&path);
            continue;
        }

        if let Some(date_str) = name
            .strip_prefix("pharmacia-daily-")
            .and_then(|rest| rest.strip_suffix(".db"))
            && let Ok(date) = NaiveDate::parse_from_str(date_str, "%Y-%m-%d")
        {
            daily_files.push(DailyFile { date, path });
        }
    }

    daily_files.sort_by(|a, b| a.date.cmp(&b.date).then_with(|| a.path.cmp(&b.path)));

    if daily_files.len() > keep {
        let remove_count = daily_files.len() - keep;
        for df_old in daily_files.into_iter().take(remove_count) {
            fs::remove_file(&df_old.path).map_err(|e| io_err(&df_old.path, e))?;
        }
    }

    Ok(())
}

// NOTE: to be reviewed again
fn unique_backup_path(backups_dir: &Path, stem: &str) -> PathBuf {
    let first = backups_dir.join(format!("{stem}.db"));

    if !first.exists() {
        return first;
    }

    let mut suffix: u32 = 2;

    loop {
        let candidate = backups_dir.join(format!("{stem}-{suffix}.db"));
        if !candidate.exists() {
            return candidate;
        }
        suffix += 1;
    }
}

pub fn create_manual_backup(
    conn: &Connection,
    backups_dir: &Path,
    local_now: DateTime<FixedOffset>,
) -> Result<PathBuf, DbError> {
    fs::create_dir_all(backups_dir).map_err(|e| io_err(backups_dir, e))?;
    let stem = format!("pharmacia-manual-{}", local_now.format("%Y-%m-%d-%H%M%S"));
    let dest = unique_backup_path(backups_dir, &stem);

    backup_to(conn, &dest)?;

    Ok(dest)
}

// NOTE: provide data type for the version
pub(super) fn create_pre_migration_backup(
    conn: &Connection,
    db_path: &Path,
    from_version: i64,
    to_version: i64,
    now_utc: DateTime<Utc>,
) -> Result<PathBuf, DbError> {
    let backups_dir = default_backups_dir(db_path);
    fs::create_dir_all(&backups_dir).map_err(|e| io_err(&backups_dir, e))?;
    let stem = format!(
        "pharmacia-pre-v{from_version}-to-v{to_version}-{}",
        now_utc.format("%Y%m%d-%H%M%SZ")
    );
    let dest = unique_backup_path(&backups_dir, &stem);

    backup_to(conn, &dest)?;
    Ok(dest)
}
