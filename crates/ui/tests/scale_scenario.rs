use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use chrono::{DateTime, FixedOffset, Utc};
use pharmacia_core::db::open;
use pharmacia_ui::SharedConn;
use pharmacia_ui::eload::ELoadController;
use pharmacia_ui::inventory::InventoryController;
use pharmacia_ui::pos::PosController;
use pharmacia_ui::sales::SalesController;
use pharmacia_ui::scale::{DEFAULT_SCALE_TARGET, seed_scale_if_empty_with_clock};
use pharmacia_ui::time::Clock;

const MAX_SEED_DURATION: Duration = Duration::from_millis(5_000);
const MAX_QUERY_DURATION: Duration = Duration::from_millis(500);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let path = std::env::temp_dir().join(format!("{prefix}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn fixed_clock_pht() -> Clock {
    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-20T10:00:00Z")
            .unwrap()
            .to_utc()
    }
    Clock::with_offset(now, FixedOffset::east_opt(8 * 3600).unwrap())
}

fn measure<T>(label: &str, max: Duration, f: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let result = f();
    let elapsed = start.elapsed();
    eprintln!("[scale_scenario] {label}: {:.2} ms", elapsed.as_secs_f64() * 1_000.0);
    assert!(
        elapsed < max,
        "{label} took {elapsed:?}, exceeding ceiling {max:?}"
    );
    result
}

