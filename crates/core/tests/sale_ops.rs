use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use pharmacia_core::SortDir;
use pharmacia_core::db::open_in_memory;
use pharmacia_core::db::product::get_product;
use pharmacia_core::db::sale::{
    SaleOpError, add_goods, add_load, cancel_sale, complete_sale, create_sale, get_sale,
    list_sales, pause_sale, remove_goods, remove_load, resolve_load, resume_sale, set_goods_qty,
};
use pharmacia_core::eload::{LoadBrand, Network, PhoneNumber, PromoId, PromoStatus};
use pharmacia_core::money::{MarkupRate, PriceCents};
use pharmacia_core::product::{Category, Drug, ProductId, ProductStatus};
use pharmacia_core::sale::{
    ELoadLine, ELoadLineId, GoodsLine, LoadKind, LoadOutcome, LoadStatus, NewELoadLine, Sale,
    SaleError, SaleFilter, SaleId, SaleStatus, SaleStatusKind, SaleSummary,
};
use pharmacia_core::stock::{BatchId, NewStockBatch, StockError};
use rusqlite::{Connection, params};

fn cents(s: &str) -> PriceCents {
    PriceCents::try_from(s).unwrap()
}

fn line_id(n: u32) -> ELoadLineId {
    ELoadLineId::new(n).unwrap()
}

fn ts(year: i32, month: u32, day: u32, hour: u32, min: u32, sec: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(year, month, day, hour, min, sec)
        .unwrap()
}

fn ts_ms(year: i32, month: u32, day: u32, hour: u32, min: u32, sec: u32, ms: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(year, month, day, hour, min, sec)
        .unwrap()
        + chrono::Duration::milliseconds(i64::from(ms))
}

fn pct(s: &str) -> MarkupRate {
    MarkupRate::try_from(s).unwrap()
}

fn seed_product(
    conn: &Connection,
    name: &str,
    markup: MarkupRate,
    price_override: Option<PriceCents>,
    category: &Category,
    status: ProductStatus,
) -> ProductId {
    let kind = category.kind();
    let (brand_name, strength) = match category {
        Category::Medicine(drug) => (drug.brand_name.as_deref(), Some(drug.strength.as_str())),
        _ => (None, None),
    };
    conn.execute(
        "INSERT INTO product (name, category, brand_name, strength, markup_bp, price_override_cents, status)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![name, kind, brand_name, strength, markup, price_override, status],
    )
    .unwrap();
    ProductId::new(conn.last_insert_rowid())
}

fn seed_promo(
    conn: &Connection,
    brand: LoadBrand,
    code: &str,
    load_amount: PriceCents,
    status: PromoStatus,
) -> PromoId {
    conn.execute(
        "INSERT INTO eload_promo (brand, code, load_amount_cents, status)
         VALUES (?1, ?2, ?3, ?4)",
        params![brand, code, load_amount, status],
    )
    .unwrap();
    PromoId::new(conn.last_insert_rowid())
}

fn insert_raw_sale(
    conn: &Connection,
    created_at: DateTime<Utc>,
    status: &str,
    closed_at: Option<DateTime<Utc>>,
) -> SaleId {
    conn.execute(
        "INSERT INTO sale (created_at, status, closed_at) VALUES (?1, ?2, ?3)",
        params![created_at, status, closed_at],
    )
    .unwrap();
    SaleId::new(conn.last_insert_rowid())
}

#[test]
fn get_sale_returns_none_and_full_sale_in_insertion_order() {
    let conn = open_in_memory().unwrap();
    assert_eq!(get_sale(&conn, SaleId::new(999)).unwrap(), None);

    let p1 = seed_product(
        &conn,
        "Water",
        pct("50"),
        None,
        &Category::Beverage,
        ProductStatus::Active,
    );
    let p2 = seed_product(
        &conn,
        "Crackers",
        pct("40"),
        None,
        &Category::Food,
        ProductStatus::Active,
    );
    let promo = seed_promo(
        &conn,
        LoadBrand::Globe,
        "GO50",
        cents("50.00"),
        PromoStatus::Active,
    );

    let created = ts(2026, 11, 24, 9, 0, 0);
    let resolved = ts(2026, 11, 24, 9, 1, 0);
    let sale_id = insert_raw_sale(&conn, created, "ongoing", None);

    // Insert p2 before p1 to verify ordering by goods_line.id ASC rather than product_id
    conn.execute(
        "INSERT INTO goods_line (sale_id, product_id, qty, unit_cost_cents, unit_price_cents)
         VALUES (?1, ?2, 3, 700, 1000)",
        params![sale_id, p2],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO goods_line (sale_id, product_id, qty, unit_cost_cents, unit_price_cents)
         VALUES (?1, ?2, 2, 1000, 1500)",
        params![sale_id, p1],
    )
    .unwrap();

    conn.execute(
        "INSERT INTO eload_line (sale_id, line_no, brand, promo_id, recipient, load_amount_cents, price_cents, status, reference, resolved_at)
         VALUES (?1, 1, 'globe', ?2, '09171234567', 5000, 5200, 'sent', 'REF1', ?3)",
        params![sale_id, promo, resolved],
    )
    .unwrap();
    let l1 = line_id(1);

    conn.execute(
        "INSERT INTO eload_line (sale_id, line_no, brand, recipient, load_amount_cents, price_cents)
         VALUES (?1, 2, 'smart', '09191234567', 3000, 3100)",
        params![sale_id],
    )
    .unwrap();
    let l2 = line_id(2);

    let got = get_sale(&conn, sale_id).unwrap().unwrap();
    assert_eq!(
        got,
        Sale {
            id: sale_id,
            created_at: created,
            status: SaleStatus::OnGoing,
            goods: vec![
                GoodsLine {
                    product_id: p2,
                    qty: 3,
                    unit_price: cents("10.00"),
                },
                GoodsLine {
                    product_id: p1,
                    qty: 2,
                    unit_price: cents("15.00"),
                },
            ],
            loads: vec![
                ELoadLine {
                    id: l1,
                    brand: LoadBrand::Globe,
                    kind: LoadKind::Promo(promo),
                    recipient: PhoneNumber::parse("09171234567").unwrap(),
                    price: cents("52.00"),
                    status: LoadStatus::Sent {
                        at: resolved,
                        reference: Some("REF1".into()),
                    },
                },
                ELoadLine {
                    id: l2,
                    brand: LoadBrand::Smart,
                    kind: LoadKind::Regular {
                        amount: cents("30.00"),
                    },
                    recipient: PhoneNumber::parse("09191234567").unwrap(),
                    price: cents("31.00"),
                    status: LoadStatus::Pending,
                },
            ],
        }
    );
}

