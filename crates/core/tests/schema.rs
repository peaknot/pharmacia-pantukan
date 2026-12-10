use chrono::{DateTime, NaiveDate, Utc};
use pharmacia_core::db::open_in_memory;
use pharmacia_core::db::sql_types::{
    category_from_sql, category_to_sql, load_kind_from_sql, load_kind_to_sql, load_status_from_sql,
    load_status_to_sql, sale_status_from_sql, sale_status_to_sql,
};
use pharmacia_core::logic;
use pharmacia_core::model::{
    BatchId, Category, CategoryKind, Drug, ELoadLine, ELoadLineId, GoodsLine, LoadBrand, LoadKind,
    LoadStatus, MarkupRate, Network, PhoneNumber, PriceCents, ProductId, ProductStatus, PromoId,
    RefundId, Sale, SaleId, SaleStatus, SaleStatusKind,
};
use rusqlite::{Connection, params};

fn insert_product(
    conn: &Connection,
    name: &str,
    category: CategoryKind,
    markup_bp: i64,
    price_override_cents: Option<i64>,
) -> i64 {
    let strength = (category == CategoryKind::Medicine).then_some("500 mg");
    conn.execute(
        "INSERT INTO product (name, category, strength, markup_bp, price_override_cents) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![name, category, strength, markup_bp, price_override_cents],
    )
    .unwrap();
    conn.last_insert_rowid()
}

fn insert_sale(conn: &Connection, status: &str, closed_at: Option<DateTime<Utc>>) -> i64 {
    conn.execute(
        "INSERT INTO sale (created_at, status, closed_at) VALUES (?1, ?2, ?3)",
        params![Utc::now(), status, closed_at],
    )
    .unwrap();
    conn.last_insert_rowid()
}

#[test]
fn foreign_keys_enforced() {
    let conn = open_in_memory().unwrap();
    let sale_id = insert_sale(&conn, "ongoing", None);

    let err = conn
        .execute(
            "INSERT INTO goods_line (sale_id, product_id, qty, unit_cost_cents, unit_price_cents)
             VALUES (?1, 9999, 1, 80, 100)",
            params![sale_id],
        )
        .unwrap_err();
    assert!(err.to_string().contains("FOREIGN KEY"));
}

