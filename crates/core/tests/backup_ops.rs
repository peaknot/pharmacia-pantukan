use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use chrono::{FixedOffset, NaiveDate, TimeZone, Utc};
use pharmacia_core::db::product::{create_product, list_products};
use pharmacia_core::db::stock::receive_stock_batch;
use pharmacia_core::db::{
    backup_to, create_manual_backup, default_backups_dir, ensure_daily_backup, open,
};
use pharmacia_core::money::{MarkupRate, PriceCents};
use pharmacia_core::product::{Category, NewProduct, ProductFilter, ProductStatus};
use pharmacia_core::stock::NewStockBatch;

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "pharmacia-backup-test-{}-{}-{n}",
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

fn cents(s: &str) -> PriceCents {
    PriceCents::try_from(s).unwrap()
}

fn pct(s: &str) -> MarkupRate {
    MarkupRate::try_from(s).unwrap()
}

fn new_misc_product(name: &str) -> NewProduct {
    NewProduct {
        name: name.to_owned(),
        size: None,
        markup: pct("25"),
        price_override: None,
        category: Category::Misc,
        status: ProductStatus::Active,
    }
}

#[test]
fn open_creates_missing_parent_directories_for_file_db() {
    let dir = TempDirGuard::new("open-nested");
    let db_path = dir.path().join("nested/shop/pharmacia.db");

    {
        let mut conn = open(&db_path).unwrap();
        create_product(&mut conn, new_misc_product("Alcohol")).unwrap();
    }

    let conn = open(&db_path).unwrap();
    let today = NaiveDate::from_ymd_opt(2026, 12, 13).unwrap();
    let products = list_products(&conn, &ProductFilter::default(), today).unwrap();
    assert_eq!(products.len(), 1);
    assert_eq!(products[0].product.name, "Alcohol");
}

#[test]
fn backup_to_creates_standalone_snapshot_under_wal_and_overwrites_atomically() {
    let dir = TempDirGuard::new("backup-wal");
    let db_path = dir.path().join("pharmacia.db");
    let backups_dir = default_backups_dir(&db_path);
    assert_eq!(backups_dir, dir.path().join("backups"));

    let mut conn = open(&db_path).unwrap();
    let prod = create_product(&mut conn, new_misc_product("Bandage")).unwrap();
    let today = NaiveDate::from_ymd_opt(2026, 12, 13).unwrap();
    receive_stock_batch(
        &mut conn,
        NewStockBatch {
            product_id: prod.id,
            qty_received: 10,
            total_cost: cents("50.00"),
            expiry: None,
            received_at: Utc.with_ymd_and_hms(2026, 12, 13, 10, 0, 0).unwrap(),
        },
    )
    .unwrap();

    let backup_path = backups_dir.join("snapshot.db");
    backup_to(&conn, &backup_path).unwrap();

    {
        let snap_conn = open(&backup_path).unwrap();
        let products = list_products(&snap_conn, &ProductFilter::default(), today).unwrap();
        assert_eq!(products.len(), 1);
        assert_eq!(products[0].product.name, "Bandage");
        assert_eq!(products[0].on_hand, 10);
    }

    create_product(&mut conn, new_misc_product("Gauze")).unwrap();
    backup_to(&conn, &backup_path).unwrap();

    let snap_conn = open(&backup_path).unwrap();
    let products = list_products(&snap_conn, &ProductFilter::default(), today).unwrap();
    assert_eq!(products.len(), 2);

    let has_tmp = fs::read_dir(&backups_dir)
        .unwrap()
        .filter_map(Result::ok)
        .any(|entry| entry.file_name().to_string_lossy().contains(".tmp."));
    assert!(!has_tmp, "temp backup files must be cleaned up");
}