#[test]
fn scale_dataset_keeps_pos_inventory_and_sales_queries_fast_and_accurate() {
    let temp = TempDirGuard::new("pharmacia-scale-scenario");
    let db_path = temp.path().join("scale.db");
    let clock = fixed_clock_pht();

    let mut conn = open(&db_path).expect("open file-backed scale DB");
    let counts = measure("seed_scale_if_empty_with_clock", MAX_SEED_DURATION, || {
        seed_scale_if_empty_with_clock(&mut conn, clock)
            .expect("seed scale dataset")
            .expect("empty DB should seed")
    });
    assert_eq!(counts, DEFAULT_SCALE_TARGET);

    let shared: SharedConn = Rc::new(RefCell::new(conn));

    // POS controller checks
    let mut pos = measure("pos::init", MAX_QUERY_DURATION, || {
        PosController::with_local_clock(shared.clone(), clock).expect("init POS")
    });
    let pos_snap = pos.snapshot();
    assert_eq!(pos_snap.products.len(), 1_140);
    assert!(pos_snap.products.iter().any(|p| p.can_add));
    assert!(pos_snap.products.iter().any(|p| !p.can_add));
    assert_eq!(pos_snap.held_count, 3);

    let para_snap = measure("pos::search(\"paracetamol\")", MAX_QUERY_DURATION, || {
        pos.set_query("paracetamol".to_owned()).expect("pos query");
        pos.snapshot()
    });
    assert!(!para_snap.products.is_empty());

    let mg_snap = measure("pos::search(\"500 mg\")", MAX_QUERY_DURATION, || {
        pos.set_query("500 mg".to_owned()).expect("pos query");
        pos.snapshot()
    });
    assert!(!mg_snap.products.is_empty());

    let med_snap = measure("pos::category(Medicine)", MAX_QUERY_DURATION, || {
        pos.clear_filters().expect("clear pos");
        pos.set_category_index(1).expect("pos medicine");
        pos.snapshot()
    });
    assert_eq!(med_snap.products.len(), 684);

    let bev_snap = measure("pos::category(Beverage)", MAX_QUERY_DURATION, || {
        pos.set_category_index(4).expect("pos beverage");
        pos.snapshot()
    });
    assert_eq!(bev_snap.products.len(), 114);

    // Inventory controller checks
    let mut inv = measure("inventory::init", MAX_QUERY_DURATION, || {
        InventoryController::with_shared_local_clock(shared.clone(), clock)
            .expect("init Inventory")
    });
    let inv_active = inv.snapshot();
    assert_eq!(inv_active.products.len(), 1_140);

    let inv_oos = measure("inventory::preset(OutOfStock)", MAX_QUERY_DURATION, || {
        inv.set_preset_index(1).expect("preset oos");
        inv.snapshot()
    });
    assert_eq!(inv_oos.products.len(), 120);

    let inv_exp = measure("inventory::preset(Expired)", MAX_QUERY_DURATION, || {
        inv.set_preset_index(2).expect("preset expired");
        inv.snapshot()
    });
    assert_eq!(inv_exp.products.len(), 120);

    let inv_30 = measure("inventory::preset(Expiring30d)", MAX_QUERY_DURATION, || {
        inv.set_preset_index(3).expect("preset 30d");
        inv.snapshot()
    });
    assert!(!inv_30.products.is_empty());

    let inv_90 = measure("inventory::preset(Expiring90d)", MAX_QUERY_DURATION, || {
        inv.set_preset_index(4).expect("preset 90d");
        inv.snapshot()
    });
    assert!(inv_90.products.len() > inv_30.products.len());

    let inv_all_statuses = measure("inventory::status(All)", MAX_QUERY_DURATION, || {
        inv.clear_filters().expect("clear inv");
        inv.set_status_index(2).expect("all statuses");
        inv.snapshot()
    });
    assert_eq!(inv_all_statuses.products.len(), 1_200);

    for (label, sort_idx) in [
        ("inventory::sort(Name)", 0),
        ("inventory::sort(Stock)", 2),
        ("inventory::sort(Expiry)", 4),
        ("inventory::sort(Price)", 5),
    ] {
        let snap = measure(label, MAX_QUERY_DURATION, || {
            inv.set_sort_index(sort_idx).expect("sort inv");
            inv.snapshot()
        });
        assert_eq!(snap.products.len(), 1_200);
    }

    // E-Load controller checks
    let mut eload = measure("eload::init", MAX_QUERY_DURATION, || {
        ELoadController::new(shared.clone()).expect("init ELoad")
    });
    assert_eq!(eload.snapshot().promos.len(), 10);
    eload.set_status_index(2).expect("all promos");
    assert_eq!(eload.snapshot().promos.len(), 12);

    // Sales controller checks
    let mut sales = measure("sales::init(Last7Days)", MAX_QUERY_DURATION, || {
        SalesController::with_local_clock(shared.clone(), clock).expect("init Sales")
    });
    assert_eq!(sales.snapshot().sales.len(), 480);

    let today_snap = measure("sales::filter(Today)", MAX_QUERY_DURATION, || {
        sales.set_date_filter_index(0).expect("today filter");
        sales.snapshot()
    });
    assert_eq!(today_snap.sales.len(), 60);

    let all_snap = measure("sales::filter(All)", MAX_QUERY_DURATION, || {
        sales.set_date_filter_index(2).expect("all filter");
        sales.snapshot()
    });
    assert_eq!(all_snap.sales.len(), 2_400);

    let id_snap = measure("sales::search(#1200)", MAX_QUERY_DURATION, || {
        sales.set_query("#1200").expect("id search");
        sales.snapshot()
    });
    assert_eq!(id_snap.sales.len(), 1);
    assert_eq!(id_snap.detail.title.as_str(), "Sale #1200");

    let name_snap = measure("sales::search(paracetamol)", MAX_QUERY_DURATION, || {
        sales.set_query("paracetamol").expect("name search");
        sales.snapshot()
    });
    assert!(!name_snap.sales.is_empty());

    // Select a seeded refunded sale and verify inspector details load.
    sales.clear_filters().expect("clear sales");
    sales.set_date_filter_index(2).expect("all sales");
    let snap = sales.snapshot();
    let refunded_idx = snap
        .sales
        .iter()
        .position(|s| s.status_text.as_str() != "Completed")
        .expect("seeded dataset includes refunded sales");
    let refunded_detail = measure("sales::select(refunded)", MAX_QUERY_DURATION, || {
        sales
            .select_row(i32::try_from(refunded_idx).expect("row fits i32"))
            .expect("select refunded sale");
        sales.snapshot()
    });
    assert!(!refunded_detail.detail_refunds.is_empty());
    assert!(!refunded_detail.detail_goods.is_empty());

    // Prove seeded goods_line_batch and stock_batch.qty_on_hand support live post-seed refunds.
    sales.set_date_filter_index(0).expect("today sales");
    let today_sales = sales.snapshot();
    let unrefunded_idx = today_sales
        .sales
        .iter()
        .position(|s| s.status_text.as_str() == "Completed")
        .expect("today has unrefunded sales");
    sales
        .select_row(i32::try_from(unrefunded_idx).expect("row fits i32"))
        .expect("select unrefunded sale");
    sales.open_refund_draft().expect("open refund draft");
    sales
        .increment_draft_qty(0)
        .expect("select 1 unit to refund");
    sales
        .submit_refund("Live post-seed refund check")
        .expect("submit refund on seeded sale");
}
