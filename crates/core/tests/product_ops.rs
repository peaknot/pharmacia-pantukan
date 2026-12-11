use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use pharmacia_core::db::open_in_memory;
use pharmacia_core::db::product::{
    ProductOpError, create_product, get_product, list_products, update_product,
};
use pharmacia_core::db::sale::{add_goods, complete_sale, create_sale};
use pharmacia_core::db::stock::{
    StockOpError, discard_expired_batch, list_product_batches, receive_stock_batch,
};
use pharmacia_core::money::{MarkupRate, PriceCents};
use pharmacia_core::product::{
    Category, Drug, NewProduct, Product, ProductError, ProductFilter, ProductId, ProductStatus,
    ProductWithStock,
};
use pharmacia_core::stock::{BatchDiscard, BatchId, NewStockBatch, StockBatch, StockError};
use rusqlite::params;

fn date(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

fn ts(hour: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 20, hour, 0, 0).unwrap()
}

fn ts_ms(hour: u32, ms: u32) -> DateTime<Utc> {
    ts(hour) + chrono::Duration::milliseconds(i64::from(ms))
}

fn cents(s: &str) -> PriceCents {
    PriceCents::try_from(s).unwrap()
}

fn pct(s: &str) -> MarkupRate {
    MarkupRate::try_from(s).unwrap()
}

#[test]
fn create_and_get_medicine_and_retail_products_trims_and_starts_with_zero_stock() {
    let mut conn = open_in_memory().unwrap();
    let today = date(2026, 11, 26);

    let med = create_product(
        &mut conn,
        NewProduct {
            name: "  Paracetamol ".into(),
            size: Some(" 10s ".into()),
            markup: pct("35"),
            price_override: None,
            category: Category::Medicine(Drug {
                brand_name: Some(" Biogesic ".into()),
                strength: "\t500 mg ".into(),
            }),
            status: ProductStatus::Active,
        },
    )
    .unwrap();

    assert_eq!(med.name, "Paracetamol");
    assert_eq!(med.size.as_deref(), Some("10s"));
    assert_eq!(
        med.category,
        Category::Medicine(Drug {
            brand_name: Some("Biogesic".into()),
            strength: "500 mg".into(),
        })
    );
    assert_eq!(
        get_product(&conn, med.id, today).unwrap(),
        Some(ProductWithStock {
            product: med.clone(),
            unit_cost: None,
            price: None,
            on_hand: 0,
            expired_on_hand: 0,
            next_expiry: None,
        })
    );

    let unbranded = create_product(
        &mut conn,
        NewProduct {
            name: "Ibuprofen".into(),
            size: None,
            markup: pct("30"),
            price_override: Some(cents("4.50")), // manual override works even with 0 stock
            category: Category::Medicine(Drug {
                brand_name: None,
                strength: "200 mg tab".into(),
            }),
            status: ProductStatus::Active,
        },
    )
    .unwrap();
    assert_eq!(
        get_product(&conn, unbranded.id, today).unwrap(),
        Some(ProductWithStock {
            product: unbranded,
            unit_cost: None,
            price: Some(cents("4.50")),
            on_hand: 0,
            expired_on_hand: 0,
            next_expiry: None,
        })
    );
}