#[test]
fn list_sales_default_sorts_newest_first_with_totals_and_counts() {
    let conn = open_in_memory().unwrap();
    let p1 = seed_product(
        &conn,
        "Water",
        pct("50"),
        None,
        &Category::Beverage,
        ProductStatus::Active,
    );

    let t1 = ts(2026, 11, 24, 8, 0, 0);
    let t2 = ts(2026, 11, 24, 9, 0, 0);
    let t3 = ts(2026, 11, 24, 10, 0, 0);

    let s1 = insert_raw_sale(&conn, t1, "ongoing", None);
    conn.execute(
        "INSERT INTO goods_line (sale_id, product_id, qty, unit_cost_cents, unit_price_cents)
         VALUES (?1, ?2, 2, 1000, 1500)",
        params![s1, p1],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO eload_line (sale_id, line_no, brand, recipient, load_amount_cents, price_cents, status, resolved_at, reference)
         VALUES (?1, 1, 'smart', '09191234567', 5000, 5100, 'sent', ?2, 'R1')",
        params![s1, t1],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO eload_line (sale_id, line_no, brand, recipient, load_amount_cents, price_cents, status, resolved_at)
         VALUES (?1, 2, 'globe', '09171234567', 10000, 10200, 'failed', ?2)",
        params![s1, t1],
    )
    .unwrap();
    conn.execute(
        "UPDATE sale SET status = 'completed', closed_at = ?1 WHERE id = ?2",
        params![t2, s1],
    )
    .unwrap();

    let s2 = insert_raw_sale(&conn, t2, "paused", None);
    conn.execute(
        "INSERT INTO eload_line (sale_id, line_no, brand, recipient, load_amount_cents, price_cents)
         VALUES (?1, 1, 'globe', '09171234567', 5000, 5200)",
        params![s2],
    )
    .unwrap();

    let s3 = insert_raw_sale(&conn, t3, "new", None);

    let got = list_sales(&conn, &SaleFilter::default()).unwrap();
    assert_eq!(
        got,
        vec![
            SaleSummary {
                id: s3,
                created_at: t3,
                status: SaleStatus::New,
                goods_total: PriceCents::ZERO,
                total: PriceCents::ZERO,
                refunded: PriceCents::ZERO,
                goods_lines: 0,
                load_lines: 0,
                pending_loads: 0,
            },
            SaleSummary {
                id: s2,
                created_at: t2,
                status: SaleStatus::Paused,
                goods_total: PriceCents::ZERO,
                total: cents("52.00"),
                refunded: PriceCents::ZERO,
                goods_lines: 0,
                load_lines: 1,
                pending_loads: 1,
            },
            SaleSummary {
                id: s1,
                created_at: t1,
                status: SaleStatus::Completed { completed_at: t2 },
                goods_total: cents("30.00"),
                total: cents("81.00"),
                refunded: PriceCents::ZERO,
                goods_lines: 1,
                load_lines: 2,
                pending_loads: 0,
            },
        ]
    );
}