#[test]
fn conversions_round_trip() {
    let conn = open_in_memory().unwrap();
    let now = Utc::now();

    // Round-trip single-column types via SQLite SELECT ?1
    let price = PriceCents::try_from("125.50").unwrap();

    let got_price: PriceCents = conn
        .query_row("SELECT ?1", params![price], |r| r.get(0))
        .unwrap();
    assert_eq!(got_price, price);

    let max_price = PriceCents::from_cents(u32::MAX);
    let got_max_price: PriceCents = conn
        .query_row("SELECT ?1", params![max_price], |r| r.get(0))
        .unwrap();
    assert_eq!(got_max_price, max_price);

    for raw_rate in ["2.5", "150"] {
        let rate = MarkupRate::try_from(raw_rate).unwrap();

        let got_rate: MarkupRate = conn
            .query_row("SELECT ?1", params![rate], |r| r.get(0))
            .unwrap();
        assert_eq!(got_rate, rate);
    }

    let phone = PhoneNumber::parse("+639171234567").unwrap();

    let got_phone: PhoneNumber = conn
        .query_row("SELECT ?1", params![&phone], |r| r.get(0))
        .unwrap();
    assert_eq!(got_phone, phone);

    assert_eq!(
        conn.query_row("SELECT ?1", params![ProductId::new(7)], |r| r
            .get::<_, ProductId>(0))
            .unwrap(),
        ProductId::new(7)
    );

    assert_eq!(
        conn.query_row("SELECT ?1", params![BatchId::new(8)], |r| r.get::<_, BatchId>(0))
            .unwrap(),
        BatchId::new(8)
    );

    assert_eq!(
        conn.query_row("SELECT ?1", params![SaleId::new(9)], |r| r.get::<_, SaleId>(0))
            .unwrap(),
        SaleId::new(9)
    );

    assert_eq!(
        conn.query_row("SELECT ?1", params![PromoId::new(10)], |r| r
            .get::<_, PromoId>(0))
            .unwrap(),
        PromoId::new(10)
    );

    assert_eq!(
        conn.query_row("SELECT ?1", params![RefundId::new(12)], |r| r
            .get::<_, RefundId>(0))
            .unwrap(),
        RefundId::new(12)
    );

    let line_11 = ELoadLineId::new(11).unwrap();
    assert_eq!(
        conn.query_row("SELECT ?1", params![line_11], |r| r
            .get::<_, ELoadLineId>(0))
            .unwrap(),
        line_11
    );
    assert!(
        conn.query_row("SELECT 0", [], |r| r.get::<_, ELoadLineId>(0))
            .is_err()
    );
    assert!(
        conn.query_row("SELECT -1", [], |r| r.get::<_, ELoadLineId>(0))
            .is_err()
    );

    for status in [ProductStatus::Active, ProductStatus::Inactive] {
        let got: ProductStatus = conn
            .query_row("SELECT ?1", params![status], |r| r.get(0))
            .unwrap();
        assert_eq!(got, status);
    }

    for kind in [
        CategoryKind::Medicine,
        CategoryKind::Cosmetics,
        CategoryKind::Food,
        CategoryKind::Beverage,
        CategoryKind::Misc,
    ] {
        let got: CategoryKind = conn
            .query_row("SELECT ?1", params![kind], |r| r.get(0))
            .unwrap();
        assert_eq!(got, kind);
    }

    for brand in [
        LoadBrand::Smart,
        LoadBrand::Tnt,
        LoadBrand::Globe,
        LoadBrand::Tm,
    ] {
        let got: LoadBrand = conn
            .query_row("SELECT ?1", params![brand], |r| r.get(0))
            .unwrap();
        assert_eq!(got, brand);
    }

    for net in [Network::Smart, Network::Globe] {
        let got: Network = conn
            .query_row("SELECT ?1", params![net], |r| r.get(0))
            .unwrap();
        assert_eq!(got, net);
    }

    for kind in [
        SaleStatusKind::New,
        SaleStatusKind::OnGoing,
        SaleStatusKind::Paused,
        SaleStatusKind::Completed,
        SaleStatusKind::Cancelled,
    ] {
        let got: SaleStatusKind = conn
            .query_row("SELECT ?1", params![kind], |r| r.get(0))
            .unwrap();
        assert_eq!(got, kind);
    }
    let bad_sale_status: Result<SaleStatusKind, _> =
        conn.query_row("SELECT 'bogus'", [], |r| r.get(0));
    assert!(bad_sale_status.is_err());

    // Multi-column helpers
    for sale_status in [
        SaleStatus::New,
        SaleStatus::OnGoing,
        SaleStatus::Paused,
        SaleStatus::Completed { completed_at: now },
        SaleStatus::Cancelled { cancelled_at: now },
    ] {
        let (s, ts) = sale_status_to_sql(&sale_status);
        let (s_out, ts_out): (String, Option<DateTime<Utc>>) = conn
            .query_row("SELECT ?1, ?2", params![s, ts], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(sale_status_from_sql(&s_out, ts_out).unwrap(), sale_status);
    }

    let load_50 = PriceCents::try_from("50").unwrap();

    // Regular load carries its send amount in both directions
    let regular = LoadKind::Regular { amount: load_50 };
    let (promo_id, regular_amount) = load_kind_to_sql(regular);
    let (got_promo, got_amount): (Option<PromoId>, Option<PriceCents>) = conn
        .query_row("SELECT ?1, ?2", params![promo_id, regular_amount], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!(got_promo, None);
    assert_eq!(got_amount, Some(load_50));
    assert_eq!(
        load_kind_from_sql(got_promo, got_amount.unwrap()).unwrap(),
        regular
    );

    // Promo load stores promo_id; load_amount_cents is snapshotted from eload_promo in SQLite
    let promo = LoadKind::Promo(PromoId::new(42));
    let (promo_id, regular_amount) = load_kind_to_sql(promo);
    let (got_promo, got_amount): (Option<PromoId>, Option<PriceCents>) = conn
        .query_row("SELECT ?1, ?2", params![promo_id, regular_amount], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!(got_promo, Some(PromoId::new(42)));
    assert_eq!(got_amount, None);
    assert_eq!(load_kind_from_sql(got_promo, load_50).unwrap(), promo);

    for load_status in [
        LoadStatus::Pending,
        LoadStatus::Sent {
            at: now,
            reference: Some("REF99".into()),
        },
        LoadStatus::Sent {
            at: now,
            reference: None,
        },
        LoadStatus::Failed { at: now },
    ] {
        let (s, ts, rf) = load_status_to_sql(&load_status);
        let (s_out, ts_out, rf_out): (String, Option<DateTime<Utc>>, Option<String>) = conn
            .query_row("SELECT ?1, ?2, ?3", params![s, ts, rf], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .unwrap();
        assert_eq!(
            load_status_from_sql(&s_out, ts_out, rf_out).unwrap(),
            load_status
        );
    }

    // Bad values return an error instead of panicking
    let bad_phone: Result<PhoneNumber, _> =
        conn.query_row("SELECT 'not-a-phone'", [], |r| r.get(0));
    assert!(bad_phone.is_err());

    let bad_price: Result<PriceCents, _> = conn.query_row("SELECT -100", [], |r| r.get(0));
    assert!(bad_price.is_err());

    let overflow_price: Result<PriceCents, _> =
        conn.query_row("SELECT ?1", params![i64::from(u32::MAX) + 1], |r| r.get(0));
    assert!(overflow_price.is_err());

    let bad_rate: Result<MarkupRate, _> = conn.query_row("SELECT 100001", [], |r| r.get(0));
    assert!(bad_rate.is_err());

    let negative_rate: Result<MarkupRate, _> = conn.query_row("SELECT -1", [], |r| r.get(0));
    assert!(negative_rate.is_err());

    assert!(sale_status_from_sql("completed", None).is_err());
    assert!(load_status_from_sql("pending", None, Some("REF".into())).is_err());
    assert!(load_kind_from_sql(None, PriceCents::ZERO).is_err());
    assert!(load_kind_from_sql(Some(PromoId::new(42)), PriceCents::ZERO).is_err());

    // Multi-column Category conversion
    for category in [
        Category::Medicine(Drug {
            brand_name: Some("Biogesic".into()),
            strength: "500 mg".into(),
        }),
        Category::Medicine(Drug {
            brand_name: None,
            strength: "200 mg".into(),
        }),
        Category::Cosmetics,
        Category::Food,
        Category::Beverage,
        Category::Misc,
    ] {
        let (kind, brand, strength) = category_to_sql(&category);
        let (kind_out, brand_out, strength_out): (CategoryKind, Option<String>, Option<String>) =
            conn.query_row("SELECT ?1, ?2, ?3", params![kind, brand, strength], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .unwrap();
        assert_eq!(
            category_from_sql(kind_out, brand_out, strength_out).unwrap(),
            category
        );
    }

    assert!(category_from_sql(CategoryKind::Food, Some("Brand".into()), None).is_err());
    assert!(category_from_sql(CategoryKind::Beverage, None, Some("500 mg".into())).is_err());
    assert!(
        category_from_sql(
            CategoryKind::Misc,
            Some("Brand".into()),
            Some("10 mg".into())
        )
        .is_err()
    );
    assert!(category_from_sql(CategoryKind::Medicine, None, None).is_err());
    assert!(category_from_sql(CategoryKind::Medicine, Some("Biogesic".into()), None).is_err());
    assert!(
        category_from_sql(
            CategoryKind::Medicine,
            Some("   ".into()),
            Some("500 mg".into())
        )
        .is_err()
    );
    assert!(category_from_sql(CategoryKind::Medicine, None, Some("".into())).is_err());
    assert!(category_from_sql(CategoryKind::Medicine, None, Some("   ".into())).is_err());
}

#[test]
fn goods_checks() {
    let conn = open_in_memory().unwrap();

    // Negative or out-of-range markup_bp
    for bad_markup in [-1, 100_001] {
        assert!(
            conn.execute(
                "INSERT INTO product (name, category, markup_bp) VALUES ('Bad', 'misc', ?1)",
                params![bad_markup],
            )
            .is_err()
        );
    }

    // Negative price_override_cents
    assert!(
        conn.execute(
            "INSERT INTO product (name, category, markup_bp, price_override_cents) VALUES ('Bad', 'misc', 3000, -1)",
            [],
        )
        .is_err()
    );

    // Zero / low manual price override (clearance/discount) and NULL override are allowed
    assert!(
        conn.execute(
            "INSERT INTO product (name, category, markup_bp, price_override_cents) VALUES ('Clearance', 'misc', 0, 300)",
            [],
        )
        .is_ok()
    );
    assert!(
        conn.execute(
            "INSERT INTO product (name, category, markup_bp, price_override_cents) VALUES ('Free', 'misc', 100000, 0)",
            [],
        )
        .is_ok()
    );

    // Unbranded medicine with required strength (brand_name = NULL, strength = '500 mg') is allowed
    assert!(
        conn.execute(
            "INSERT INTO product (name, category, strength, markup_bp) VALUES ('Paracetamol', 'medicine', '500 mg', 3500)",
            [],
        )
        .is_ok()
    );

    // Medicine without strength (strength = NULL) -> rejected for both unbranded and branded
    for brand in [None, Some("Biogesic")] {
        assert!(
            conn.execute(
                "INSERT INTO product (name, category, brand_name, markup_bp)
                 VALUES ('Paracetamol', 'medicine', ?1, 3500)",
                params![brand],
            )
            .is_err()
        );
    }

    // Blank or whitespace-only brand_name or strength -> rejected
    for (brand, strength) in [
        (Some(""), Some("500 mg")),
        (Some("   "), Some("500 mg")),
        (None, Some("")),
        (None, Some("   ")),
    ] {
        assert!(
            conn.execute(
                "INSERT INTO product (name, category, brand_name, strength, markup_bp)
                 VALUES ('Paracetamol', 'medicine', ?1, ?2, 3500)",
                params![brand, strength],
            )
            .is_err()
        );
    }

    // Non-medicine product with brand_name or strength -> rejected on INSERT
    assert!(
        conn.execute(
            "INSERT INTO product (name, category, brand_name, markup_bp)
             VALUES ('SkyFlakes', 'food', 'M.Y. San', 4000)",
            [],
        )
        .is_err()
    );
    assert!(
        conn.execute(
            "INSERT INTO product (name, category, strength, markup_bp)
             VALUES ('SkyFlakes', 'food', '500 mg', 4000)",
            [],
        )
        .is_err()
    );

    // Updating a branded or unbranded medicine to a non-medicine category without clearing brand_name/strength -> rejected
    conn.execute(
        "INSERT INTO product (name, category, brand_name, strength, markup_bp)
         VALUES ('Paracetamol', 'medicine', 'Biogesic', '500 mg', 3500)",
        [],
    )
    .unwrap();
    let branded_pid = conn.last_insert_rowid();
    assert!(
        conn.execute(
            "UPDATE product SET category = 'food' WHERE id = ?1",
            params![branded_pid],
        )
        .is_err()
    );

    conn.execute(
        "INSERT INTO product (name, category, strength, markup_bp)
         VALUES ('Ibuprofen', 'medicine', '200 mg', 3500)",
        [],
    )
    .unwrap();
    let unbranded_pid = conn.last_insert_rowid();
    assert!(
        conn.execute(
            "UPDATE product SET category = 'food' WHERE id = ?1",
            params![unbranded_pid],
        )
        .is_err()
    );

    let pid = insert_product(&conn, "Paracetamol", CategoryKind::Medicine, 3500, None);

    // qty_on_hand > qty_received
    assert!(
        conn.execute(
            "INSERT INTO stock_batch (product_id, qty_received, qty_on_hand, total_cost_cents, unit_cost_cents, expiry_date, received_at)
             VALUES (?1, 10, 11, 3500, 350, '2027-01-01', ?2)",
            params![pid, Utc::now()],
        )
        .is_err()
    );

    // Negative batch total cost
    assert!(
        conn.execute(
            "INSERT INTO stock_batch (product_id, qty_received, qty_on_hand, total_cost_cents, unit_cost_cents, expiry_date, received_at)
             VALUES (?1, 10, 10, -1, 0, '2027-01-01', ?2)",
            params![pid, Utc::now()],
        )
        .is_err()
    );

    // Mismatched unit_cost_cents (not ceiling division) -> rejected
    for bad_unit in [3333, 3335] {
        assert!(
            conn.execute(
                "INSERT INTO stock_batch (product_id, qty_received, qty_on_hand, total_cost_cents, unit_cost_cents, expiry_date, received_at)
                 VALUES (?1, 3, 3, 10000, ?2, '2027-01-01', ?3)",
                params![pid, bad_unit, Utc::now()],
            )
            .is_err()
        );
    }

    // Ceiling unit_cost_cents and zero-cost batch -> accepted
    assert!(
        conn.execute(
            "INSERT INTO stock_batch (product_id, qty_received, qty_on_hand, total_cost_cents, unit_cost_cents, expiry_date, received_at)
             VALUES (?1, 3, 3, 10000, 3334, '2027-01-01', ?2)",
            params![pid, Utc::now()],
        )
        .is_ok()
    );
    assert!(
        conn.execute(
            "INSERT INTO stock_batch (product_id, qty_received, qty_on_hand, total_cost_cents, unit_cost_cents, expiry_date, received_at)
             VALUES (?1, 10, 10, 0, 0, '2027-01-01', ?2)",
            params![pid, Utc::now()],
        )
        .is_ok()
    );

    // Bad expiry date
    assert!(
        conn.execute(
            "INSERT INTO stock_batch (product_id, qty_received, qty_on_hand, total_cost_cents, unit_cost_cents, expiry_date, received_at)
             VALUES (?1, 10, 10, 3500, 350, '2027-02-30', ?2)",
            params![pid, Utc::now()],
        )
        .is_err()
    );

    // Negative goods_line unit cost
    let sale_id = insert_sale(&conn, "ongoing", None);
    assert!(
        conn.execute(
            "INSERT INTO goods_line (sale_id, product_id, qty, unit_cost_cents, unit_price_cents)
             VALUES (?1, ?2, 1, -1, 500)",
            params![sale_id, pid],
        )
        .is_err()
    );
}

#[test]
fn eload_checks() {
    let conn = open_in_memory().unwrap();
    let sale_id = insert_sale(&conn, "ongoing", None);

    // Non-positive line_no
    for bad_line_no in [0, -1] {
        assert!(
            conn.execute(
                "INSERT INTO eload_line (sale_id, line_no, brand, recipient, load_amount_cents, price_cents)
                 VALUES (?1, ?2, 'globe', '09171234567', 5000, 5200)",
                params![sale_id, bad_line_no],
            )
            .is_err()
        );
    }

    // Bad recipient
    assert!(
        conn.execute(
            "INSERT INTO eload_line (sale_id, line_no, brand, recipient, load_amount_cents, price_cents)
             VALUES (?1, 1, 'globe', '12345', 5000, 5200)",
            params![sale_id],
        )
        .is_err()
    );

    // Price below load amount
    assert!(
        conn.execute(
            "INSERT INTO eload_line (sale_id, line_no, brand, recipient, load_amount_cents, price_cents)
             VALUES (?1, 1, 'globe', '09171234567', 5000, 4900)",
            params![sale_id],
        )
        .is_err()
    );

    // Sent with no resolved_at
    assert!(
        conn.execute(
            "INSERT INTO eload_line (sale_id, line_no, brand, recipient, load_amount_cents, price_cents, status)
             VALUES (?1, 1, 'globe', '09171234567', 5000, 5200, 'sent')",
            params![sale_id],
        )
        .is_err()
    );

    // Reference on a pending line
    assert!(
        conn.execute(
            "INSERT INTO eload_line (sale_id, line_no, brand, recipient, load_amount_cents, price_cents, status, reference)
             VALUES (?1, 1, 'globe', '09171234567', 5000, 5200, 'pending', 'REF1')",
            params![sale_id],
        )
        .is_err()
    );

    // rate_bp > 10000
    assert!(
        conn.execute(
            "UPDATE eload_markup SET rate_bp = 10001 WHERE network = 'globe'",
            [],
        )
        .is_err()
    );

    // Promo load_amount_cents <= 0
    assert!(
        conn.execute(
            "INSERT INTO eload_promo (brand, code, load_amount_cents)
             VALUES ('globe', 'ZERO50', 0)",
            [],
        )
        .is_err()
    );

    // Blank promo code
    assert!(
        conn.execute(
            "INSERT INTO eload_promo (brand, code, load_amount_cents)
             VALUES ('globe', '   ', 5000)",
            [],
        )
        .is_err()
    );
}

#[test]
fn triggers() {
    let conn = open_in_memory().unwrap();
    let now = Utc::now();

    let food_id = insert_product(&conn, "SkyFlakes", CategoryKind::Food, 4000, None);

    // Globe promo on a Smart line -> rejected
    conn.execute(
        "INSERT INTO eload_promo (brand, code, load_amount_cents)
         VALUES ('globe', 'GOSURF50', 5000)",
        [],
    )
    .unwrap();
    let promo_id = conn.last_insert_rowid();

    let sale_id = insert_sale(&conn, "ongoing", None);
    assert!(
        conn.execute(
            "INSERT INTO eload_line (sale_id, line_no, brand, promo_id, recipient, load_amount_cents, price_cents)
             VALUES (?1, 1, 'smart', ?2, '09171234567', 5000, 5200)",
            params![sale_id, promo_id],
        )
        .is_err()
    );

    // Add a pending load -> completing fails
    conn.execute(
        "INSERT INTO eload_line (sale_id, line_no, brand, promo_id, recipient, load_amount_cents, price_cents)
         VALUES (?1, 1, 'globe', ?2, '09171234567', 5000, 5200)",
        params![sale_id, promo_id],
    )
    .unwrap();
    let load_id = conn.last_insert_rowid();

    assert!(
        conn.execute(
            "UPDATE sale SET status = 'completed', closed_at = ?1 WHERE id = ?2",
            params![now, sale_id],
        )
        .is_err()
    );

    // Mark load sent -> completing succeeds
    conn.execute(
        "UPDATE eload_line SET status = 'sent', resolved_at = ?1, reference = 'OK1' WHERE id = ?2",
        params![now, load_id],
    )
    .unwrap();
    conn.execute(
        "UPDATE sale SET status = 'completed', closed_at = ?1 WHERE id = ?2",
        params![now, sale_id],
    )
    .unwrap();

    // Reopening a completed sale -> rejected
    assert!(
        conn.execute(
            "UPDATE sale SET status = 'ongoing', closed_at = NULL WHERE id = ?1",
            params![sale_id],
        )
        .is_err()
    );

    // Adding a line to a closed sale -> rejected
    assert!(
        conn.execute(
            "INSERT INTO goods_line (sale_id, product_id, qty, unit_cost_cents, unit_price_cents)
             VALUES (?1, ?2, 1, 700, 1000)",
            params![sale_id, food_id],
        )
        .is_err()
    );
    assert!(
        conn.execute(
            "INSERT INTO eload_line (sale_id, line_no, brand, recipient, load_amount_cents, price_cents)
             VALUES (?1, 2, 'globe', '09171234567', 5000, 5200)",
            params![sale_id],
        )
        .is_err()
    );

    // Deleting a completed sale -> rejected
    assert!(
        conn.execute("DELETE FROM sale WHERE id = ?1", params![sale_id])
            .is_err()
    );

    // Deleting a new sale removes its lines
    let draft_id = insert_sale(&conn, "new", None);
    conn.execute(
        "INSERT INTO goods_line (sale_id, product_id, qty, unit_cost_cents, unit_price_cents)
         VALUES (?1, ?2, 2, 700, 1000)",
        params![draft_id, food_id],
    )
    .unwrap();
    conn.execute("DELETE FROM sale WHERE id = ?1", params![draft_id])
        .unwrap();
    let remaining: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM goods_line WHERE sale_id = ?1",
            params![draft_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(remaining, 0);
}

#[test]
fn views() {
    let conn = open_in_memory().unwrap();
    let now = Utc::now();

    // product_stock view: sold-out earlier batch + two batches with stock (5 + 3)
    let pid = insert_product(&conn, "Biogesic", CategoryKind::Medicine, 3500, None);
    conn.execute(
        "INSERT INTO stock_batch (product_id, qty_received, qty_on_hand, total_cost_cents, unit_cost_cents, expiry_date, received_at)
         VALUES (?1, 10, 0, 3200, 320, '2026-12-01', ?2)",
        params![pid, now],
    )
    .unwrap();

    conn.execute(
        "INSERT INTO stock_batch (product_id, qty_received, qty_on_hand, total_cost_cents, unit_cost_cents, expiry_date, received_at)
         VALUES (?1, 5, 5, 1750, 350, '2027-06-01', ?2)",
        params![pid, now],
    )
    .unwrap();

    conn.execute(
        "INSERT INTO stock_batch (product_id, qty_received, qty_on_hand, total_cost_cents, unit_cost_cents, expiry_date, received_at)
         VALUES (?1, 3, 3, 1020, 340, '2027-03-01', ?2)",
        params![pid, now],
    )
    .unwrap();

    let (on_hand, next_expiry): (i64, Option<NaiveDate>) = conn
        .query_row(
            "SELECT on_hand, next_expiry FROM product_stock WHERE product_id = ?1",
            params![pid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(on_hand, 8);
    assert_eq!(next_expiry, NaiveDate::from_ymd_opt(2027, 3, 1));

    // sale_total view matches logic::sale::compute_total
    let sale_id = insert_sale(&conn, "ongoing", None);
    conn.execute(
        "INSERT INTO goods_line (sale_id, product_id, qty, unit_cost_cents, unit_price_cents)
         VALUES (?1, ?2, 3, 350, 500)",
        params![sale_id, pid],
    )
    .unwrap();

    conn.execute(
        "INSERT INTO eload_line (sale_id, line_no, brand, recipient, load_amount_cents, price_cents, status, resolved_at, reference)
         VALUES (?1, 1, 'smart', '09191234567', 5000, 5100, 'sent', ?2, 'R1')",
        params![sale_id, now],
    )
    .unwrap();

    conn.execute(
        "INSERT INTO eload_line (sale_id, line_no, brand, recipient, load_amount_cents, price_cents, status, resolved_at)
         VALUES (?1, 2, 'globe', '09171234567', 10000, 10200, 'failed', ?2)",
        params![sale_id, now],
    )
    .unwrap();

    let view_total: PriceCents = conn
        .query_row(
            "SELECT total_cents FROM sale_total WHERE sale_id = ?1",
            params![sale_id],
            |r| r.get(0),
        )
        .unwrap();

    let sale = Sale {
        id: SaleId::new(sale_id),
        created_at: now,
        status: SaleStatus::OnGoing,
        goods: vec![GoodsLine {
            product_id: ProductId::new(pid),
            qty: 3,
            unit_price: PriceCents::from_cents(500),
        }],
        loads: vec![
            ELoadLine {
                id: ELoadLineId::new(1).unwrap(),
                brand: LoadBrand::Smart,
                kind: LoadKind::Regular {
                    amount: PriceCents::from_cents(5000),
                },
                recipient: PhoneNumber::parse("09191234567").unwrap(),
                price: PriceCents::from_cents(5100),
                status: LoadStatus::Sent {
                    at: now,
                    reference: Some("R1".into()),
                },
            },
            ELoadLine {
                id: ELoadLineId::new(2).unwrap(),
                brand: LoadBrand::Globe,
                kind: LoadKind::Regular {
                    amount: PriceCents::from_cents(10000),
                },
                recipient: PhoneNumber::parse("09171234567").unwrap(),
                price: PriceCents::from_cents(10200),
                status: LoadStatus::Failed { at: now },
            },
        ],
    };

    assert_eq!(view_total, logic::sale::compute_total(&sale));
    assert_eq!(view_total, PriceCents::try_from("66.00").unwrap());
}

#[test]
fn sale_line_unique_and_safety_triggers() {
    let conn = open_in_memory().unwrap();
    let now = Utc::now();
    let pid = insert_product(&conn, "Paracetamol", CategoryKind::Medicine, 3500, None);

    // Duplicate (sale_id, product_id) in goods_line -> rejected
    let dup_sale = insert_sale(&conn, "ongoing", None);
    conn.execute(
        "INSERT INTO goods_line (sale_id, product_id, qty, unit_cost_cents, unit_price_cents)
         VALUES (?1, ?2, 2, 350, 500)",
        params![dup_sale, pid],
    )
    .unwrap();
    assert!(
        conn.execute(
            "INSERT INTO goods_line (sale_id, product_id, qty, unit_cost_cents, unit_price_cents)
             VALUES (?1, ?2, 1, 350, 500)",
            params![dup_sale, pid],
        )
        .is_err()
    );

    // Duplicate (sale_id, line_no) in eload_line -> rejected, while same line_no on another sale succeeds
    conn.execute(
        "INSERT INTO eload_line (sale_id, line_no, brand, recipient, load_amount_cents, price_cents)
         VALUES (?1, 1, 'globe', '09171234567', 5000, 5200)",
        params![dup_sale],
    )
    .unwrap();
    assert!(
        conn.execute(
            "INSERT INTO eload_line (sale_id, line_no, brand, recipient, load_amount_cents, price_cents)
             VALUES (?1, 1, 'smart', '09191234567', 3000, 3100)",
            params![dup_sale],
        )
        .is_err()
    );

    // Completing an empty ongoing sale -> rejected
    let empty_sale = insert_sale(&conn, "ongoing", None);
    assert!(
        conn.execute(
            "UPDATE sale SET status = 'completed', closed_at = ?1 WHERE id = ?2",
            params![now, empty_sale],
        )
        .is_err()
    );

    // Completing a sale with only a failed load -> rejected
    let failed_only_sale = insert_sale(&conn, "ongoing", None);
    conn.execute(
        "INSERT INTO eload_line (sale_id, line_no, brand, recipient, load_amount_cents, price_cents, status, resolved_at)
         VALUES (?1, 1, 'globe', '09171234567', 5000, 5200, 'failed', ?2)",
        params![failed_only_sale, now],
    )
    .unwrap();
    let failed_load_id = conn.last_insert_rowid();
    assert!(
        conn.execute(
            "UPDATE sale SET status = 'completed', closed_at = ?1 WHERE id = ?2",
            params![now, failed_only_sale],
        )
        .is_err()
    );

    // Updating a failed load -> rejected
    assert!(
        conn.execute(
            "UPDATE eload_line SET status = 'sent', resolved_at = ?1 WHERE id = ?2",
            params![now, failed_load_id],
        )
        .is_err()
    );

    // Sale with a sent load: cannot cancel, cannot update or delete the sent load, cannot delete sale
    let sent_sale = insert_sale(&conn, "ongoing", None);
    conn.execute(
        "INSERT INTO eload_line (sale_id, line_no, brand, recipient, load_amount_cents, price_cents, status, resolved_at, reference)
         VALUES (?1, 1, 'smart', '09191234567', 5000, 5100, 'sent', ?2, 'REF1')",
        params![sent_sale, now],
    )
    .unwrap();
    let sent_load_id = conn.last_insert_rowid();

    assert!(
        conn.execute(
            "UPDATE sale SET status = 'cancelled', closed_at = ?1 WHERE id = ?2",
            params![now, sent_sale],
        )
        .is_err()
    );
    assert!(
        conn.execute(
            "UPDATE eload_line SET reference = 'OTHER' WHERE id = ?1",
            params![sent_load_id],
        )
        .is_err()
    );
    assert!(
        conn.execute(
            "DELETE FROM eload_line WHERE id = ?1",
            params![sent_load_id]
        )
        .is_err()
    );
    assert!(
        conn.execute("DELETE FROM sale WHERE id = ?1", params![sent_sale])
            .is_err()
    );

    // Completed sale lines cannot be updated or deleted
    conn.execute(
        "INSERT INTO goods_line (sale_id, product_id, qty, unit_cost_cents, unit_price_cents)
         VALUES (?1, ?2, 1, 350, 500)",
        params![sent_sale, pid],
    )
    .unwrap();
    let completed_goods_id = conn.last_insert_rowid();
    conn.execute(
        "UPDATE sale SET status = 'completed', closed_at = ?1 WHERE id = ?2",
        params![now, sent_sale],
    )
    .unwrap();

    assert!(
        conn.execute(
            "UPDATE goods_line SET qty = 5 WHERE id = ?1",
            params![completed_goods_id],
        )
        .is_err()
    );
    assert!(
        conn.execute(
            "DELETE FROM goods_line WHERE id = ?1",
            params![completed_goods_id],
        )
        .is_err()
    );

    // Cancelled sale lines cannot be updated or deleted
    let cancelled_sale = insert_sale(&conn, "ongoing", None);
    conn.execute(
        "INSERT INTO goods_line (sale_id, product_id, qty, unit_cost_cents, unit_price_cents)
         VALUES (?1, ?2, 2, 350, 500)",
        params![cancelled_sale, pid],
    )
    .unwrap();
    let cancelled_goods_id = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO eload_line (sale_id, line_no, brand, recipient, load_amount_cents, price_cents)
         VALUES (?1, 1, 'globe', '09171234567', 5000, 5200)",
        params![cancelled_sale],
    )
    .unwrap();
    let cancelled_load_id = conn.last_insert_rowid();
    conn.execute(
        "UPDATE sale SET status = 'cancelled', closed_at = ?1 WHERE id = ?2",
        params![now, cancelled_sale],
    )
    .unwrap();

    assert!(
        conn.execute(
            "UPDATE goods_line SET qty = 1 WHERE id = ?1",
            params![cancelled_goods_id],
        )
        .is_err()
    );
    assert!(
        conn.execute(
            "DELETE FROM goods_line WHERE id = ?1",
            params![cancelled_goods_id],
        )
        .is_err()
    );
    assert!(
        conn.execute(
            "UPDATE eload_line SET status = 'failed', resolved_at = ?1 WHERE id = ?2",
            params![now, cancelled_load_id],
        )
        .is_err()
    );
    assert!(
        conn.execute(
            "DELETE FROM eload_line WHERE id = ?1",
            params![cancelled_load_id],
        )
        .is_err()
    );

    // Reparenting an open sale's goods_line (with a distinct product) or eload_line into a completed sale -> rejected
    let pid2 = insert_product(&conn, "Ibuprofen", CategoryKind::Medicine, 4000, None);
    let open_donor = insert_sale(&conn, "ongoing", None);
    conn.execute(
        "INSERT INTO goods_line (sale_id, product_id, qty, unit_cost_cents, unit_price_cents)
         VALUES (?1, ?2, 1, 400, 600)",
        params![open_donor, pid2],
    )
    .unwrap();
    let donor_goods_id = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO eload_line (sale_id, line_no, brand, recipient, load_amount_cents, price_cents)
         VALUES (?1, 2, 'globe', '09171234567', 5000, 5200)",
        params![open_donor],
    )
    .unwrap();
    let donor_load_id = conn.last_insert_rowid();
    assert!(
        conn.execute(
            "UPDATE goods_line SET sale_id = ?1 WHERE id = ?2",
            params![sent_sale, donor_goods_id],
        )
        .is_err()
    );
    assert!(
        conn.execute(
            "UPDATE eload_line SET sale_id = ?1 WHERE id = ?2",
            params![sent_sale, donor_load_id],
        )
        .is_err()
    );

    // Deleting a new sale with a goods_line and pending eload_line still cascades cleanly
    let draft_sale = insert_sale(&conn, "new", None);
    conn.execute(
        "INSERT INTO goods_line (sale_id, product_id, qty, unit_cost_cents, unit_price_cents)
         VALUES (?1, ?2, 1, 350, 500)",
        params![draft_sale, pid],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO eload_line (sale_id, line_no, brand, recipient, load_amount_cents, price_cents)
         VALUES (?1, 1, 'globe', '09171234567', 5000, 5200)",
        params![draft_sale],
    )
    .unwrap();
    conn.execute("DELETE FROM sale WHERE id = ?1", params![draft_sale])
        .unwrap();
}

#[test]
fn refund_tables_enforce_completed_sale_valid_goods_qty_caps_and_immutability() {
    let conn = open_in_memory().unwrap();
    let prod = insert_product(&conn, "Biogesic", CategoryKind::Medicine, 2500, None);
    let other_prod = insert_product(&conn, "Water", CategoryKind::Beverage, 2500, None);
    conn.execute(
        "INSERT INTO stock_batch (product_id, qty_received, qty_on_hand, total_cost_cents, unit_cost_cents, received_at)
         VALUES (?1, 10, 10, 4000, 400, '2026-12-01T00:00:00Z')",
        params![prod],
    )
    .unwrap();
    let batch_id = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO stock_batch (product_id, qty_received, qty_on_hand, total_cost_cents, unit_cost_cents, received_at)
         VALUES (?1, 10, 10, 4000, 400, '2026-12-01T00:00:00Z')",
        params![prod],
    )
    .unwrap();
    let other_batch_id = conn.last_insert_rowid();

    // Non-completed sales ('new', 'ongoing', 'paused', 'cancelled') cannot receive refunds
    for (status, closed_at) in [
        ("new", None),
        ("ongoing", None),
        ("paused", None),
        ("cancelled", Some(Utc::now())),
    ] {
        let s_id = insert_sale(&conn, status, closed_at);
        let err = conn
            .execute(
                "INSERT INTO refund (sale_id, created_at, reason) VALUES (?1, '2026-12-02T01:00:00Z', 'wrong item')",
                params![s_id],
            )
            .unwrap_err();
        assert!(err.to_string().contains("completed"));
    }

    // Open sale accepts goods_line_batch while open, rejects qty <= 0, and cascades on delete
    let draft_sale = insert_sale(&conn, "ongoing", None);
    conn.execute(
        "INSERT INTO goods_line (sale_id, product_id, qty, unit_cost_cents, unit_price_cents)
         VALUES (?1, ?2, 2, 400, 500)",
        params![draft_sale, prod],
    )
    .unwrap();
    assert!(
        conn.execute(
            "INSERT INTO goods_line_batch (sale_id, product_id, batch_id, qty) VALUES (?1, ?2, ?3, 0)",
            params![draft_sale, prod, batch_id],
        )
        .is_err()
    );
    conn.execute(
        "INSERT INTO goods_line_batch (sale_id, product_id, batch_id, qty) VALUES (?1, ?2, ?3, 2)",
        params![draft_sale, prod, batch_id],
    )
    .unwrap();
    assert!(
        conn.execute(
            "UPDATE goods_line_batch SET qty = 1 WHERE sale_id = ?1 AND product_id = ?2 AND batch_id = ?3",
            params![draft_sale, prod, batch_id],
        )
        .is_err()
    );
    conn.execute("DELETE FROM sale WHERE id = ?1", params![draft_sale])
        .unwrap();

    // Completed sale with goods + sent e-load + failed e-load
    let completed_sale = insert_sale(&conn, "ongoing", None);
    conn.execute(
        "INSERT INTO goods_line (sale_id, product_id, qty, unit_cost_cents, unit_price_cents)
         VALUES (?1, ?2, 3, 400, 500)",
        params![completed_sale, prod],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO goods_line_batch (sale_id, product_id, batch_id, qty) VALUES (?1, ?2, ?3, 3)",
        params![completed_sale, prod, batch_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO eload_line (sale_id, line_no, brand, recipient, load_amount_cents, price_cents, status, resolved_at)
         VALUES (?1, 1, 'smart', '09181234567', 5000, 5200, 'sent', '2026-12-02T00:20:00Z')",
        params![completed_sale],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO eload_line (sale_id, line_no, brand, recipient, load_amount_cents, price_cents, status, resolved_at)
         VALUES (?1, 2, 'globe', '09171234567', 3000, 3100, 'failed', '2026-12-02T00:21:00Z')",
        params![completed_sale],
    )
    .unwrap();
    conn.execute(
        "UPDATE sale SET status = 'completed', closed_at = '2026-12-02T00:30:00Z' WHERE id = ?1",
        params![completed_sale],
    )
    .unwrap();

    // Cannot insert goods_line_batch after sale is completed
    assert!(
        conn.execute(
            "INSERT INTO goods_line_batch (sale_id, product_id, batch_id, qty) VALUES (?1, ?2, ?3, 1)",
            params![completed_sale, prod, other_batch_id],
        )
        .is_err()
    );

    // Blank reason rejected
    assert!(
        conn.execute(
            "INSERT INTO refund (sale_id, created_at, reason) VALUES (?1, '2026-12-02T01:00:00Z', '   ')",
            params![completed_sale],
        )
        .is_err()
    );

    // Valid partial refund of 2 units
    conn.execute(
        "INSERT INTO refund (sale_id, created_at, reason) VALUES (?1, '2026-12-02T01:00:00Z', 'wrong item')",
        params![completed_sale],
    )
    .unwrap();
    let r1 = conn.last_insert_rowid();

    // Product not in sale rejected
    assert!(
        conn.execute(
            "INSERT INTO refund_line (refund_id, product_id, qty, unit_price_cents) VALUES (?1, ?2, 1, 500)",
            params![r1, other_prod],
        )
        .is_err()
    );
    // Mismatched unit_price_cents rejected
    assert!(
        conn.execute(
            "INSERT INTO refund_line (refund_id, product_id, qty, unit_price_cents) VALUES (?1, ?2, 1, 600)",
            params![r1, prod],
        )
        .is_err()
    );

    conn.execute(
        "INSERT INTO refund_line (refund_id, product_id, qty, unit_price_cents) VALUES (?1, ?2, 2, 500)",
        params![r1, prod],
    )
    .unwrap();
    let rl1 = conn.last_insert_rowid();

    // Batch not in goods_line_batch rejected
    assert!(
        conn.execute(
            "INSERT INTO refund_line_batch (refund_id, product_id, batch_id, qty) VALUES (?1, ?2, ?3, 1)",
            params![r1, prod, other_batch_id],
        )
        .is_err()
    );
    // Batch qty exceeding refund_line.qty rejected
    assert!(
        conn.execute(
            "INSERT INTO refund_line_batch (refund_id, product_id, batch_id, qty) VALUES (?1, ?2, ?3, 3)",
            params![r1, prod, batch_id],
        )
        .is_err()
    );

    conn.execute(
        "INSERT INTO refund_line_batch (refund_id, product_id, batch_id, qty) VALUES (?1, ?2, ?3, 2)",
        params![r1, prod, batch_id],
    )
    .unwrap();

    // Second refund exceeding remaining 1 unit is rejected
    conn.execute(
        "INSERT INTO refund (sale_id, created_at, reason) VALUES (?1, '2026-12-02T02:00:00Z', 'extra')",
        params![completed_sale],
    )
    .unwrap();
    let r2 = conn.last_insert_rowid();
    assert!(
        conn.execute(
            "INSERT INTO refund_line (refund_id, product_id, qty, unit_price_cents) VALUES (?1, ?2, 2, 500)",
            params![r2, prod],
        )
        .is_err()
    );

    // Write-once triggers block updates and deletes on refund, refund_line, refund_line_batch, and closed goods_line_batch
    assert!(
        conn.execute("UPDATE refund SET reason = 'edited' WHERE id = ?1", params![r1])
            .is_err()
    );
    assert!(
        conn.execute("DELETE FROM refund WHERE id = ?1", params![r1])
            .is_err()
    );
    assert!(
        conn.execute("UPDATE refund_line SET qty = 1 WHERE id = ?1", params![rl1])
            .is_err()
    );
    assert!(
        conn.execute("DELETE FROM refund_line WHERE id = ?1", params![rl1])
            .is_err()
    );
    assert!(
        conn.execute(
            "UPDATE refund_line_batch SET qty = 1 WHERE refund_id = ?1 AND product_id = ?2 AND batch_id = ?3",
            params![r1, prod, batch_id],
        )
        .is_err()
    );
    assert!(
        conn.execute("DELETE FROM refund_line_batch WHERE refund_id = ?1", params![r1])
            .is_err()
    );
    assert!(
        conn.execute("DELETE FROM goods_line_batch WHERE sale_id = ?1", params![completed_sale])
            .is_err()
    );

    // sale_total reports goods_cents, total_cents, refunded_cents
    let (goods_c, total_c, ref_c): (i64, i64, i64) = conn
        .query_row(
            "SELECT goods_cents, total_cents, refunded_cents FROM sale_total WHERE sale_id = ?1",
            params![completed_sale],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!((goods_c, total_c, ref_c), (1500, 6700, 1000));
}
