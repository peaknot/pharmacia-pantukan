use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use pharmacia_core::db::open_in_memory;
use pharmacia_core::db::operations::product::{
    ProductOpError, create_product, get_product, list_product_batches, list_products,
    receive_stock_batch, update_product,
};
use pharmacia_core::db::operations::sale::{add_goods, complete_sale, create_sale};
use pharmacia_core::logic::product::ProductError;
use pharmacia_core::logic::stock::StockError;
use pharmacia_core::model::{
    Category, Drug, NewProduct, NewStockBatch, PriceCents, Product, ProductFilter, ProductId,
    ProductStatus, ProductWithStock, StockBatch,
};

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

#[test]
fn create_and_get_medicine_and_retail_products_trims_and_starts_with_zero_stock() {
    let mut conn = open_in_memory().unwrap();

    let med = create_product(
        &mut conn,
        NewProduct {
            name: "  Paracetamol ".into(),
            size: Some(" 10s ".into()),
            cost: cents("3.50"),
            price: cents("5.00"),
            category: Category::Medicine(Drug {
                brand_name: Some(" Biogesic ".into()),
                strength: Some("\t500 mg ".into()),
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
            strength: Some("500 mg".into()),
        })
    );
    assert_eq!(
        get_product(&conn, med.id).unwrap(),
        Some(ProductWithStock {
            product: med.clone(),
            on_hand: 0,
            next_expiry: None,
        })
    );

    let unbranded = create_product(
        &mut conn,
        NewProduct {
            name: "Ibuprofen".into(),
            size: None,
            cost: cents("6.00"),
            price: cents("4.50"), // clearance below cost is valid
            category: Category::Medicine(Drug {
                brand_name: None,
                strength: None,
            }),
            status: ProductStatus::Active,
        },
    )
    .unwrap();
    assert_eq!(
        get_product(&conn, unbranded.id).unwrap(),
        Some(ProductWithStock {
            product: unbranded,
            on_hand: 0,
            next_expiry: None,
        })
    );
}

#[test]
fn update_product_modifies_fields_status_and_switches_categories_both_ways() {
    let mut conn = open_in_memory().unwrap();

    let created = create_product(
        &mut conn,
        NewProduct {
            name: "Vitamin C".into(),
            size: Some("30 ml".into()),
            cost: cents("40.00"),
            price: cents("55.00"),
            category: Category::Medicine(Drug {
                brand_name: Some("Ceelin".into()),
                strength: Some("100 mg/5 ml".into()),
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
            cost: cents("25.00"),
            price: cents("35.00"),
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
        get_product(&conn, created.id).unwrap(),
        Some(ProductWithStock {
            product: updated_food.clone(),
            on_hand: 0,
            next_expiry: None,
        })
    );
    assert!(list_products(&conn, &ProductFilter::default()).unwrap().is_empty());

    // Food -> Medicine + Active restores visibility.
    let updated_med = update_product(
        &mut conn,
        Product {
            id: created.id,
            name: "Ascorbic Acid".into(),
            size: Some("100s".into()),
            cost: cents("120.00"),
            price: cents("180.00"),
            category: Category::Medicine(Drug {
                brand_name: Some("Poten-Cee".into()),
                strength: Some("500 mg".into()),
            }),
            status: ProductStatus::Active,
        },
    )
    .unwrap();

    assert_eq!(
        list_products(&conn, &ProductFilter::default()).unwrap(),
        vec![ProductWithStock {
            product: updated_med,
            on_hand: 0,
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
            cost: cents("7.00"),
            price: cents("10.00"),
            category: Category::Medicine(Drug {
                brand_name: Some("Amoxil".into()),
                strength: Some("500 mg".into()),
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

    let summary = get_product(&conn, med.id).unwrap().unwrap();
    assert_eq!(summary.on_hand, 14);
    assert_eq!(summary.next_expiry, Some(date(2026, 12, 15)));

    // Deplete `soonest` completely via checkout.
    let sale = create_sale(&mut conn, ts(11)).unwrap();
    add_goods(&mut conn, sale.id, med.id, 2).unwrap();
    complete_sale(&mut conn, sale.id, ts(11), today).unwrap();

    let after_sale = get_product(&conn, med.id).unwrap().unwrap();
    assert_eq!(after_sale.on_hand, 12);
    assert_eq!(after_sale.next_expiry, Some(date(2027, 2, 1)));

    let ordered: Vec<StockBatch> = list_product_batches(&conn, med.id).unwrap();
    let ordered_ids: Vec<_> = ordered.iter().map(|b| b.id).collect();
    assert_eq!(
        ordered_ids,
        vec![tie_earlier.id, tie_later.id, undated.id, soonest.id]
    );
    assert_eq!(ordered.last().unwrap().qty_on_hand, 0);

    // Receiving stock for an inactive product is allowed.
    let inactive = create_product(
        &mut conn,
        NewProduct {
            name: "Bandage".into(),
            size: None,
            cost: cents("10.00"),
            price: cents("15.00"),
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
            cost: cents("33.34"),
            price: cents("45.00"),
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

    let blank_name = create_product(
        &mut conn,
        NewProduct {
            name: "   ".into(),
            size: None,
            cost: cents("1.00"),
            price: cents("2.00"),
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
            cost: cents("5.00"),
            price: cents("10.00"),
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
            cost: cents("2.00"),
            price: cents("4.00"),
            category: Category::Medicine(Drug {
                brand_name: Some("".into()),
                strength: None,
            }),
            status: ProductStatus::Active,
        },
    )
    .unwrap_err();
    assert!(matches!(blank_brand, ProductOpError::Product(ProductError::BlankBrandName)));

    let blank_strength = create_product(
        &mut conn,
        NewProduct {
            name: "Paracetamol".into(),
            size: None,
            cost: cents("2.00"),
            price: cents("4.00"),
            category: Category::Medicine(Drug {
                brand_name: None,
                strength: Some("\t".into()),
            }),
            status: ProductStatus::Active,
        },
    )
    .unwrap_err();
    assert!(matches!(blank_strength, ProductOpError::Product(ProductError::BlankStrength)));

    let missing_id = ProductId(9999);
    let missing_update = update_product(
        &mut conn,
        Product {
            id: missing_id,
            name: "Missing".into(),
            size: None,
            cost: cents("1.00"),
            price: cents("2.00"),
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
    assert!(matches!(zero_qty, ProductOpError::Stock(StockError::InvalidQty)));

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
    assert!(matches!(missing_batch, ProductOpError::ProductNotFound(id) if id == missing_id));

    assert!(list_product_batches(&conn, missing_id).unwrap().is_empty());
    assert!(
        list_products(
            &conn,
            &ProductFilter {
                status: None,
                ..Default::default()
            }
        )
        .unwrap()
        .is_empty()
    );
}