#[test]
fn list_sales_filters_by_statuses_and_empty_status_list() {
    let conn = open_in_memory().unwrap();
    let p1 = seed_product(
        &conn,
        "Water",
        pct("50"),
        None,
        &Category::Beverage,
        ProductStatus::Active,
    );

    let t = ts(2026, 11, 24, 8, 0, 0);
    let s_new = insert_raw_sale(&conn, t, "new", None);
    let s_ongoing = insert_raw_sale(&conn, ts(2026, 11, 24, 8, 1, 0), "ongoing", None);
    let s_paused = insert_raw_sale(&conn, ts(2026, 11, 24, 8, 2, 0), "paused", None);
    let s_done = insert_raw_sale(&conn, ts(2026, 11, 24, 8, 3, 0), "ongoing", None);

    conn.execute(
        "INSERT INTO goods_line (sale_id, product_id, qty, unit_cost_cents, unit_price_cents)
         VALUES (?1, ?2, 1, 1000, 1500)",
        params![s_done, p1],
    )
    .unwrap();

    conn.execute(
        "UPDATE sale SET status = 'completed', closed_at = ?1 WHERE id = ?2",
        params![ts(2026, 11, 24, 8, 4, 0), s_done],
    )
    .unwrap();

    let s_cancel = insert_raw_sale(
        &conn,
        ts(2026, 11, 24, 8, 5, 0),
        "cancelled",
        Some(ts(2026, 11, 24, 8, 6, 0)),
    );

    // Empty statuses -> empty Vec (no invalid SQL)
    assert!(
        list_sales(
            &conn,
            &SaleFilter {
                statuses: Some(vec![]),
                ..Default::default()
            }
        )
        .unwrap()
        .is_empty()
    );

    // Cashier open queue
    let open = list_sales(
        &conn,
        &SaleFilter {
            statuses: Some(vec![
                SaleStatusKind::New,
                SaleStatusKind::OnGoing,
                SaleStatusKind::Paused,
            ]),
            ..Default::default()
        },
    )
    .unwrap();

    let open_ids: Vec<SaleId> = open.iter().map(|s| s.id).collect();
    assert_eq!(open_ids, vec![s_paused, s_ongoing, s_new]);

    // Single status
    let cancelled = list_sales(
        &conn,
        &SaleFilter {
            statuses: Some(vec![SaleStatusKind::Cancelled]),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(cancelled.len(), 1);
    assert_eq!(cancelled[0].id, s_cancel);
}

#[test]
fn list_sales_filters_by_created_range_including_subsecond_and_inverted() {
    let conn = open_in_memory().unwrap();
    let t_whole = ts(2026, 11, 24, 10, 0, 0);
    let t_half = ts_ms(2026, 11, 24, 10, 0, 0, 500);
    let t_later = ts(2026, 11, 24, 11, 0, 0);

    let s1 = insert_raw_sale(&conn, t_whole, "new", None);
    let s2 = insert_raw_sale(&conn, t_half, "new", None);
    let _s3 = insert_raw_sale(&conn, t_later, "new", None);

    let in_range = list_sales(
        &conn,
        &SaleFilter {
            created_from: Some(t_whole),
            created_to: Some(t_half),
            ..Default::default()
        },
    )
    .unwrap();
    let ids: Vec<SaleId> = in_range.iter().map(|s| s.id).collect();
    assert_eq!(ids, vec![s2, s1]);

    // Subsecond lower bound excludes whole-second timestamp
    let after_whole = list_sales(
        &conn,
        &SaleFilter {
            created_from: Some(t_half),
            created_to: Some(t_half),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(after_whole.len(), 1);
    assert_eq!(after_whole[0].id, s2);

    // Inverted range returns empty
    assert!(
        list_sales(
            &conn,
            &SaleFilter {
                created_from: Some(t_later),
                created_to: Some(t_whole),
                ..Default::default()
            }
        )
        .unwrap()
        .is_empty()
    );
}

#[test]
fn list_sales_sort_asc_and_same_timestamp_tiebreak() {
    let conn = open_in_memory().unwrap();
    let same = ts(2026, 11, 24, 10, 0, 0);
    let later = ts(2026, 11, 24, 11, 0, 0);

    let s1 = insert_raw_sale(&conn, same, "new", None);
    let s2 = insert_raw_sale(&conn, same, "new", None);
    let s3 = insert_raw_sale(&conn, later, "new", None);

    let desc_ids: Vec<SaleId> = list_sales(&conn, &SaleFilter::default())
        .unwrap()
        .into_iter()
        .map(|s| s.id)
        .collect();
    assert_eq!(desc_ids, vec![s3, s2, s1]);

    let asc_ids: Vec<SaleId> = list_sales(
        &conn,
        &SaleFilter {
            sort_dir: SortDir::Asc,
            ..Default::default()
        },
    )
    .unwrap()
    .into_iter()
    .map(|s| s.id)
    .collect();
    assert_eq!(asc_ids, vec![s1, s2, s3]);
}

#[test]
fn create_pause_resume_cancel_sale_lifecycle() {
    let mut conn = open_in_memory().unwrap();
    let t1 = ts(2026, 11, 24, 9, 0, 0);
    let t2 = ts(2026, 11, 24, 9, 5, 0);

    let created = create_sale(&mut conn, t1).unwrap();
    assert_eq!(created.status, SaleStatus::New);
    assert_eq!(created.created_at, t1);
    assert!(created.goods.is_empty());
    assert!(created.loads.is_empty());
    assert_eq!(get_sale(&conn, created.id).unwrap(), Some(created.clone()));

    // Cannot pause a New sale directly
    assert!(matches!(
        pause_sale(&mut conn, created.id),
        Err(SaleOpError::Sale(SaleError::InvalidTransition {
            from: "new",
            to: "paused"
        }))
    ));

    let resumed = resume_sale(&mut conn, created.id).unwrap();
    assert_eq!(resumed.status, SaleStatus::OnGoing);
    assert_eq!(get_sale(&conn, created.id).unwrap(), Some(resumed));

    let paused = pause_sale(&mut conn, created.id).unwrap();
    assert_eq!(paused.status, SaleStatus::Paused);
    assert_eq!(get_sale(&conn, created.id).unwrap(), Some(paused));

    let resumed_again = resume_sale(&mut conn, created.id).unwrap();
    assert_eq!(resumed_again.status, SaleStatus::OnGoing);

    let cancelled = cancel_sale(&mut conn, created.id, t2).unwrap();
    assert_eq!(cancelled.status, SaleStatus::Cancelled { cancelled_at: t2 });
    assert_eq!(get_sale(&conn, created.id).unwrap(), Some(cancelled));

    assert!(matches!(
        resume_sale(&mut conn, created.id),
        Err(SaleOpError::Sale(SaleError::Closed))
    ));
    assert!(matches!(
        pause_sale(&mut conn, SaleId::new(9999)),
        Err(SaleOpError::SaleNotFound(id)) if id == SaleId::new(9999)
    ));
}

#[test]
fn add_goods_snapshots_cost_and_price_merges_and_keeps_original_snapshot_after_catalog_change() {
    let mut conn = open_in_memory().unwrap();
    let today = date(2026, 11, 24);
    let pid = seed_product(
        &conn,
        "Paracetamol",
        pct("35"),
        None,
        &Category::Misc,
        ProductStatus::Active,
    );
    seed_batch(
        &conn,
        pid,
        10,
        10,
        cents("3.50"),
        None,
        ts(2026, 11, 24, 8, 0, 0),
    );
    let sale = create_sale(&mut conn, ts(2026, 11, 24, 9, 0, 0)).unwrap();

    let after_first = add_goods(&mut conn, sale.id, pid, 2, today).unwrap();
    assert_eq!(after_first.status, SaleStatus::OnGoing);
    assert_eq!(
        after_first.goods,
        vec![GoodsLine {
            product_id: pid,
            qty: 2,
            unit_price: cents("5.00"),
        }]
    );

    // Add a costlier batch and raise markup mid-sale; merging must preserve original snapshot.
    seed_batch(
        &conn,
        pid,
        10,
        10,
        cents("4.00"),
        None,
        ts(2026, 11, 24, 9, 1, 0),
    );
    conn.execute(
        "UPDATE product SET markup_bp = 5000 WHERE id = ?1",
        params![pid],
    )
    .unwrap();

    let after_merge = add_goods(&mut conn, sale.id, pid, 3, today).unwrap();
    assert_eq!(
        after_merge.goods,
        vec![GoodsLine {
            product_id: pid,
            qty: 5,
            unit_price: cents("5.00"),
        }]
    );
    assert_eq!(get_sale(&conn, sale.id).unwrap(), Some(after_merge));

    let (cost, price): (PriceCents, PriceCents) = conn
        .query_row(
            "SELECT unit_cost_cents, unit_price_cents FROM goods_line WHERE sale_id = ?1 AND product_id = ?2",
            params![sale.id, pid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(cost, cents("3.50"));
    assert_eq!(price, cents("5.00"));
}

#[test]
fn add_goods_rejects_missing_or_inactive_product_zero_qty_paused_and_closed() {
    let mut conn = open_in_memory().unwrap();
    let today = date(2026, 11, 24);
    let active = seed_product(
        &conn,
        "Water",
        pct("50"),
        None,
        &Category::Beverage,
        ProductStatus::Active,
    );
    seed_batch(
        &conn,
        active,
        10,
        10,
        cents("10.00"),
        None,
        ts(2026, 11, 24, 8, 0, 0),
    );
    let unstocked = seed_product(
        &conn,
        "No Stock Item",
        pct("30"),
        Some(cents("12.00")),
        &Category::Misc,
        ProductStatus::Active,
    );
    let inactive = seed_product(
        &conn,
        "Old Bandage",
        pct("75"),
        None,
        &Category::Misc,
        ProductStatus::Inactive,
    );

    let sale = create_sale(&mut conn, ts(2026, 11, 24, 9, 0, 0)).unwrap();

    assert!(matches!(
        add_goods(&mut conn, sale.id, ProductId::new(9999), 1, today),
        Err(SaleOpError::ProductNotFound(id)) if id == ProductId::new(9999)
    ));
    assert!(matches!(
        add_goods(&mut conn, sale.id, inactive, 1, today),
        Err(SaleOpError::ProductInactive(id)) if id == inactive
    ));
    assert!(matches!(
        add_goods(&mut conn, sale.id, unstocked, 1, today),
        Err(SaleOpError::ProductUnpriced(id)) if id == unstocked
    ));
    assert!(matches!(
        add_goods(&mut conn, sale.id, active, 0, today),
        Err(SaleOpError::Sale(SaleError::InvalidQty))
    ));

    let sale = add_goods(&mut conn, sale.id, active, 1, today).unwrap();
    let sale = pause_sale(&mut conn, sale.id).unwrap();
    assert!(matches!(
        add_goods(&mut conn, sale.id, active, 1, today),
        Err(SaleOpError::Sale(SaleError::Paused))
    ));

    let sale = cancel_sale(&mut conn, sale.id, ts(2026, 11, 24, 9, 5, 0)).unwrap();
    assert!(matches!(
        add_goods(&mut conn, sale.id, active, 1, today),
        Err(SaleOpError::Sale(SaleError::Closed))
    ));
}

#[test]
fn set_goods_qty_and_remove_goods_persist_and_validate() {
    let mut conn = open_in_memory().unwrap();
    let today = date(2026, 11, 24);
    let p1 = seed_product(
        &conn,
        "Water",
        pct("50"),
        None,
        &Category::Beverage,
        ProductStatus::Active,
    );
    seed_batch(
        &conn,
        p1,
        10,
        10,
        cents("10.00"),
        None,
        ts(2026, 11, 24, 8, 0, 0),
    );
    let p2 = seed_product(
        &conn,
        "Crackers",
        pct("40"),
        None,
        &Category::Food,
        ProductStatus::Active,
    );

    let sale = create_sale(&mut conn, ts(2026, 11, 24, 9, 0, 0)).unwrap();
    let sale = add_goods(&mut conn, sale.id, p1, 2, today).unwrap();

    let updated = set_goods_qty(&mut conn, sale.id, p1, 6).unwrap();
    assert_eq!(updated.goods[0].qty, 6);
    assert_eq!(get_sale(&conn, sale.id).unwrap(), Some(updated));

    assert!(matches!(
        set_goods_qty(&mut conn, sale.id, p1, 0),
        Err(SaleOpError::Sale(SaleError::InvalidQty))
    ));
    assert!(matches!(
        set_goods_qty(&mut conn, sale.id, p2, 1),
        Err(SaleOpError::Sale(SaleError::GoodsNotFound(id))) if id == p2
    ));

    let paused = pause_sale(&mut conn, sale.id).unwrap();
    assert!(matches!(
        set_goods_qty(&mut conn, paused.id, p1, 1),
        Err(SaleOpError::Sale(SaleError::Paused))
    ));
    assert!(matches!(
        remove_goods(&mut conn, paused.id, p1),
        Err(SaleOpError::Sale(SaleError::Paused))
    ));

    resume_sale(&mut conn, sale.id).unwrap();
    let removed = remove_goods(&mut conn, sale.id, p1).unwrap();
    assert!(removed.goods.is_empty());
    assert_eq!(get_sale(&conn, sale.id).unwrap(), Some(removed));
    assert!(matches!(
        remove_goods(&mut conn, sale.id, p1),
        Err(SaleOpError::Sale(SaleError::GoodsNotFound(id))) if id == p1
    ));
}

#[test]
fn add_load_regular_computes_network_markup_and_snapshots_amount() {
    let mut conn = open_in_memory().unwrap();
    conn.execute(
        "UPDATE eload_markup SET rate_bp = ?1 WHERE network = ?2",
        params![MarkupRate::try_from("2").unwrap(), Network::Smart],
    )
    .unwrap();
    conn.execute(
        "UPDATE eload_markup SET rate_bp = ?1 WHERE network = ?2",
        params![MarkupRate::try_from("5").unwrap(), Network::Globe],
    )
    .unwrap();

    let sale = create_sale(&mut conn, ts(2026, 11, 24, 9, 0, 0)).unwrap();

    // Zero regular amount rejected
    assert!(matches!(
        add_load(
            &mut conn,
            sale.id,
            NewELoadLine {
                brand: LoadBrand::Smart,
                kind: LoadKind::Regular {
                    amount: PriceCents::ZERO,
                },
                recipient: PhoneNumber::parse("09191234567").unwrap(),
            },
        ),
        Err(SaleOpError::InvalidLoadAmount)
    ));

    // TNT uses Smart's 2% markup: 75 * 1.02 = 76.50 -> rounded up to 77.00
    let sale = add_load(
        &mut conn,
        sale.id,
        NewELoadLine {
            brand: LoadBrand::Tnt,
            kind: LoadKind::Regular {
                amount: cents("75.00"),
            },
            recipient: PhoneNumber::parse("09191234567").unwrap(),
        },
    )
    .unwrap();
    assert_eq!(sale.status, SaleStatus::OnGoing);
    assert_eq!(sale.loads.len(), 1);
    assert_eq!(sale.loads[0].id, line_id(1));
    assert_eq!(sale.loads[0].price, cents("77.00"));

    // TM uses Globe's 5% markup: 50 * 1.05 = 52.50 -> rounded up to 53.00
    let sale = add_load(
        &mut conn,
        sale.id,
        NewELoadLine {
            brand: LoadBrand::Tm,
            kind: LoadKind::Regular {
                amount: cents("50.00"),
            },
            recipient: PhoneNumber::parse("09171234567").unwrap(),
        },
    )
    .unwrap();
    assert_eq!(sale.loads.len(), 2);
    assert_eq!(sale.loads[1].id, line_id(2));
    assert_eq!(sale.loads[1].price, cents("53.00"));
    assert_eq!(get_sale(&conn, sale.id).unwrap(), Some(sale.clone()));

    let (stored_amount, stored_price): (PriceCents, PriceCents) = conn
        .query_row(
            "SELECT load_amount_cents, price_cents FROM eload_line WHERE sale_id = ?1 AND line_no = ?2",
            params![sale.id, sale.loads[0].id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(stored_amount, cents("75.00"));
    assert_eq!(stored_price, cents("77.00"));
}

#[test]
fn add_load_promo_snapshots_catalog_and_rejects_missing_inactive_or_brand_mismatch() {
    let mut conn = open_in_memory().unwrap();
    conn.execute(
        "UPDATE eload_markup SET rate_bp = 600 WHERE network = 'globe'",
        [],
    )
    .unwrap();
    let active_promo = seed_promo(
        &conn,
        LoadBrand::Globe,
        "GO50",
        cents("49.00"),
        PromoStatus::Active,
    );
    let inactive_promo = seed_promo(
        &conn,
        LoadBrand::Globe,
        "OLD50",
        cents("49.00"),
        PromoStatus::Inactive,
    );
    let phone = PhoneNumber::parse("09171234567").unwrap();
    let sale = create_sale(&mut conn, ts(2026, 11, 24, 9, 0, 0)).unwrap();

    assert!(matches!(
        add_load(
            &mut conn,
            sale.id,
            NewELoadLine {
                brand: LoadBrand::Globe,
                kind: LoadKind::Promo(PromoId::new(9999)),
                recipient: phone.clone(),
            },
        ),
        Err(SaleOpError::PromoNotFound(id)) if id == PromoId::new(9999)
    ));
    assert!(matches!(
        add_load(
            &mut conn,
            sale.id,
            NewELoadLine {
                brand: LoadBrand::Globe,
                kind: LoadKind::Promo(inactive_promo),
                recipient: phone.clone(),
            },
        ),
        Err(SaleOpError::PromoInactive(id)) if id == inactive_promo
    ));
    assert!(matches!(
        add_load(
            &mut conn,
            sale.id,
            NewELoadLine {
                brand: LoadBrand::Smart,
                kind: LoadKind::Promo(active_promo),
                recipient: phone.clone(),
            },
        ),
        Err(SaleOpError::PromoBrandMismatch(id)) if id == active_promo
    ));

    let sale = add_load(
        &mut conn,
        sale.id,
        NewELoadLine {
            brand: LoadBrand::Globe,
            kind: LoadKind::Promo(active_promo),
            recipient: phone,
        },
    )
    .unwrap();
    assert_eq!(sale.loads.len(), 1);
    assert_eq!(sale.loads[0].id, line_id(1));
    assert_eq!(sale.loads[0].kind, LoadKind::Promo(active_promo));
    assert_eq!(sale.loads[0].price, cents("52.00"));
    assert_eq!(get_sale(&conn, sale.id).unwrap(), Some(sale.clone()));

    let (stored_amount, stored_price): (PriceCents, PriceCents) = conn
        .query_row(
            "SELECT load_amount_cents, price_cents FROM eload_line WHERE sale_id = ?1 AND line_no = ?2",
            params![sale.id, sale.loads[0].id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(stored_amount, cents("49.00"));
    assert_eq!(stored_price, cents("52.00"));
}

#[test]
fn resolve_load_while_paused_and_remove_load_rules() {
    let mut conn = open_in_memory().unwrap();
    let t1 = ts(2026, 11, 24, 9, 0, 0);
    let t2 = ts(2026, 11, 24, 9, 2, 0);
    let phone = PhoneNumber::parse("09171234567").unwrap();

    let sale = create_sale(&mut conn, t1).unwrap();
    let sale = add_load(
        &mut conn,
        sale.id,
        NewELoadLine {
            brand: LoadBrand::Globe,
            kind: LoadKind::Regular {
                amount: cents("20.00"),
            },
            recipient: phone.clone(),
        },
    )
    .unwrap();
    let sale = add_load(
        &mut conn,
        sale.id,
        NewELoadLine {
            brand: LoadBrand::Globe,
            kind: LoadKind::Regular {
                amount: cents("50.00"),
            },
            recipient: phone.clone(),
        },
    )
    .unwrap();
    let sale = add_load(
        &mut conn,
        sale.id,
        NewELoadLine {
            brand: LoadBrand::Globe,
            kind: LoadKind::Regular {
                amount: cents("30.00"),
            },
            recipient: phone.clone(),
        },
    )
    .unwrap();

    let l_pending = sale.loads[0].id;
    let l_sent = sale.loads[1].id;
    let l_failed = sale.loads[2].id;
    assert_eq!(
        (l_pending, l_sent, l_failed),
        (line_id(1), line_id(2), line_id(3))
    );

    // Pause, then resolve two loads while paused
    pause_sale(&mut conn, sale.id).unwrap();
    let sale = resolve_load(
        &mut conn,
        sale.id,
        l_sent,
        LoadOutcome::Sent {
            reference: Some("TX1".into()),
        },
        t2,
    )
    .unwrap();
    assert_eq!(sale.status, SaleStatus::Paused);
    let sale = resolve_load(&mut conn, sale.id, l_failed, LoadOutcome::Failed, t2).unwrap();
    assert_eq!(get_sale(&conn, sale.id).unwrap(), Some(sale.clone()));

    // Re-resolving fails
    assert!(matches!(
        resolve_load(&mut conn, sale.id, l_sent, LoadOutcome::Failed, t2),
        Err(SaleOpError::Sale(SaleError::LoadNotPending(id))) if id == l_sent
    ));

    // Removing while paused fails
    assert!(matches!(
        remove_load(&mut conn, sale.id, l_pending),
        Err(SaleOpError::Sale(SaleError::Paused))
    ));

    resume_sale(&mut conn, sale.id).unwrap();
    assert!(matches!(
        remove_load(&mut conn, sale.id, l_sent),
        Err(SaleOpError::Sale(SaleError::LoadNotPending(id))) if id == l_sent
    ));
    assert!(matches!(
        remove_load(&mut conn, sale.id, l_failed),
        Err(SaleOpError::Sale(SaleError::LoadNotPending(id))) if id == l_failed
    ));

    let after_remove = remove_load(&mut conn, sale.id, l_pending).unwrap();
    assert_eq!(after_remove.loads.len(), 2);
    assert!(after_remove.loads.iter().all(|l| l.id != l_pending));
    assert_eq!(get_sale(&conn, sale.id).unwrap(), Some(after_remove));

    // Adding another load after removing line 1 assigns line_no = 4 without colliding
    let after_readd = add_load(
        &mut conn,
        sale.id,
        NewELoadLine {
            brand: LoadBrand::Globe,
            kind: LoadKind::Regular {
                amount: cents("15.00"),
            },
            recipient: phone,
        },
    )
    .unwrap();
    assert_eq!(after_readd.loads.last().unwrap().id, line_id(4));
    assert_eq!(get_sale(&conn, sale.id).unwrap(), Some(after_readd));
}

#[test]
fn cancel_sale_rejected_when_sent_load_exists_but_allowed_with_pending_or_failed() {
    let mut conn = open_in_memory().unwrap();
    let t1 = ts(2026, 11, 24, 9, 0, 0);
    let t2 = ts(2026, 11, 24, 9, 5, 0);
    let phone = PhoneNumber::parse("09171234567").unwrap();

    // Pending + failed -> cancel allowed
    let s1 = create_sale(&mut conn, t1).unwrap();
    let s1 = add_load(
        &mut conn,
        s1.id,
        NewELoadLine {
            brand: LoadBrand::Globe,
            kind: LoadKind::Regular {
                amount: cents("50.00"),
            },
            recipient: phone.clone(),
        },
    )
    .unwrap();
    let s1 = add_load(
        &mut conn,
        s1.id,
        NewELoadLine {
            brand: LoadBrand::Globe,
            kind: LoadKind::Regular {
                amount: cents("20.00"),
            },
            recipient: phone.clone(),
        },
    )
    .unwrap();
    resolve_load(&mut conn, s1.id, s1.loads[0].id, LoadOutcome::Failed, t2).unwrap();
    let cancelled = cancel_sale(&mut conn, s1.id, t2).unwrap();
    assert_eq!(cancelled.status, SaleStatus::Cancelled { cancelled_at: t2 });

    // Sent load -> cancel rejected and status stays OnGoing
    let s2 = create_sale(&mut conn, t1).unwrap();
    let s2 = add_load(
        &mut conn,
        s2.id,
        NewELoadLine {
            brand: LoadBrand::Globe,
            kind: LoadKind::Regular {
                amount: cents("50.00"),
            },
            recipient: phone,
        },
    )
    .unwrap();
    resolve_load(
        &mut conn,
        s2.id,
        s2.loads[0].id,
        LoadOutcome::Sent { reference: None },
        t2,
    )
    .unwrap();
    assert!(matches!(
        cancel_sale(&mut conn, s2.id, t2),
        Err(SaleOpError::Sale(SaleError::HasSentLoads))
    ));
    assert_eq!(
        get_sale(&conn, s2.id).unwrap().unwrap().status,
        SaleStatus::OnGoing
    );
}

fn date(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

fn seed_batch(
    conn: &Connection,
    product_id: ProductId,
    qty_received: u32,
    qty_on_hand: u32,
    unit_cost: PriceCents,
    expiry: Option<NaiveDate>,
    received_at: DateTime<Utc>,
) -> BatchId {
    let total_cost = unit_cost * qty_received;
    conn.execute(
        "INSERT INTO stock_batch (product_id, qty_received, qty_on_hand, total_cost_cents, unit_cost_cents, expiry_date, received_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            product_id,
            qty_received,
            qty_on_hand,
            total_cost,
            unit_cost,
            expiry,
            received_at
        ],
    )
    .unwrap();
    BatchId::new(conn.last_insert_rowid())
}

fn batch_qty(conn: &Connection, id: BatchId) -> u32 {
    conn.query_row(
        "SELECT qty_on_hand FROM stock_batch WHERE id = ?1",
        params![id],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn complete_sale_deducts_fefo_skips_expired_uses_expiring_today_and_undated_last() {
    let mut conn = open_in_memory().unwrap();
    let today = date(2026, 11, 24);
    let t1 = ts(2026, 11, 24, 9, 0, 0);
    let t2 = ts(2026, 11, 24, 9, 10, 0);

    let pid = seed_product(
        &conn,
        "Paracetamol",
        pct("35"),
        None,
        &Category::Misc,
        ProductStatus::Active,
    );
    let b_expired = seed_batch(
        &conn,
        pid,
        10,
        10,
        cents("3.20"),
        Some(date(2026, 11, 23)),
        ts(2026, 10, 1, 8, 0, 0),
    );
    let b_undated = seed_batch(
        &conn,
        pid,
        5,
        5,
        cents("3.50"),
        None,
        ts(2026, 10, 2, 8, 0, 0),
    );
    let b_later = seed_batch(
        &conn,
        pid,
        3,
        3,
        cents("3.50"),
        Some(date(2027, 1, 15)),
        ts(2026, 10, 3, 8, 0, 0),
    );
    let b_today = seed_batch(
        &conn,
        pid,
        2,
        2,
        cents("3.40"),
        Some(today),
        ts(2026, 10, 4, 8, 0, 0),
    );

    let sale = create_sale(&mut conn, t1).unwrap();
    add_goods(&mut conn, sale.id, pid, 7, today).unwrap();

    let completed = complete_sale(&mut conn, sale.id, t2, today).unwrap();
    assert_eq!(completed.status, SaleStatus::Completed { completed_at: t2 });
    assert_eq!(get_sale(&conn, sale.id).unwrap(), Some(completed));

    // Expired untouched (10), today depleted (0), later depleted (0), undated took 2 (3 left)
    assert_eq!(batch_qty(&conn, b_expired), 10);
    assert_eq!(batch_qty(&conn, b_today), 0);
    assert_eq!(batch_qty(&conn, b_later), 0);
    assert_eq!(batch_qty(&conn, b_undated), 3);

    // product_stock reflects updated total on_hand (10 expired + 3 undated = 13)
    let product = get_product(&conn, pid, today).unwrap().unwrap();
    assert_eq!(product.on_hand, 13);
}

#[test]
fn complete_sale_mixed_goods_and_loads_persists_completed_status_and_total() {
    let mut conn = open_in_memory().unwrap();
    let today = date(2026, 11, 24);
    let t1 = ts(2026, 11, 24, 9, 0, 0);
    let t2 = ts(2026, 11, 24, 9, 3, 0);
    let t3 = ts(2026, 11, 24, 9, 5, 0);

    let pid = seed_product(
        &conn,
        "Water",
        pct("50"),
        None,
        &Category::Beverage,
        ProductStatus::Active,
    );
    let b1 = seed_batch(&conn, pid, 5, 5, cents("10.00"), None, t1);
    let phone = PhoneNumber::parse("09171234567").unwrap();

    let sale = create_sale(&mut conn, t1).unwrap();
    let sale = add_goods(&mut conn, sale.id, pid, 2, today).unwrap();
    let sale = add_load(
        &mut conn,
        sale.id,
        NewELoadLine {
            brand: LoadBrand::Globe,
            kind: LoadKind::Regular {
                amount: cents("50.00"),
            },
            recipient: phone.clone(),
        },
    )
    .unwrap();
    let sale = add_load(
        &mut conn,
        sale.id,
        NewELoadLine {
            brand: LoadBrand::Globe,
            kind: LoadKind::Regular {
                amount: cents("100.00"),
            },
            recipient: phone,
        },
    )
    .unwrap();

    resolve_load(
        &mut conn,
        sale.id,
        sale.loads[0].id,
        LoadOutcome::Sent {
            reference: Some("OK".into()),
        },
        t2,
    )
    .unwrap();
    resolve_load(
        &mut conn,
        sale.id,
        sale.loads[1].id,
        LoadOutcome::Failed,
        t2,
    )
    .unwrap();

    let completed = complete_sale(&mut conn, sale.id, t3, today).unwrap();
    assert_eq!(completed.status, SaleStatus::Completed { completed_at: t3 });
    assert_eq!(batch_qty(&conn, b1), 3);

    let summaries = list_sales(
        &conn,
        &SaleFilter {
            statuses: Some(vec![SaleStatusKind::Completed]),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].total, cents("80.00")); // 2*15 + 50 (failed 100 excluded)
    assert_eq!(summaries[0].goods_lines, 1);
    assert_eq!(summaries[0].load_lines, 2);
    assert_eq!(summaries[0].pending_loads, 0);
}

#[test]
fn complete_sale_with_only_sent_eload_succeeds_without_stock_changes() {
    let mut conn = open_in_memory().unwrap();
    let today = date(2026, 11, 24);
    let t1 = ts(2026, 11, 24, 9, 0, 0);
    let t2 = ts(2026, 11, 24, 9, 2, 0);

    let sale = create_sale(&mut conn, t1).unwrap();
    let sale = add_load(
        &mut conn,
        sale.id,
        NewELoadLine {
            brand: LoadBrand::Smart,
            kind: LoadKind::Regular {
                amount: cents("50.00"),
            },
            recipient: PhoneNumber::parse("09191234567").unwrap(),
        },
    )
    .unwrap();
    resolve_load(
        &mut conn,
        sale.id,
        sale.loads[0].id,
        LoadOutcome::Sent { reference: None },
        t2,
    )
    .unwrap();

    let completed = complete_sale(&mut conn, sale.id, t2, today).unwrap();
    assert_eq!(completed.status, SaleStatus::Completed { completed_at: t2 });
}

#[test]
fn complete_sale_rejects_pending_loads_paused_new_empty_and_all_failed_loads() {
    let mut conn = open_in_memory().unwrap();
    let today = date(2026, 11, 24);
    let t1 = ts(2026, 11, 24, 9, 0, 0);
    let t2 = ts(2026, 11, 24, 9, 5, 0);
    let phone = PhoneNumber::parse("09171234567").unwrap();

    assert!(matches!(
        complete_sale(&mut conn, SaleId::new(9999), t2, today),
        Err(SaleOpError::SaleNotFound(id)) if id == SaleId::new(9999)
    ));

    // New sale
    let s_new = create_sale(&mut conn, t1).unwrap();
    assert!(matches!(
        complete_sale(&mut conn, s_new.id, t2, today),
        Err(SaleOpError::Sale(SaleError::InvalidTransition {
            from: "new",
            to: "completed"
        }))
    ));

    // Empty ongoing sale
    resume_sale(&mut conn, s_new.id).unwrap();
    assert!(matches!(
        complete_sale(&mut conn, s_new.id, t2, today),
        Err(SaleOpError::Sale(SaleError::EmptySale))
    ));

    // Pending load -> PendingLoads
    let s_load = add_load(
        &mut conn,
        s_new.id,
        NewELoadLine {
            brand: LoadBrand::Globe,
            kind: LoadKind::Regular {
                amount: cents("50.00"),
            },
            recipient: phone,
        },
    )
    .unwrap();
    assert!(matches!(
        complete_sale(&mut conn, s_load.id, t2, today),
        Err(SaleOpError::Sale(SaleError::PendingLoads))
    ));

    // Paused sale -> InvalidTransition
    pause_sale(&mut conn, s_load.id).unwrap();
    assert!(matches!(
        complete_sale(&mut conn, s_load.id, t2, today),
        Err(SaleOpError::Sale(SaleError::InvalidTransition {
            from: "paused",
            to: "completed"
        }))
    ));

    // All-failed load sale -> EmptySale
    resolve_load(
        &mut conn,
        s_load.id,
        s_load.loads[0].id,
        LoadOutcome::Failed,
        t2,
    )
    .unwrap();
    resume_sale(&mut conn, s_load.id).unwrap();
    assert!(matches!(
        complete_sale(&mut conn, s_load.id, t2, today),
        Err(SaleOpError::Sale(SaleError::EmptySale))
    ));
}

#[test]
fn complete_sale_rolls_back_atomically_when_second_product_is_short_on_stock() {
    let mut conn = open_in_memory().unwrap();
    let today = date(2026, 11, 24);
    let t1 = ts(2026, 11, 24, 9, 0, 0);
    let t2 = ts(2026, 11, 24, 9, 5, 0);

    let p_a = seed_product(
        &conn,
        "Product A",
        pct("50"),
        None,
        &Category::Misc,
        ProductStatus::Active,
    );
    let p_b = seed_product(
        &conn,
        "Product B",
        pct("50"),
        None,
        &Category::Misc,
        ProductStatus::Active,
    );

    let b_a = seed_batch(
        &conn,
        p_a,
        10,
        10,
        cents("10.00"),
        Some(date(2027, 1, 1)),
        t1,
    );
    let b_b_exp = seed_batch(
        &conn,
        p_b,
        5,
        5,
        cents("20.00"),
        Some(date(2026, 11, 23)),
        t1,
    );
    let b_b_ok = seed_batch(&conn, p_b, 1, 1, cents("20.00"), Some(date(2027, 1, 1)), t1);

    let sale = create_sale(&mut conn, t1).unwrap();
    add_goods(&mut conn, sale.id, p_a, 3, today).unwrap();
    add_goods(&mut conn, sale.id, p_b, 2, today).unwrap();

    let err = complete_sale(&mut conn, sale.id, t2, today).unwrap_err();
    assert!(matches!(
        err,
        SaleOpError::Stock(StockError::InsufficientStock {
            product_id,
            requested: 2,
            available: 1,
        }) if product_id == p_b
    ));

    // Product A's stock was NOT deducted and sale stays OnGoing
    assert_eq!(batch_qty(&conn, b_a), 10);
    assert_eq!(batch_qty(&conn, b_b_exp), 5);
    assert_eq!(batch_qty(&conn, b_b_ok), 1);
    assert_eq!(
        get_sale(&conn, sale.id).unwrap().unwrap().status,
        SaleStatus::OnGoing
    );
}

#[test]
fn complete_sale_is_final_and_blocks_subsequent_edits_or_cancel() {
    let mut conn = open_in_memory().unwrap();
    let today = date(2026, 11, 24);
    let t1 = ts(2026, 11, 24, 9, 0, 0);
    let t2 = ts(2026, 11, 24, 9, 5, 0);

    let pid = seed_product(
        &conn,
        "Water",
        pct("50"),
        None,
        &Category::Beverage,
        ProductStatus::Active,
    );
    seed_batch(&conn, pid, 5, 5, cents("10.00"), None, t1);

    let sale = create_sale(&mut conn, t1).unwrap();
    add_goods(&mut conn, sale.id, pid, 1, today).unwrap();
    complete_sale(&mut conn, sale.id, t2, today).unwrap();

    assert!(matches!(
        add_goods(&mut conn, sale.id, pid, 1, today),
        Err(SaleOpError::Sale(SaleError::Closed))
    ));
    assert!(matches!(
        set_goods_qty(&mut conn, sale.id, pid, 2),
        Err(SaleOpError::Sale(SaleError::Closed))
    ));
    assert!(matches!(
        remove_goods(&mut conn, sale.id, pid),
        Err(SaleOpError::Sale(SaleError::Closed))
    ));
    assert!(matches!(
        add_load(
            &mut conn,
            sale.id,
            NewELoadLine {
                brand: LoadBrand::Globe,
                kind: LoadKind::Regular {
                    amount: cents("50.00"),
                },
                recipient: PhoneNumber::parse("09171234567").unwrap(),
            },
        ),
        Err(SaleOpError::Sale(SaleError::Closed))
    ));
    assert!(matches!(
        cancel_sale(&mut conn, sale.id, t2),
        Err(SaleOpError::Sale(SaleError::Closed))
    ));
    assert!(matches!(
        complete_sale(&mut conn, sale.id, t2, today),
        Err(SaleOpError::Sale(SaleError::Closed))
    ));
}

#[test]
fn rejects_total_overflow_on_goods_and_load_without_breaking_list_sales() {
    let mut conn = open_in_memory().unwrap();
    let today = date(2026, 11, 24);
    conn.execute(
        "UPDATE eload_markup SET rate_bp = ?1 WHERE network = ?2",
        params![MarkupRate::try_from("2").unwrap(), Network::Smart],
    )
    .unwrap();

    let expensive = seed_product(
        &conn,
        "Expensive Item",
        pct("25"),
        None,
        &Category::Misc,
        ProductStatus::Active,
    );
    seed_batch(
        &conn,
        expensive,
        10,
        10,
        cents("400.00"),
        None,
        ts(2026, 11, 24, 8, 0, 0),
    );
    let sale = create_sale(&mut conn, ts(2026, 11, 24, 9, 0, 0)).unwrap();

    // Stray barcode scan into qty box on a ₱500 item (100_000 * 50_000 > u32::MAX)
    assert!(matches!(
        add_goods(&mut conn, sale.id, expensive, 100_000, today),
        Err(SaleOpError::Sale(SaleError::TotalOverflow))
    ));

    let sale = add_goods(&mut conn, sale.id, expensive, 1, today).unwrap();
    assert!(matches!(
        set_goods_qty(&mut conn, sale.id, expensive, 100_000),
        Err(SaleOpError::Sale(SaleError::TotalOverflow))
    ));

    // Huge regular load amount with 2% markup must return TotalOverflow, not panic
    assert!(matches!(
        add_load(
            &mut conn,
            sale.id,
            NewELoadLine {
                brand: LoadBrand::Smart,
                kind: LoadKind::Regular {
                    amount: PriceCents::from_cents(u32::MAX),
                },
                recipient: PhoneNumber::parse("09191234567").unwrap(),
            },
        ),
        Err(SaleOpError::Sale(SaleError::TotalOverflow))
    ));

    // list_sales remains completely healthy
    let summaries = list_sales(&conn, &SaleFilter::default()).unwrap();
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].total, cents("500.00"));
}

#[test]
fn inactive_product_blocked_in_set_goods_qty_and_complete_sale_with_rollback() {
    let mut conn = open_in_memory().unwrap();
    let today = date(2026, 11, 24);
    let t1 = ts(2026, 11, 24, 9, 0, 0);
    let t2 = ts(2026, 11, 24, 9, 5, 0);

    let p_ok = seed_product(
        &conn,
        "Water",
        pct("50"),
        None,
        &Category::Beverage,
        ProductStatus::Active,
    );
    let p_recalled = seed_product(
        &conn,
        "Recalled Drug",
        pct("50"),
        None,
        &Category::Misc,
        ProductStatus::Active,
    );

    let b_ok = seed_batch(&conn, p_ok, 10, 10, cents("10.00"), None, t1);
    let b_recalled = seed_batch(&conn, p_recalled, 10, 10, cents("20.00"), None, t1);

    let sale = create_sale(&mut conn, t1).unwrap();
    add_goods(&mut conn, sale.id, p_ok, 2, today).unwrap();
    add_goods(&mut conn, sale.id, p_recalled, 1, today).unwrap();

    // Product deactivated while sale is open
    conn.execute(
        "UPDATE product SET status = 'inactive' WHERE id = ?1",
        params![p_recalled],
    )
    .unwrap();

    assert!(matches!(
        set_goods_qty(&mut conn, sale.id, p_recalled, 5),
        Err(SaleOpError::ProductInactive(id)) if id == p_recalled
    ));
    assert!(matches!(
        complete_sale(&mut conn, sale.id, t2, today),
        Err(SaleOpError::ProductInactive(id)) if id == p_recalled
    ));

    // Neither product's stock was deducted and sale remains OnGoing
    assert_eq!(batch_qty(&conn, b_ok), 10);
    assert_eq!(batch_qty(&conn, b_recalled), 10);
    assert_eq!(
        get_sale(&conn, sale.id).unwrap().unwrap().status,
        SaleStatus::OnGoing
    );

    // Cashier removes recalled item and completes the rest of the sale
    remove_goods(&mut conn, sale.id, p_recalled).unwrap();
    let completed = complete_sale(&mut conn, sale.id, t2, today).unwrap();
    assert_eq!(completed.status, SaleStatus::Completed { completed_at: t2 });
    assert_eq!(batch_qty(&conn, b_ok), 8);
    assert_eq!(batch_qty(&conn, b_recalled), 10);
}

#[test]
fn get_sale_works_inside_transaction_and_reads_consistent_wal_snapshot() {
    use pharmacia_core::db::open;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use std::thread;

    let path = std::env::temp_dir().join(format!(
        "pharmacia_wal_test_{}_{}.sqlite",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap_or(0)
    ));
    let mut writer = open(&path).unwrap();
    let reader = open(&path).unwrap();

    let today = date(2026, 11, 24);
    let pid = seed_product(
        &writer,
        "Water",
        pct("50"),
        None,
        &Category::Beverage,
        ProductStatus::Active,
    );
    seed_batch(
        &writer,
        pid,
        500,
        500,
        cents("10.00"),
        None,
        ts(2026, 11, 24, 8, 0, 0),
    );

    // Calling get_sale inside an existing transaction must succeed without nesting error
    let sale = create_sale(&mut writer, ts(2026, 11, 24, 9, 0, 0)).unwrap();
    {
        let tx = writer.transaction().unwrap();
        assert_eq!(get_sale(&tx, sale.id).unwrap(), Some(sale.clone()));
    }

    // Concurrent WAL snapshot consistency: reader must never observe SaleStatus::New with goods
    use std::sync::atomic::AtomicI64;

    let stop = Arc::new(AtomicBool::new(false));
    let stop_reader = Arc::clone(&stop);
    let active_sale_id = Arc::new(AtomicI64::new(0));
    let reader_sale_id = Arc::clone(&active_sale_id);

    let handle = thread::spawn(move || {
        while !stop_reader.load(Ordering::Acquire) {
            let raw_id = reader_sale_id.load(Ordering::Acquire);
            if raw_id == 0 {
                continue;
            }
            if let Some(s) = get_sale(&reader, SaleId::new(raw_id)).unwrap() {
                assert!(
                    !(s.status == SaleStatus::New && !s.goods.is_empty()),
                    "torn read observed: New sale {} had {} goods",
                    raw_id,
                    s.goods.len()
                );
            }
        }
    });

    for i in 0..300 {
        let s = create_sale(
            &mut writer,
            ts(2026, 11, 24, 9, 0, 0) + chrono::Duration::seconds(i),
        )
        .unwrap();
        active_sale_id.store(s.id.get(), Ordering::Release);
        thread::yield_now();
        add_goods(&mut writer, s.id, pid, 1, today).unwrap();
    }
    stop.store(true, Ordering::Release);
    handle.join().unwrap();

    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(format!("{}-wal", path.display()));
    let _ = std::fs::remove_file(format!("{}-shm", path.display()));
}

#[test]
fn complete_sale_records_fefo_batch_deductions_in_goods_line_batch() {
    use pharmacia_core::db::stock::receive_stock_batch;

    let mut conn = open_in_memory().unwrap();
    let p1 = seed_product(
        &conn,
        "Paracetamol",
        pct("25"),
        None,
        &Category::Medicine(Drug {
            brand_name: Some("Biogesic".into()),
            strength: "500 mg".into(),
        }),
        ProductStatus::Active,
    );

    let today = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
    let t_recv = ts(2026, 12, 1, 8, 0, 0);
    let b1 = receive_stock_batch(
        &mut conn,
        NewStockBatch {
            product_id: p1,
            qty_received: 3,
            total_cost: cents("12.00"),
            expiry: Some(NaiveDate::from_ymd_opt(2027, 1, 10).unwrap()),
            received_at: t_recv,
        },
    )
    .unwrap();
    let b2 = receive_stock_batch(
        &mut conn,
        NewStockBatch {
            product_id: p1,
            qty_received: 5,
            total_cost: cents("20.00"),
            expiry: Some(NaiveDate::from_ymd_opt(2027, 6, 10).unwrap()),
            received_at: t_recv,
        },
    )
    .unwrap();

    let s1 = create_sale(&mut conn, ts(2026, 12, 1, 9, 0, 0)).unwrap();
    add_goods(&mut conn, s1.id, p1, 5, today).unwrap();
    complete_sale(&mut conn, s1.id, ts(2026, 12, 1, 9, 5, 0), today).unwrap();

    let rows: Vec<(ProductId, BatchId, u32)> = {
        let mut stmt = conn
            .prepare(
                "SELECT product_id, batch_id, qty
                 FROM goods_line_batch
                 WHERE sale_id = ?1
                 ORDER BY batch_id ASC",
            )
            .unwrap();
        stmt.query_map(params![s1.id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    assert_eq!(rows, vec![(p1, b1.id, 3), (p1, b2.id, 2)]);

    // E-load-only sale records zero goods_line_batch rows
    let s_load = create_sale(&mut conn, ts(2026, 12, 1, 9, 10, 0)).unwrap();
    add_load(
        &mut conn,
        s_load.id,
        NewELoadLine {
            brand: LoadBrand::Smart,
            kind: LoadKind::Regular {
                amount: cents("50.00"),
            },
            recipient: PhoneNumber::parse("09181234567").unwrap(),
        },
    )
    .unwrap();
    resolve_load(
        &mut conn,
        s_load.id,
        line_id(1),
        LoadOutcome::Sent {
            reference: Some("REF1".into()),
        },
        ts(2026, 12, 1, 9, 11, 0),
    )
    .unwrap();
    complete_sale(&mut conn, s_load.id, ts(2026, 12, 1, 9, 12, 0), today).unwrap();

    let load_batch_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM goods_line_batch WHERE sale_id = ?1",
            params![s_load.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(load_batch_count, 0);
}

#[test]
fn list_sales_query_matches_hash_id_bare_digits_product_tokens_and_escapes_wildcards() {
    use pharmacia_core::db::stock::receive_stock_batch;

    let mut conn = open_in_memory().unwrap();
    let today = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
    let t_recv = ts(2026, 12, 1, 8, 0, 0);

    let p_biogesic_500 = seed_product(
        &conn,
        "Paracetamol",
        pct("25"),
        None,
        &Category::Medicine(Drug {
            brand_name: Some("Biogesic".into()),
            strength: "500 mg".into(),
        }),
        ProductStatus::Active,
    );
    let p_biogesic_250 = seed_product(
        &conn,
        "Paracetamol",
        pct("25"),
        None,
        &Category::Medicine(Drug {
            brand_name: Some("Biogesic".into()),
            strength: "250 mg".into(),
        }),
        ProductStatus::Active,
    );
    let p_ascorbic_500 = seed_product(
        &conn,
        "Ascorbic Acid",
        pct("25"),
        None,
        &Category::Medicine(Drug {
            brand_name: None,
            strength: "500 mg".into(),
        }),
        ProductStatus::Active,
    );
    let p_promo_pack = seed_product(
        &conn,
        "Promo 50% Pack",
        pct("25"),
        None,
        &Category::Misc,
        ProductStatus::Active,
    );
    let p_water = seed_product(
        &conn,
        "Mineral Water",
        pct("25"),
        None,
        &Category::Beverage,
        ProductStatus::Active,
    );

    for pid in [
        p_biogesic_500,
        p_biogesic_250,
        p_ascorbic_500,
        p_promo_pack,
        p_water,
    ] {
        receive_stock_batch(
            &mut conn,
            NewStockBatch {
                product_id: pid,
                qty_received: 10,
                total_cost: cents("40.00"),
                expiry: None,
                received_at: t_recv,
            },
        )
        .unwrap();
    }

    let s_biogesic = create_sale(&mut conn, ts(2026, 12, 1, 9, 0, 0)).unwrap();
    add_goods(&mut conn, s_biogesic.id, p_biogesic_500, 1, today).unwrap();
    complete_sale(&mut conn, s_biogesic.id, ts(2026, 12, 1, 9, 1, 0), today).unwrap();

    let s_ascorbic = create_sale(&mut conn, ts(2026, 12, 1, 9, 2, 0)).unwrap();
    add_goods(&mut conn, s_ascorbic.id, p_ascorbic_500, 1, today).unwrap();
    complete_sale(&mut conn, s_ascorbic.id, ts(2026, 12, 1, 9, 3, 0), today).unwrap();

    // Mixed sale with Biogesic 250 mg + Ascorbic 500 mg (must NOT match single-product "Biogesic 500")
    let s_split_tokens = create_sale(&mut conn, ts(2026, 12, 1, 9, 4, 0)).unwrap();
    add_goods(&mut conn, s_split_tokens.id, p_biogesic_250, 1, today).unwrap();
    add_goods(&mut conn, s_split_tokens.id, p_ascorbic_500, 1, today).unwrap();
    complete_sale(&mut conn, s_split_tokens.id, ts(2026, 12, 1, 9, 5, 0), today).unwrap();

    let s_wildcard = create_sale(&mut conn, ts(2026, 12, 1, 9, 6, 0)).unwrap();
    add_goods(&mut conn, s_wildcard.id, p_promo_pack, 1, today).unwrap();
    complete_sale(&mut conn, s_wildcard.id, ts(2026, 12, 1, 9, 7, 0), today).unwrap();

    // Explicit Sale #500 with no "500" in product fields
    conn.execute(
        "INSERT INTO sale (id, created_at, status, closed_at) VALUES (500, ?1, 'ongoing', NULL)",
        params![ts(2026, 12, 1, 9, 8, 0)],
    )
    .unwrap();
    let s_500 = SaleId::new(500);
    add_goods(&mut conn, s_500, p_water, 1, today).unwrap();
    complete_sale(&mut conn, s_500, ts(2026, 12, 1, 9, 9, 0), today).unwrap();

    let ids_for = |q: Option<&str>| -> Vec<SaleId> {
        list_sales(
            &conn,
            &SaleFilter {
                statuses: Some(vec![SaleStatusKind::Completed]),
                query: q.map(str::to_owned),
                ..Default::default()
            },
        )
        .unwrap()
        .into_iter()
        .map(|s| s.id)
        .collect()
    };

    // #<id> matches exact sale only
    assert_eq!(ids_for(Some(&format!("#{}", s_biogesic.id))), vec![s_biogesic.id]);
    assert_eq!(ids_for(Some("#500")), vec![s_500]);

    // Invalid #<...> queries return empty cleanly
    for bad in ["#", "#0", "#-1", "#abc"] {
        assert!(ids_for(Some(bad)).is_empty(), "expected empty for {bad}");
    }

    // Bare "500" matches both Sale #500 and "500 mg" medicine sales
    assert_eq!(
        ids_for(Some("500")),
        vec![s_500, s_split_tokens.id, s_ascorbic.id, s_biogesic.id]
    );

    // Multi-token product query matches only a single product line containing all tokens
    assert_eq!(ids_for(Some("Biogesic 500")), vec![s_biogesic.id]);

    // Wildcards are escaped
    assert_eq!(ids_for(Some("50%")), vec![s_wildcard.id]);

    // Blank query behaves as unfiltered
    assert_eq!(
        ids_for(Some("   ")),
        vec![
            s_500,
            s_wildcard.id,
            s_split_tokens.id,
            s_ascorbic.id,
            s_biogesic.id
        ]
    );
}