#[test]
fn update_product_modifies_fields_status_and_switches_categories_both_ways() {
    let mut conn = open_in_memory().unwrap();
    let today = date(2026, 11, 26);

    let created = create_product(
        &mut conn,
        NewProduct {
            name: "Vitamin C".into(),
            size: Some("30 ml".into()),
            markup: pct("35"),
            price_override: None,
            category: Category::Medicine(Drug {
                brand_name: Some("Ceelin".into()),
                strength: "100 mg/5 ml".into(),
            }),
            status: ProductStatus::Active,
        },
    )
    .unwrap();

    // Medicine -> Food must clear brand_name and strength in SQLite cleanly, and Inactive hides from default list.
    let updated_food = update_product(
        &mut conn,
        Product {
            id: created.id,
            name: "  Orange Gummies ".into(),
            size: None,
            markup: pct("40"),
            price_override: Some(cents("35.00")),
            category: Category::Food,
            status: ProductStatus::Inactive,
        },
    )
    .unwrap();

    assert_eq!(updated_food.name, "Orange Gummies");
    assert_eq!(updated_food.size, None);
    assert_eq!(updated_food.category, Category::Food);
    assert_eq!(updated_food.status, ProductStatus::Inactive);
    assert_eq!(
        get_product(&conn, created.id, today).unwrap(),
        Some(ProductWithStock {
            product: updated_food.clone(),
            unit_cost: None,
            price: Some(cents("35.00")),
            on_hand: 0,
            expired_on_hand: 0,
            next_expiry: None,
        })
    );
    assert!(list_products(&conn, &ProductFilter::default(), today).unwrap().is_empty());

    // Food -> Medicine + Active restores visibility.
    let updated_med = update_product(
        &mut conn,
        Product {
            id: created.id,
            name: "Ascorbic Acid".into(),
            size: Some("100s".into()),
            markup: pct("50"),
            price_override: None,
            category: Category::Medicine(Drug {
                brand_name: Some("Poten-Cee".into()),
                strength: "500 mg".into(),
            }),
            status: ProductStatus::Active,
        },
    )
    .unwrap();

    assert_eq!(
        list_products(&conn, &ProductFilter::default(), today).unwrap(),
        vec![ProductWithStock {
            product: updated_med,
            unit_cost: None,
            price: None,
            on_hand: 0,
            expired_on_hand: 0,
            next_expiry: None,
        }]
    );
}

#[test]
fn receive_stock_batch_updates_product_stock_and_orders_batches_fefo_then_depleted() {
    let mut conn = open_in_memory().unwrap();
    let today = date(2026, 11, 26);

    let med = create_product(
        &mut conn,
        NewProduct {
            name: "Amoxicillin".into(),
            size: None,
            markup: pct("30"),
            price_override: None,
            category: Category::Medicine(Drug {
                brand_name: Some("Amoxil".into()),
                strength: "500 mg".into(),
            }),
            status: ProductStatus::Active,
        },
    )
    .unwrap();

    let undated = receive_stock_batch(
        &mut conn,
        NewStockBatch {
            product_id: med.id,
            qty_received: 5,
            total_cost: cents("32.50"),
            expiry: None,
            received_at: ts(7),
        },
    )
    .unwrap();

    let tie_later = receive_stock_batch(
        &mut conn,
        NewStockBatch {
            product_id: med.id,
            qty_received: 4,
            total_cost: cents("28.00"),
            expiry: Some(date(2027, 2, 1)),
            received_at: ts_ms(8, 250),
        },
    )
    .unwrap();

    let tie_earlier = receive_stock_batch(
        &mut conn,
        NewStockBatch {
            product_id: med.id,
            qty_received: 3,
            total_cost: cents("21.00"),
            expiry: Some(date(2027, 2, 1)),
            received_at: ts_ms(8, 50),
        },
    )
    .unwrap();

    let soonest = receive_stock_batch(
        &mut conn,
        NewStockBatch {
            product_id: med.id,
            qty_received: 2,
            total_cost: cents("13.60"),
            expiry: Some(date(2026, 12, 15)),
            received_at: ts(10),
        },
    )
    .unwrap();

    assert_eq!(soonest.qty_on_hand, 2);

    let summary = get_product(&conn, med.id, today).unwrap().unwrap();
    assert_eq!(summary.on_hand, 14);
    assert_eq!(summary.next_expiry, Some(date(2026, 12, 15)));
    assert_eq!(summary.unit_cost, Some(cents("7.00")));
    assert_eq!(summary.price, Some(cents("10.00")));

    // Deplete `soonest` completely via checkout.
    let sale = create_sale(&mut conn, ts(11)).unwrap();
    add_goods(&mut conn, sale.id, med.id, 2, today).unwrap();
    complete_sale(&mut conn, sale.id, ts(11), today).unwrap();

    let after_sale = get_product(&conn, med.id, today).unwrap().unwrap();
    assert_eq!(after_sale.on_hand, 12);
    assert_eq!(after_sale.next_expiry, Some(date(2027, 2, 1)));
    assert_eq!(after_sale.unit_cost, Some(cents("7.00")));
    assert_eq!(after_sale.price, Some(cents("10.00")));

    let ordered: Vec<StockBatch> = list_product_batches(&conn, med.id).unwrap();
    let ordered_ids: Vec<_> = ordered.iter().map(|b| b.id).collect();
    assert_eq!(
        ordered_ids,
        vec![tie_earlier.id, tie_later.id, undated.id, soonest.id]
    );
    assert_eq!(ordered.last().unwrap().qty_on_hand, 0);

    // Depleting the ₱7.00 batches drops Option A unit_cost to ₱6.50 and price to ₱9.00.
    let sale2 = create_sale(&mut conn, ts(12)).unwrap();
    add_goods(&mut conn, sale2.id, med.id, 7, today).unwrap();
    complete_sale(&mut conn, sale2.id, ts(12), today).unwrap();

    let after_drop = get_product(&conn, med.id, today).unwrap().unwrap();
    assert_eq!(after_drop.on_hand, 5);
    assert_eq!(after_drop.unit_cost, Some(cents("6.50")));
    assert_eq!(after_drop.price, Some(cents("9.00")));

    // Receiving stock for an inactive product is allowed.
    let inactive = create_product(
        &mut conn,
        NewProduct {
            name: "Bandage".into(),
            size: None,
            markup: pct("50"),
            price_override: None,
            category: Category::Misc,
            status: ProductStatus::Inactive,
        },
    )
    .unwrap();
    let inactive_batch = receive_stock_batch(
        &mut conn,
        NewStockBatch {
            product_id: inactive.id,
            qty_received: 6,
            total_cost: cents("60.00"),
            expiry: None,
            received_at: ts(12),
        },
    )
    .unwrap();
    assert_eq!(inactive_batch.qty_on_hand, 6);
}