#[test]
fn ensure_daily_backup_runs_once_per_day_prunes_oldest_daily_and_preserves_manual_and_pre() {
    let dir = TempDirGuard::new("daily-prune");
    let db_path = dir.path().join("pharmacia.db");
    let backups_dir = default_backups_dir(&db_path);

    let mut conn = open(&db_path).unwrap();
    create_product(&mut conn, new_misc_product("Cotton")).unwrap();

    let tz = FixedOffset::east_opt(8 * 3600).unwrap();
    let local_now = Utc
        .with_ymd_and_hms(2026, 12, 10, 1, 0, 0)
        .unwrap()
        .with_timezone(&tz);
    let manual_path = create_manual_backup(&conn, &backups_dir, local_now).unwrap();
    assert!(manual_path.exists());

    let pre_path = backups_dir.join("pharmacia-pre-v1-to-v2-20261101-000000Z.db");
    fs::write(&pre_path, b"pre-migration-placeholder").unwrap();

    let foreign_tmp = backups_dir.join(".pharmacia-daily-2026-11-01.db.tmp.999999999.0");
    fs::write(&foreign_tmp, b"stale-temp").unwrap();

    let d1 = NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
    let d2 = NaiveDate::from_ymd_opt(2026, 12, 11).unwrap();
    let d3 = NaiveDate::from_ymd_opt(2026, 12, 12).unwrap();
    let d4 = NaiveDate::from_ymd_opt(2026, 12, 13).unwrap();

    let first = ensure_daily_backup(&conn, &backups_dir, d1, 3).unwrap();
    assert_eq!(first, Some(backups_dir.join("pharmacia-daily-2026-12-10.db")));
    assert_eq!(ensure_daily_backup(&conn, &backups_dir, d1, 3).unwrap(), None);

    assert!(ensure_daily_backup(&conn, &backups_dir, d2, 3).unwrap().is_some());
    assert!(ensure_daily_backup(&conn, &backups_dir, d3, 3).unwrap().is_some());
    assert!(ensure_daily_backup(&conn, &backups_dir, d4, 3).unwrap().is_some());

    assert!(!backups_dir.join("pharmacia-daily-2026-12-10.db").exists());
    assert!(backups_dir.join("pharmacia-daily-2026-12-11.db").exists());
    assert!(backups_dir.join("pharmacia-daily-2026-12-12.db").exists());
    assert!(backups_dir.join("pharmacia-daily-2026-12-13.db").exists());
    assert!(!foreign_tmp.exists());
    assert!(manual_path.exists());
    assert!(pre_path.exists());
}

#[test]
fn create_manual_backup_uses_local_timestamp_and_disambiguates_same_second() {
    let dir = TempDirGuard::new("manual-disambiguate");
    let db_path = dir.path().join("pharmacia.db");
    let backups_dir = default_backups_dir(&db_path);

    let mut conn = open(&db_path).unwrap();
    create_product(&mut conn, new_misc_product("Syringe")).unwrap();

    let tz = FixedOffset::east_opt(8 * 3600).unwrap();
    let local_now = Utc
        .with_ymd_and_hms(2026, 12, 13, 13, 5, 9)
        .unwrap()
        .with_timezone(&tz);

    let p1 = create_manual_backup(&conn, &backups_dir, local_now).unwrap();
    let p2 = create_manual_backup(&conn, &backups_dir, local_now).unwrap();
    let p3 = create_manual_backup(&conn, &backups_dir, local_now).unwrap();

    assert_eq!(
        p1.file_name().unwrap().to_string_lossy(),
        "pharmacia-manual-2026-12-13-210509.db"
    );
    assert_eq!(
        p2.file_name().unwrap().to_string_lossy(),
        "pharmacia-manual-2026-12-13-210509-2.db"
    );
    assert_eq!(
        p3.file_name().unwrap().to_string_lossy(),
        "pharmacia-manual-2026-12-13-210509-3.db"
    );

    let today = NaiveDate::from_ymd_opt(2026, 12, 13).unwrap();
    for p in [&p1, &p2, &p3] {
        let snap = open(p).unwrap();
        assert_eq!(list_products(&snap, &ProductFilter::default(), today).unwrap().len(), 1);
    }
}
