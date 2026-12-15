use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use chrono::{FixedOffset, NaiveDate, TimeZone, Utc};
use pharmacia_core::db::eload::{create_promo, set_markup, update_promo};
use pharmacia_core::db::product::{create_product, update_product};
use pharmacia_core::db::refund::create_refund;
use pharmacia_core::db::sale::{
    add_goods, add_load, cancel_sale, complete_sale, create_sale, pause_sale, remove_load,
    resolve_load, resume_sale,
};
use pharmacia_core::db::stock::{discard_expired_batch, receive_stock_batch};
use pharmacia_core::db::{
    DbError, create_manual_backup, default_backups_dir, ensure_daily_backup, open,
};
use pharmacia_core::eload::{LoadBrand, Network, NewPromo, PhoneNumber, PromoStatus};
use pharmacia_core::money::{MarkupRate, PriceCents};
use pharmacia_core::product::{Category, NewProduct, ProductId, ProductStatus};
use pharmacia_core::refund::{NewRefund, NewRefundLine};
use pharmacia_core::sale::{LoadKind, LoadOutcome, NewELoadLine};
use pharmacia_core::stock::NewStockBatch;
use tracing_subscriber::fmt::MakeWriter;

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "pharmacia-logging-test-{}-{}-{n}",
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

#[derive(Clone, Default)]
struct BufWriter(Arc<Mutex<Vec<u8>>>);

struct BufGuard(Arc<Mutex<Vec<u8>>>);

impl io::Write for BufGuard {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for BufWriter {
    type Writer = BufGuard;