#[test]
fn receive_stock_batch_stores_total_cost_and_ceiling_unit_cost() {
    let mut conn = open_in_memory().unwrap();
    let prod = create_product(
        &mut conn,
        NewProduct {
            name: "Amoxicillin".into(),
            size: None,
            markup: pct("30"),
            price_override: None,
            category: Category::Misc,
            status: ProductStatus::Active,
        },
    )
    .unwrap();

    let uneven = receive_stock_batch(
        &mut conn,
        NewStockBatch {
            product_id: prod.id,
            qty_received: 3,
            total_cost: cents("100.00"),
            expiry: None,
            received_at: ts(8),
        },
    )
    .unwrap();
    assert_eq!(uneven.total_cost, cents("100.00"));
    assert_eq!(uneven.unit_cost, cents("33.34"));

    let zero_cost = receive_stock_batch(
        &mut conn,
        NewStockBatch {
            product_id: prod.id,
            qty_received: 10,
            total_cost: PriceCents::ZERO,
            expiry: None,
            received_at: ts(9),
        },
    )
    .unwrap();
    assert_eq!(zero_cost.total_cost, PriceCents::ZERO);
    assert_eq!(zero_cost.unit_cost, PriceCents::ZERO);

    let persisted = list_product_batches(&conn, prod.id).unwrap();
    assert_eq!(persisted, vec![uneven, zero_cost]);
}

#[test]
fn product_and_batch_ops_return_typed_errors_without_partial_writes() {
    let mut conn = open_in_memory().unwrap();
    let today = date(2026, 11, 26);

    let blank_name = create_product(
        &mut conn,
        NewProduct {
            name: "   ".into(),
            size: None,
            markup: pct("30"),
            price_override: None,
            category: Category::Misc,
            status: ProductStatus::Active,
        },
    )
    .unwrap_err();
    assert!(matches!(blank_name, ProductOpError::Product(ProductError::BlankName)));

    let blank_size = create_product(
        &mut conn,
        NewProduct {
            name: "Water".into(),
            size: Some(" ".into()),
            markup: pct("30"),
            price_override: None,
            category: Category::Beverage,
            status: ProductStatus::Active,
        },
    )
    .unwrap_err();
    assert!(matches!(blank_size, ProductOpError::Product(ProductError::BlankSize)));

    let blank_brand = create_product(
        &mut conn,
        NewProduct {
            name: "Paracetamol".into(),
            size: None,
            markup: pct("30"),
            price_override: None,
            category: Category::Medicine(Drug {
                brand_name: Some("".into()),
                strength: "500 mg".into(),
            }),
            status: ProductStatus::Active,
        },
    )
    .unwrap_err();
    assert!(matches!(blank_brand, ProductOpError::Product(ProductError::BlankBrandName)));

    for blank in ["", "\t"] {
        let blank_strength = create_product(
            &mut conn,
            NewProduct {
                name: "Paracetamol".into(),
                size: None,
                markup: pct("30"),
                price_override: None,
                category: Category::Medicine(Drug {
                    brand_name: None,
                    strength: blank.into(),
                }),
                status: ProductStatus::Active,
            },
        )
        .unwrap_err();
        assert!(matches!(blank_strength, ProductOpError::Product(ProductError::BlankStrength)));
    }

    let missing_id = ProductId::new(9999);
    let missing_update = update_product(
        &mut conn,
        Product {
            id: missing_id,
            name: "Missing".into(),
            size: None,
            markup: pct("30"),
            price_override: None,
            category: Category::Misc,
            status: ProductStatus::Active,
        },
    )
    .unwrap_err();
    assert!(matches!(missing_update, ProductOpError::ProductNotFound(id) if id == missing_id));

    let zero_qty = receive_stock_batch(
        &mut conn,
        NewStockBatch {
            product_id: missing_id,
            qty_received: 0,
            total_cost: cents("1.00"),
            expiry: None,
            received_at: ts(8),
        },
    )
    .unwrap_err();
    assert!(matches!(zero_qty, StockOpError::Stock(StockError::InvalidQty)));

    let missing_batch = receive_stock_batch(
        &mut conn,
        NewStockBatch {
            product_id: missing_id,
            qty_received: 5,
            total_cost: cents("5.00"),
            expiry: None,
            received_at: ts(8),
        },
    )
    .unwrap_err();
    assert!(matches!(missing_batch, StockOpError::ProductNotFound(id) if id == missing_id));

    // PriceOverflow guards on receive_stock_batch and update_product without partial writes.
    let overflow_prod = create_product(
        &mut conn,
        NewProduct {
            name: "Pricey Item".into(),
            size: None,
            markup: pct("2"),
            price_override: None,
            category: Category::Misc,
            status: ProductStatus::Active,
        },
    )
    .unwrap();
    let batch_overflow = receive_stock_batch(
        &mut conn,
        NewStockBatch {
            product_id: overflow_prod.id,
            qty_received: 1,
            total_cost: PriceCents::from_cents(u32::MAX),
            expiry: None,
            received_at: ts(8),
        },
    )
    .unwrap_err();
    assert!(matches!(batch_overflow, StockOpError::PriceOverflow));
    assert!(list_product_batches(&conn, overflow_prod.id).unwrap().is_empty());

    // Batch at ₱30,000,000.00 fits with 2% markup, but updating markup to 100% overflows u32 cents.
    receive_stock_batch(
        &mut conn,
        NewStockBatch {
            product_id: overflow_prod.id,
            qty_received: 1,
            total_cost: cents("30000000.00"),
            expiry: None,
            received_at: ts(9),
        },
    )
    .unwrap();
    let update_overflow = update_product(
        &mut conn,
        Product {
            markup: pct("100"),
            ..overflow_prod.clone()
        },
    )
    .unwrap_err();
    assert!(matches!(update_overflow, ProductOpError::PriceOverflow));
    assert_eq!(
        get_product(&conn, overflow_prod.id, today)
            .unwrap()
            .unwrap()
            .product
            .markup,
        pct("2")
    );

    // Setting a manual price_override bypasses computed markup overflow.
    let overridden = update_product(
        &mut conn,
        Product {
            markup: pct("100"),
            price_override: Some(cents("50.00")),
            ..overflow_prod
        },
    )
    .unwrap();
    assert_eq!(overridden.price_override, Some(cents("50.00")));

    assert!(list_product_batches(&conn, missing_id).unwrap().is_empty());
    assert_eq!(
        list_products(
            &conn,
            &ProductFilter {
                status: None,
                ..Default::default()
            },
            today,
        )
        .unwrap()
        .len(),
        1
    );
}