    fn make_writer(&'a self) -> Self::Writer {
        BufGuard(Arc::clone(&self.0))
    }
}

fn capture_logs<F: FnOnce()>(f: F) -> String {
    let buf = BufWriter::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(buf.clone())
        .with_ansi(false)
        .without_time()
        .with_max_level(tracing::Level::TRACE)
        .finish();

    tracing::subscriber::with_default(subscriber, f);
    let bytes = buf.0.lock().unwrap().clone();
    String::from_utf8(bytes).unwrap()
}

fn cents(s: &str) -> PriceCents {
    PriceCents::try_from(s).unwrap()
}

fn pct(s: &str) -> MarkupRate {
    MarkupRate::try_from(s).unwrap()
}

#[test]
fn full_lifecycle_emits_structured_events_and_redacts_sensitive_fields() {
    let dir = TempDirGuard::new("full-lifecycle");
    let db_path = dir.path().join("pharmacia.db");
    let backups_dir = default_backups_dir(&db_path);

    let today = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
    let now_utc = Utc.with_ymd_and_hms(2026, 12, 14, 11, 30, 0).unwrap();
    let local_now = FixedOffset::east_opt(8 * 3600)
        .unwrap()
        .with_ymd_and_hms(2026, 12, 14, 19, 30, 0)
        .unwrap();

    let mut sale_debug = String::new();
    let logs = capture_logs(|| {
        let mut conn = open(&db_path).unwrap();

        let mut product = create_product(
            &mut conn,
            NewProduct {
                name: "Alcohol".to_owned(),
                size: Some("250ml".to_owned()),
                markup: pct("25"),
                price_override: None,
                category: Category::Misc,
                status: ProductStatus::Active,
            },
        )
        .unwrap();
        product.markup = pct("30");
        let product = update_product(&mut conn, product).unwrap();

        let _sellable_batch = receive_stock_batch(
            &mut conn,
            NewStockBatch {
                product_id: product.id,
                qty_received: 5,
                total_cost: cents("200.00"),
                expiry: Some(NaiveDate::from_ymd_opt(2027, 6, 1).unwrap()),
                received_at: now_utc,
            },
        )
        .unwrap();

        let expired_batch = receive_stock_batch(
            &mut conn,
            NewStockBatch {
                product_id: product.id,
                qty_received: 2,
                total_cost: cents("80.00"),
                expiry: Some(NaiveDate::from_ymd_opt(2026, 12, 1).unwrap()),
                received_at: now_utc,
            },
        )
        .unwrap();
        discard_expired_batch(&mut conn, expired_batch.id, now_utc, today).unwrap();

        set_markup(&mut conn, Network::Smart, pct("4")).unwrap();
        let mut promo = create_promo(
            &mut conn,
            NewPromo {
                brand: LoadBrand::Smart,
                code: "GIGA50".to_owned(),
                description: Some("2GB data".to_owned()),
                load_amount: cents("50.00"),
                status: PromoStatus::Active,
            },
        )
        .unwrap();
        promo.code = "GIGA99".to_owned();
        let promo = update_promo(&mut conn, promo).unwrap();

        let sale = create_sale(&mut conn, now_utc).unwrap();
        add_goods(&mut conn, sale.id, product.id, 2, today).unwrap();
        pause_sale(&mut conn, sale.id).unwrap();
        resume_sale(&mut conn, sale.id).unwrap();

        let phone = PhoneNumber::parse("09171234567").unwrap();
        let with_temp_load = add_load(
            &mut conn,
            sale.id,
            NewELoadLine {
                brand: LoadBrand::Smart,
                kind: LoadKind::Regular {
                    amount: cents("50.00"),
                },
                recipient: phone.clone(),
            },
        )
        .unwrap();
        let temp_line_id = with_temp_load.loads[0].id;
        remove_load(&mut conn, sale.id, temp_line_id).unwrap();

        let with_promo_load = add_load(
            &mut conn,
            sale.id,
            NewELoadLine {
                brand: LoadBrand::Smart,
                kind: LoadKind::Promo(promo.id),
                recipient: phone,
            },
        )
        .unwrap();
        sale_debug = format!("{with_promo_load:?}");

        let promo_line_id = with_promo_load.loads[0].id;
        resolve_load(
            &mut conn,
            sale.id,
            promo_line_id,
            LoadOutcome::Sent {
                reference: Some("CARRIER-REF-98765".to_owned()),
            },
            now_utc,
        )
        .unwrap();
        let completed = complete_sale(&mut conn, sale.id, now_utc, today).unwrap();

        let cancelled_sale = create_sale(&mut conn, now_utc).unwrap();
        cancel_sale(&mut conn, cancelled_sale.id, now_utc).unwrap();

        create_refund(
            &mut conn,
            NewRefund {
                sale_id: completed.id,
                reason: "Customer returned unopened box".to_owned(),
                lines: vec![NewRefundLine {
                    product_id: product.id,
                    qty: 1,
                }],
            },
            now_utc,
        )
        .unwrap();

        let d1 = NaiveDate::from_ymd_opt(2026, 12, 12).unwrap();
        let d2 = NaiveDate::from_ymd_opt(2026, 12, 13).unwrap();
        ensure_daily_backup(&conn, &backups_dir, d1, 2).unwrap();
        ensure_daily_backup(&conn, &backups_dir, d2, 2).unwrap();
        ensure_daily_backup(&conn, &backups_dir, today, 2).unwrap();
        create_manual_backup(&conn, &backups_dir, local_now).unwrap();
    });

    assert!(logs.contains("schema_migration"));
    assert!(logs.contains("db_path="));
    assert!(logs.contains("applying schema migration"));
    assert!(logs.contains("version=1"));
    assert!(logs.contains("database opened"));
    assert!(logs.contains("mode=\"file\""));
    assert!(logs.contains("schema_version=1"));

    assert!(logs.contains("product created"));
    assert!(logs.contains("product updated"));
    assert!(logs.contains("stock batch received"));
    assert!(logs.contains("expired batch discarded"));
    assert!(logs.contains("eload markup updated"));
    assert!(logs.contains("eload promo created"));
    assert!(logs.contains("eload promo updated"));
    assert!(logs.contains("sale created"));
    assert!(logs.contains("sale paused"));
    assert!(logs.contains("sale resumed"));
    assert!(logs.contains("eload line added"));
    assert!(logs.contains("eload line removed"));
    assert!(logs.contains("eload line resolved"));
    assert!(logs.contains("has_reference=true"));
    assert!(logs.contains("sale completed"));
    assert!(logs.contains("goods_lines=1"));
    assert!(logs.contains("load_lines=1"));
    assert!(logs.contains("batch_deductions=1"));
    assert!(logs.contains("sale cancelled"));
    assert!(logs.contains("refund created"));
    assert!(logs.contains("reason_len=30"));
    assert!(logs.contains("backup created"));
    assert!(logs.contains("kind=\"daily\""));
    assert!(logs.contains("kind=\"manual\""));
    assert!(logs.contains("pruned old daily backups"));
    assert!(logs.contains("removed_count=1"));
    assert!(logs.contains("keep=2"));

    // Privacy assertions: masked phone appears, raw phone/reference/reason never appear.
    assert!(logs.contains("*******4567"));
    assert!(!logs.contains("09171234567"));
    assert!(!logs.contains("0917123"));
    assert!(!sale_debug.contains("09171234567"));
    assert!(!sale_debug.contains("0917123"));
    assert!(sale_debug.contains("*******4567"));
    assert!(!logs.contains("CARRIER-REF-98765"));
    assert!(!logs.contains("Customer returned unopened box"));
}

#[test]
fn failed_mutations_stay_silent_while_migration_and_backup_failures_log_errors() {
    let dir = TempDirGuard::new("errors");
    let db_path = dir.path().join("pharmacia.db");
    let future_db_path = dir.path().join("future.db");
    let bad_backups_path = dir.path().join("backups_is_file");
    fs::write(&bad_backups_path, b"not a directory").unwrap();

    let today = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
    let now_utc = Utc.with_ymd_and_hms(2026, 12, 14, 11, 30, 0).unwrap();
    let local_now = FixedOffset::east_opt(8 * 3600)
        .unwrap()
        .with_ymd_and_hms(2026, 12, 14, 19, 30, 0)
        .unwrap();

    {
        let conn = rusqlite::Connection::open(&future_db_path).unwrap();
        conn.pragma_update(None, "user_version", 99_i64).unwrap();
    }

    let logs = capture_logs(|| {
        let mut conn = open(&db_path).unwrap();

        let missing_update = update_product(
            &mut conn,
            pharmacia_core::product::Product {
                id: ProductId::new(999),
                name: "Missing".to_owned(),
                size: None,
                markup: pct("10"),
                price_override: None,
                category: Category::Misc,
                status: ProductStatus::Active,
            },
        );
        assert!(missing_update.is_err());

        let sale = create_sale(&mut conn, now_utc).unwrap();
        let empty_checkout = complete_sale(&mut conn, sale.id, now_utc, today);
        assert!(empty_checkout.is_err());

        let schema_err = open(&future_db_path).unwrap_err();
        assert!(matches!(
            schema_err,
            DbError::SchemaTooNew {
                found: 99,
                supported: 1
            }
        ));

        let backup_err = create_manual_backup(&conn, &bad_backups_path, local_now).unwrap_err();
        assert!(matches!(backup_err, DbError::Io { .. }));
    });

    assert!(!logs.contains("product updated"));
    assert!(!logs.contains("sale completed"));
    assert!(
        logs.contains("ERROR")
            && logs.contains("schema_migration")
            && logs.contains("version=99")
            && logs.contains("error=database schema version 99 is newer than supported version 1"),
        "unexpected migration error log:\n{logs}"
    );
    assert!(
        logs.contains("ERROR")
            && logs.contains("create_manual_backup")
            && logs.contains("dest=")
            && logs.contains("error=database file error"),
        "unexpected backup error log:\n{logs}"
    );
}