#[test]
fn discard_expired_batch_zeroes_stock_preserves_history_and_validates_errors() {
    let mut conn = open_in_memory().unwrap();
    let sale_day = date(2026, 11, 20);
    let discard_day = date(2026, 11, 26);
    let discard_at = ts(15);

    let med = create_product(
        &mut conn,
        NewProduct {
            name: "Amoxicillin".into(),
            size: None,
            markup: pct("40"),
            price_override: None,
            category: Category::Medicine(Drug {
                brand_name: Some("Amoxil".into()),
                strength: "250 mg cap".into(),
            }),
            status: ProductStatus::Active,
        },
    )
    .unwrap();

    // Receive 10 units expiring 2026-11-25, sell 6 while still valid -> 4 left when expired on 11-26.
    let expired_batch = receive_stock_batch(
        &mut conn,
        NewStockBatch {
            product_id: med.id,
            qty_received: 10,
            total_cost: cents("70.00"),
            expiry: Some(date(2026, 11, 25)),
            received_at: ts(8),
        },
    )
    .unwrap();

    let sale = create_sale(&mut conn, ts(9)).unwrap();
    add_goods(&mut conn, sale.id, med.id, 6, sale_day).unwrap();
    complete_sale(&mut conn, sale.id, ts(9), sale_day).unwrap();

    // Also add non-expired batches to verify error guards & ordering.
    let expiring_today = receive_stock_batch(
        &mut conn,
        NewStockBatch {
            product_id: med.id,
            qty_received: 5,
            total_cost: cents("35.00"),
            expiry: Some(discard_day),
            received_at: ts(10),
        },
    )
    .unwrap();
    let future_batch = receive_stock_batch(
        &mut conn,
        NewStockBatch {
            product_id: med.id,
            qty_received: 8,
            total_cost: cents("64.00"),
            expiry: Some(date(2027, 6, 1)),
            received_at: ts(11),
        },
    )
    .unwrap();
    let undated_batch = receive_stock_batch(
        &mut conn,
        NewStockBatch {
            product_id: med.id,
            qty_received: 3,
            total_cost: cents("21.00"),
            expiry: None,
            received_at: ts(12),
        },
    )
    .unwrap();

    // Missing batch -> BatchNotFound
    assert!(matches!(
        discard_expired_batch(&mut conn, BatchId::new(9999), discard_at, discard_day).unwrap_err(),
        StockOpError::BatchNotFound(id) if id == BatchId::new(9999)
    ));

    // Expiring today, future, and undated batches -> BatchNotExpired without mutating DB
    for valid_id in [expiring_today.id, future_batch.id, undated_batch.id] {
        assert!(matches!(
            discard_expired_batch(&mut conn, valid_id, discard_at, discard_day).unwrap_err(),
            StockOpError::Stock(StockError::BatchNotExpired { batch_id }) if batch_id == valid_id
        ));
    }

    // Discard the partially-sold expired batch -> 0 on hand, 4 discarded, sorted last in history.
    let discarded =
        discard_expired_batch(&mut conn, expired_batch.id, discard_at, discard_day).unwrap();
    assert_eq!(discarded.qty_on_hand, 0);
    assert_eq!(
        discarded.discarded,
        Some(BatchDiscard {
            qty: 4,
            discarded_at: discard_at,
        })
    );

    // Repeating discard on already-discarded batch -> BatchEmpty
    assert!(matches!(
        discard_expired_batch(&mut conn, expired_batch.id, discard_at, discard_day).unwrap_err(),
        StockOpError::Stock(StockError::BatchEmpty { batch_id }) if batch_id == expired_batch.id
    ));

    // Discarded batch sorts after active FEFO batches and persists BatchDiscard in SQLite.
    let batches = list_product_batches(&conn, med.id).unwrap();
    let ordered_ids: Vec<_> = batches.iter().map(|b| b.id).collect();
    assert_eq!(
        ordered_ids,
        vec![
            expiring_today.id,
            future_batch.id,
            undated_batch.id,
            expired_batch.id
        ]
    );
    assert_eq!(batches.last().unwrap(), &discarded);

    // Discard an expired-only product's sole batch -> on_hand == 0, cost/price fallback preserved.
    let solo = create_product(
        &mut conn,
        NewProduct {
            name: "Solo Med".into(),
            size: None,
            markup: pct("40"),
            price_override: None,
            category: Category::Misc,
            status: ProductStatus::Active,
        },
    )
    .unwrap();
    let solo_batch = receive_stock_batch(
        &mut conn,
        NewStockBatch {
            product_id: solo.id,
            qty_received: 4,
            total_cost: cents("28.00"),
            expiry: Some(date(2026, 10, 1)),
            received_at: ts(8),
        },
    )
    .unwrap();
    discard_expired_batch(&mut conn, solo_batch.id, discard_at, discard_day).unwrap();

    let after_solo_discard = get_product(&conn, solo.id, discard_day).unwrap().unwrap();
    assert_eq!(after_solo_discard.on_hand, 0);
    assert_eq!(after_solo_discard.next_expiry, None);
    assert_eq!(after_solo_discard.unit_cost, Some(cents("7.00")));
    assert_eq!(after_solo_discard.price, Some(cents("10.00")));
}

#[test]
fn stock_batch_discard_check_constraints_reject_invalid_states() {
    let mut conn = open_in_memory().unwrap();
    let prod = create_product(
        &mut conn,
        NewProduct {
            name: "Check Item".into(),
            size: None,
            markup: pct("30"),
            price_override: None,
            category: Category::Misc,
            status: ProductStatus::Active,
        },
    )
    .unwrap();
    let batch = receive_stock_batch(
        &mut conn,
        NewStockBatch {
            product_id: prod.id,
            qty_received: 5,
            total_cost: cents("50.00"),
            expiry: Some(date(2026, 10, 1)),
            received_at: ts(8),
        },
    )
    .unwrap();

    // qty_discarded > 0 with NULL discarded_at -> rejected
    assert!(
        conn.execute(
            "UPDATE stock_batch SET qty_on_hand = 0, qty_discarded = 5, discarded_at = NULL WHERE id = ?1",
            params![batch.id],
        )
        .is_err()
    );

    // qty_discarded == 0 with non-NULL discarded_at -> rejected
    assert!(
        conn.execute(
            "UPDATE stock_batch SET qty_discarded = 0, discarded_at = ?1 WHERE id = ?2",
            params![ts(10), batch.id],
        )
        .is_err()
    );

    // qty_on_hand + qty_discarded > qty_received -> rejected
    assert!(
        conn.execute(
            "UPDATE stock_batch SET qty_on_hand = 3, qty_discarded = 3, discarded_at = ?1 WHERE id = ?2",
            params![ts(10), batch.id],
        )
        .is_err()
    );
}
