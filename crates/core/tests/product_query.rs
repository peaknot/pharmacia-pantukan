use chrono::{NaiveDate, Utc};
use pharmacia_core::SortDir;
use pharmacia_core::db::open_in_memory;
use pharmacia_core::db::product::{get_product, list_products, list_sellable_products};
use pharmacia_core::db::stock::{discard_expired_batch, list_product_batches};
use pharmacia_core::money::{MarkupRate, PriceCents};
use pharmacia_core::product::{
    Category, CategoryKind, Drug, ExpiryFilter, Product, ProductFilter, ProductId, ProductSortBy,
    ProductStatus, ProductWithStock, SellableProduct,
};
use pharmacia_core::stock::sellable_qty;
use rusqlite::{Connection, params};

fn date(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

fn cents(s: &str) -> PriceCents {
    PriceCents::try_from(s).unwrap()
}

fn pct(s: &str) -> MarkupRate {
    MarkupRate::try_from(s).unwrap()
}

fn today_ref() -> NaiveDate {
    date(2026, 11, 25)
}

fn insert_product(
    conn: &Connection,
    name: &str,
    size: Option<&str>,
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
        "INSERT INTO product (name, category, brand_name, strength, size, markup_bp, price_override_cents, status)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![name, kind, brand_name, strength, size, markup, price_override, status],
    )
    .unwrap();
    ProductId::new(conn.last_insert_rowid())
}

fn insert_batch(
    conn: &Connection,
    product_id: ProductId,
    qty_received: i32,
    qty_on_hand: i32,
    unit_cost: PriceCents,
    expiry: Option<NaiveDate>,
) {
    let total_cost = unit_cost * u32::try_from(qty_received).unwrap();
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
            Utc::now()
        ],
    )
    .unwrap();
}

struct CatalogIds {
    biogesic: ProductId,
    amox: ProductId,
    skyflakes: ProductId,
    shampoo: ProductId,
    water: ProductId,
    bandage: ProductId,
}

fn seed_catalog(conn: &Connection) -> CatalogIds {
    let biogesic = insert_product(
        conn,
        "Paracetamol",
        Some("10s"),
        pct("35"),
        None,
        &Category::Medicine(Drug {
            brand_name: Some("Biogesic".into()),
            strength: "500 mg tab".into(),
        }),
        ProductStatus::Active,
    );
    insert_batch(
        conn,
        biogesic,
        10,
        0,
        cents("3.20"),
        Some(date(2026, 1, 15)),
    );
    insert_batch(
        conn,
        biogesic,
        20,
        12,
        cents("3.50"),
        Some(date(2026, 12, 1)),
    );
    insert_batch(conn, biogesic, 15, 8, cents("3.60"), Some(date(2027, 6, 1)));

    let amox = insert_product(
        conn,
        "amoxicillin",
        None,
        pct("40"),
        None,
        &Category::Medicine(Drug {
            brand_name: Some("Amoxil".into()),
            strength: "250 mg cap".into(),
        }),
        ProductStatus::Active,
    );
    insert_batch(conn, amox, 10, 4, cents("7.00"), Some(date(2026, 10, 1)));

    let skyflakes = insert_product(
        conn,
        "SkyFlakes Crackers",
        Some("25g"),
        pct("40"),
        None,
        &Category::Food,
        ProductStatus::Active,
    );
    insert_batch(
        conn,
        skyflakes,
        30,
        15,
        cents("7.00"),
        Some(date(2027, 2, 15)),
    );

    let shampoo = insert_product(
        conn,
        "Herbal Shampoo",
        Some("200 ml"),
        pct("50"),
        None,
        &Category::Cosmetics,
        ProductStatus::Active,
    );
    insert_batch(conn, shampoo, 10, 6, cents("80.00"), None);

    let water = insert_product(
        conn,
        "Mineral Water",
        Some("500 ml"),
        pct("50"),
        None,
        &Category::Beverage,
        ProductStatus::Active,
    );

    let bandage = insert_product(
        conn,
        "Cotton Bandage",
        None,
        pct("75"),
        None,
        &Category::Misc,
        ProductStatus::Inactive,
    );
    insert_batch(
        conn,
        bandage,
        10,
        10,
        cents("20.00"),
        Some(date(2026, 11, 20)),
    );

    CatalogIds {
        biogesic,
        amox,
        skyflakes,
        shampoo,
        water,
        bandage,
    }
}

fn ids_of(items: &[ProductWithStock]) -> Vec<ProductId> {
    items.iter().map(|item| item.product.id).collect()
}

#[test]
fn get_product_returns_medicine_non_medicine_and_none() {
    let conn = open_in_memory().unwrap();
    let ids = seed_catalog(&conn);
    let today = today_ref();

    assert_eq!(
        get_product(&conn, ids.biogesic, today).unwrap(),
        Some(ProductWithStock {
            product: Product {
                id: ids.biogesic,
                name: "Paracetamol".into(),
                size: Some("10s".into()),
                markup: pct("35"),
                price_override: None,
                category: Category::Medicine(Drug {
                    brand_name: Some("Biogesic".into()),
                    strength: "500 mg tab".into(),
                }),
                status: ProductStatus::Active,
            },
            unit_cost: Some(cents("3.60")),
            price: Some(cents("5.00")),
            on_hand: 20,
            expired_on_hand: 0,
            next_expiry: Some(date(2026, 12, 1)),
        })
    );

    assert_eq!(
        get_product(&conn, ids.water, today).unwrap(),
        Some(ProductWithStock {
            product: Product {
                id: ids.water,
                name: "Mineral Water".into(),
                size: Some("500 ml".into()),
                markup: pct("50"),
                price_override: None,
                category: Category::Beverage,
                status: ProductStatus::Active,
            },
            unit_cost: None,
            price: None,
            on_hand: 0,
            expired_on_hand: 0,
            next_expiry: None,
        })
    );

    // Direct lookup by ID returns inactive products as well.
    assert_eq!(
        get_product(&conn, ids.bandage, today)
            .unwrap()
            .unwrap()
            .product
            .status,
        ProductStatus::Inactive
    );

    assert_eq!(get_product(&conn, ProductId::new(9999), today).unwrap(), None);
}

#[test]
fn unbranded_medicine_loads_without_brand() {
    let conn = open_in_memory().unwrap();
    let today = today_ref();
    let pid = insert_product(
        &conn,
        "Ibuprofen tab",
        None,
        pct("50"),
        None,
        &Category::Medicine(Drug {
            brand_name: None,
            strength: "200 mg tab".into(),
        }),
        ProductStatus::Active,
    );

    let expected = ProductWithStock {
        product: Product {
            id: pid,
            name: "Ibuprofen tab".into(),
            size: None,
            markup: pct("50"),
            price_override: None,
            category: Category::Medicine(Drug {
                brand_name: None,
                strength: "200 mg tab".into(),
            }),
            status: ProductStatus::Active,
        },
        unit_cost: None,
        price: None,
        on_hand: 0,
        expired_on_hand: 0,
        next_expiry: None,
    };

    assert_eq!(get_product(&conn, pid, today).unwrap(), Some(expected.clone()));
    assert_eq!(
        list_products(&conn, &ProductFilter::default(), today).unwrap(),
        vec![expected]
    );
}

#[test]
fn list_products_default_returns_active_sorted_by_name_nocase() {
    let conn = open_in_memory().unwrap();
    let today = today_ref();
    assert_eq!(
        list_products(&conn, &ProductFilter::default(), today).unwrap(),
        vec![]
    );

    let ids = seed_catalog(&conn);
    let results = list_products(&conn, &ProductFilter::default(), today).unwrap();

    assert_eq!(
        ids_of(&results),
        vec![
            ids.amox,
            ids.shampoo,
            ids.water,
            ids.biogesic,
            ids.skyflakes
        ]
    );
}

#[test]
fn text_search_matches_name_generic_brand_case_insensitively() {
    let conn = open_in_memory().unwrap();
    let ids = seed_catalog(&conn);
    let today = today_ref();

    // Generic name (stored in product.name)
    let by_generic = list_products(
        &conn,
        &ProductFilter {
            query: Some("PARACET".into()),
            ..Default::default()
        },
        today,
    )
    .unwrap();
    assert_eq!(ids_of(&by_generic), vec![ids.biogesic]);

    // Brand name match
    let by_brand = list_products(
        &conn,
        &ProductFilter {
            query: Some("amoxil".into()),
            ..Default::default()
        },
        today,
    )
    .unwrap();
    assert_eq!(ids_of(&by_brand), vec![ids.amox]);

    // Non-medicine product name match
    let by_name = list_products(
        &conn,
        &ProductFilter {
            query: Some("crackers".into()),
            ..Default::default()
        },
        today,
    )
    .unwrap();
    assert_eq!(ids_of(&by_name), vec![ids.skyflakes]);

    // No match
    let empty = list_products(
        &conn,
        &ProductFilter {
            query: Some("does-not-exist".into()),
            ..Default::default()
        },
        today,
    )
    .unwrap();
    assert!(empty.is_empty());

    // Inactive product excluded under default status, found with status: None
    let inactive_default = list_products(
        &conn,
        &ProductFilter {
            query: Some("bandage".into()),
            ..Default::default()
        },
        today,
    )
    .unwrap();
    assert!(inactive_default.is_empty());

    let inactive_all = list_products(
        &conn,
        &ProductFilter {
            query: Some("bandage".into()),
            status: None,
            ..Default::default()
        },
        today,
    )
    .unwrap();
    assert_eq!(ids_of(&inactive_all), vec![ids.bandage]);
}

#[test]
fn text_search_matches_strength_size_and_multi_word_queries() {
    let conn = open_in_memory().unwrap();
    let ids = seed_catalog(&conn);
    let today = today_ref();

    // Generic name + strength across separate columns
    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    query: Some("paracetamol 500".into()),
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![ids.biogesic]
    );

    // Generic name + strength
    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    query: Some("amoxicillin 250".into()),
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![ids.amox]
    );

    // Generic name + dosage form in strength
    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    query: Some("paracetamol tab".into()),
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![ids.biogesic]
    );

    // Brand name + strength with extra internal whitespace
    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    query: Some("biogesic   tab".into()),
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![ids.biogesic]
    );

    // Product name + size
    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    query: Some("water 500 ml".into()),
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![ids.water]
    );

    // Strength only and size only
    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    query: Some("500 mg".into()),
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![ids.biogesic]
    );
    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    query: Some("200 ml".into()),
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![ids.shampoo]
    );

    // Every token must match the same product
    assert!(
        list_products(
            &conn,
            &ProductFilter {
                query: Some("paracetamol 250".into()),
                ..Default::default()
            },
            today,
        )
        .unwrap()
        .is_empty()
    );
}

#[test]
fn text_search_handles_wildcards_and_blank_query() {
    let conn = open_in_memory().unwrap();
    let today = today_ref();

    let alcohol_pct = insert_product(
        &conn,
        "Alcohol 70% Solution",
        None,
        pct("35"),
        None,
        &Category::Misc,
        ProductStatus::Active,
    );
    let _alcohol_700 = insert_product(
        &conn,
        "Alcohol 700 ml",
        None,
        pct("35"),
        None,
        &Category::Misc,
        ProductStatus::Active,
    );
    let vit_underscore = insert_product(
        &conn,
        "Vitamin_C Drops",
        None,
        pct("40"),
        None,
        &Category::Misc,
        ProductStatus::Active,
    );
    let _vit_other = insert_product(
        &conn,
        "VitaminXC Drops",
        None,
        pct("40"),
        None,
        &Category::Misc,
        ProductStatus::Active,
    );
    let slash_item = insert_product(
        &conn,
        r"Path\Slash Item",
        None,
        pct("50"),
        None,
        &Category::Misc,
        ProductStatus::Active,
    );

    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    query: Some("70%".into()),
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![alcohol_pct]
    );

    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    query: Some("Vitamin_C".into()),
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![vit_underscore]
    );

    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    query: Some(r"Path\Slash".into()),
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![slash_item]
    );

    let unfiltered = list_products(&conn, &ProductFilter::default(), today).unwrap();
    let blank_query = list_products(
        &conn,
        &ProductFilter {
            query: Some("   \t\n  ".into()),
            ..Default::default()
        },
        today,
    )
    .unwrap();
    assert_eq!(blank_query, unfiltered);
}

#[test]
fn filters_by_category_and_status() {
    let conn = open_in_memory().unwrap();
    let ids = seed_catalog(&conn);
    let today = today_ref();

    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    category: Some(CategoryKind::Medicine),
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![ids.amox, ids.biogesic]
    );

    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    category: Some(CategoryKind::Food),
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![ids.skyflakes]
    );

    assert!(
        list_products(
            &conn,
            &ProductFilter {
                category: Some(CategoryKind::Misc),
                ..Default::default()
            },
            today,
        )
        .unwrap()
        .is_empty()
    );

    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    category: Some(CategoryKind::Misc),
                    status: Some(ProductStatus::Inactive),
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![ids.bandage]
    );

    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    status: None,
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![
            ids.amox,
            ids.bandage,
            ids.shampoo,
            ids.water,
            ids.biogesic,
            ids.skyflakes,
        ]
    );
}

#[test]
fn stock_and_price_bounds_and_inverted_ranges() {
    let conn = open_in_memory().unwrap();
    let ids = seed_catalog(&conn);
    let today = today_ref();

    // Inclusive price range [10.00, 15.00] excludes unstocked un-overridden `water` (price: None)
    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    min_price: Some(cents("10.00")),
                    max_price: Some(cents("15.00")),
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![ids.amox, ids.skyflakes]
    );

    // Single price bounds
    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    min_price: Some(cents("120.00")),
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![ids.shampoo]
    );
    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    max_price: Some(cents("5.00")),
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![ids.biogesic]
    );

    // Inverted price range
    assert!(
        list_products(
            &conn,
            &ProductFilter {
                min_price: Some(cents("50.00")),
                max_price: Some(cents("10.00")),
                ..Default::default()
            },
            today,
        )
        .unwrap()
        .is_empty()
    );

    // Inclusive stock range [6, 15]
    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    min_stock: Some(6),
                    max_stock: Some(15),
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![ids.shampoo, ids.skyflakes]
    );

    // Zero-batch product matches max_stock = 0 and is excluded by min_stock = 1
    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    max_stock: Some(0),
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![ids.water]
    );
    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    min_stock: Some(1),
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![ids.amox, ids.shampoo, ids.biogesic, ids.skyflakes]
    );

    // Inverted stock range
    assert!(
        list_products(
            &conn,
            &ProductFilter {
                min_stock: Some(10),
                max_stock: Some(5),
                ..Default::default()
            },
            today,
        )
        .unwrap()
        .is_empty()
    );

    // 0-batch product with manual price_override IS included in price bounds
    let overridden_zero_stock = insert_product(
        &conn,
        "Soda",
        Some("330 ml"),
        pct("30"),
        Some(cents("15.00")),
        &Category::Beverage,
        ProductStatus::Active,
    );
    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    min_price: Some(cents("10.00")),
                    max_price: Some(cents("15.00")),
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![ids.amox, ids.skyflakes, overridden_zero_stock]
    );
}

#[test]
fn expiry_filters_cover_all_four_modes() {
    let conn = open_in_memory().unwrap();
    let ids = seed_catalog(&conn);
    let today = today_ref();

    // Strictly before 2026-12-01 -> amox (2026-10-01); excludes biogesic (2026-12-01) and None
    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    expiry: Some(ExpiryFilter::Expired {
                        as_of: date(2026, 12, 1),
                    }),
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![ids.amox]
    );

    // On or before 2026-12-01 -> amox and biogesic
    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    expiry: Some(ExpiryFilter::ExpiringBy {
                        cutoff: date(2026, 12, 1),
                    }),
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![ids.amox, ids.biogesic]
    );

    // Between 2026-12-01 and 2027-02-15 (inclusive) -> biogesic and skyflakes
    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    expiry: Some(ExpiryFilter::Between {
                        from: date(2026, 12, 1),
                        to: date(2027, 2, 15),
                    }),
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![ids.biogesic, ids.skyflakes]
    );

    // Inverted Between -> empty
    assert!(
        list_products(
            &conn,
            &ProductFilter {
                expiry: Some(ExpiryFilter::Between {
                    from: date(2027, 3, 1),
                    to: date(2026, 12, 1),
                }),
                ..Default::default()
            },
            today,
        )
        .unwrap()
        .is_empty()
    );

    // NoExpiry -> undated (shampoo) and out-of-stock/no-batch (water)
    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    expiry: Some(ExpiryFilter::NoExpiry),
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![ids.shampoo, ids.water]
    );
}

#[test]
fn expiry_filters_ignore_sold_out_batches() {
    let conn = open_in_memory().unwrap();
    let ids = seed_catalog(&conn);
    let today = today_ref();

    // Add a product whose ONLY batch is sold-out and expired
    let sold_out_med = insert_product(
        &conn,
        "Cetirizine",
        None,
        pct("60"),
        None,
        &Category::Medicine(Drug {
            brand_name: None,
            strength: "10 mg".into(),
        }),
        ProductStatus::Active,
    );
    insert_batch(
        &conn,
        sold_out_med,
        10,
        0,
        cents("5.00"),
        Some(date(2026, 2, 1)),
    );

    // Neither biogesic (sold-out 2026-01-15 batch) nor sold_out_med (sold-out 2026-02-01 batch)
    // should match expiry filters before 2026-06-01.
    assert!(
        list_products(
            &conn,
            &ProductFilter {
                expiry: Some(ExpiryFilter::Expired {
                    as_of: date(2026, 6, 1),
                }),
                ..Default::default()
            },
            today,
        )
        .unwrap()
        .is_empty()
    );
    assert!(
        list_products(
            &conn,
            &ProductFilter {
                expiry: Some(ExpiryFilter::ExpiringBy {
                    cutoff: date(2026, 6, 1),
                }),
                ..Default::default()
            },
            today,
        )
        .unwrap()
        .is_empty()
    );

    // sold_out_med has on_hand = 0 and next_expiry = None
    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    max_stock: Some(0),
                    expiry: Some(ExpiryFilter::NoExpiry),
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![sold_out_med, ids.water]
    );
}

#[test]
fn sorting_covers_all_fields_directions_and_nulls_last() {
    let conn = open_in_memory().unwrap();
    let ids = seed_catalog(&conn);
    let today = today_ref();

    // Name Asc / Desc (case-insensitive)
    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    sort_by: ProductSortBy::Name,
                    sort_dir: SortDir::Asc,
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![
            ids.amox,
            ids.shampoo,
            ids.water,
            ids.biogesic,
            ids.skyflakes
        ]
    );
    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    sort_by: ProductSortBy::Name,
                    sort_dir: SortDir::Desc,
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![
            ids.skyflakes,
            ids.biogesic,
            ids.water,
            ids.shampoo,
            ids.amox
        ]
    );

    // Price Asc / Desc — unpriced `water` (None) sorts last in both directions;
    // tie at ₱10.00 breaks by name ASC: amox before skyflakes.
    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    sort_by: ProductSortBy::Price,
                    sort_dir: SortDir::Asc,
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![
            ids.biogesic,
            ids.amox,
            ids.skyflakes,
            ids.shampoo,
            ids.water
        ]
    );
    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    sort_by: ProductSortBy::Price,
                    sort_dir: SortDir::Desc,
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![
            ids.shampoo,
            ids.amox,
            ids.skyflakes,
            ids.biogesic,
            ids.water
        ]
    );

    // Stock Asc / Desc (0, 4, 6, 15, 20)
    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    sort_by: ProductSortBy::Stock,
                    sort_dir: SortDir::Asc,
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![
            ids.water,
            ids.amox,
            ids.shampoo,
            ids.skyflakes,
            ids.biogesic
        ]
    );
    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    sort_by: ProductSortBy::Stock,
                    sort_dir: SortDir::Desc,
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![
            ids.biogesic,
            ids.skyflakes,
            ids.shampoo,
            ids.amox,
            ids.water
        ]
    );

    // NextExpiry Asc / Desc — NULLs always last, tie-broken by name ASC (shampoo before water)
    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    sort_by: ProductSortBy::NextExpiry,
                    sort_dir: SortDir::Asc,
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![
            ids.amox,
            ids.biogesic,
            ids.skyflakes,
            ids.shampoo,
            ids.water
        ]
    );
    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    sort_by: ProductSortBy::NextExpiry,
                    sort_dir: SortDir::Desc,
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![
            ids.skyflakes,
            ids.biogesic,
            ids.amox,
            ids.shampoo,
            ids.water
        ]
    );
}

#[test]
fn sorting_breaks_same_generic_ties_by_brand_name() {
    let conn = open_in_memory().unwrap();
    let today = today_ref();

    // Insert in reverse brand order (Tempra -> Biogesic -> unbranded) so id order differs.
    let tempra = insert_product(
        &conn,
        "Paracetamol",
        None,
        pct("60"),
        Some(cents("8.00")),
        &Category::Medicine(Drug {
            brand_name: Some("Tempra".into()),
            strength: "250 mg/5 mL".into(),
        }),
        ProductStatus::Active,
    );
    let biogesic = insert_product(
        &conn,
        "Paracetamol",
        None,
        pct("60"),
        Some(cents("8.00")),
        &Category::Medicine(Drug {
            brand_name: Some("biogesic".into()),
            strength: "500 mg tab".into(),
        }),
        ProductStatus::Active,
    );
    let unbranded = insert_product(
        &conn,
        "Paracetamol",
        None,
        pct("60"),
        Some(cents("8.00")),
        &Category::Medicine(Drug {
            brand_name: None,
            strength: "500 mg tab".into(),
        }),
        ProductStatus::Active,
    );

    // Name Asc: unbranded generic first (NULLS FIRST), then brand A..Z
    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    sort_by: ProductSortBy::Name,
                    sort_dir: SortDir::Asc,
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![unbranded, biogesic, tempra]
    );

    // Name Desc: brand Z..A, then unbranded generic last (NULLS LAST)
    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    sort_by: ProductSortBy::Name,
                    sort_dir: SortDir::Desc,
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![tempra, biogesic, unbranded]
    );

    // Price Asc with equal prices breaks ties by name ASC, brand ASC NULLS FIRST
    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    sort_by: ProductSortBy::Price,
                    sort_dir: SortDir::Asc,
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![unbranded, biogesic, tempra]
    );
}

#[test]
fn search_distinguishes_same_generic_brands_and_strengths() {
    let conn = open_in_memory().unwrap();
    let today = today_ref();

    let tempra = insert_product(
        &conn,
        "Paracetamol",
        None,
        pct("60"),
        None,
        &Category::Medicine(Drug {
            brand_name: Some("Tempra".into()),
            strength: "250 mg/5 mL".into(),
        }),
        ProductStatus::Active,
    );
    let biogesic = insert_product(
        &conn,
        "Paracetamol",
        None,
        pct("60"),
        None,
        &Category::Medicine(Drug {
            brand_name: Some("Biogesic".into()),
            strength: "500 mg tab".into(),
        }),
        ProductStatus::Active,
    );
    let unbranded = insert_product(
        &conn,
        "Paracetamol",
        None,
        pct("50"),
        None,
        &Category::Medicine(Drug {
            brand_name: None,
            strength: "500 mg tab".into(),
        }),
        ProductStatus::Active,
    );

    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    query: Some("tempra".into()),
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![tempra]
    );

    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    query: Some("paracetamol".into()),
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![unbranded, biogesic, tempra]
    );

    assert_eq!(
        ids_of(
            &list_products(
                &conn,
                &ProductFilter {
                    query: Some("paracetamol 500".into()),
                    ..Default::default()
                },
                today,
            )
            .unwrap()
        ),
        vec![unbranded, biogesic]
    );
}

#[test]
fn combined_pos_and_inventory_filters() {
    let conn = open_in_memory().unwrap();
    let ids = seed_catalog(&conn);
    let today = today_ref();

    // POS checkout search: active medicines matching "paracetamol" with stock > 0
    let pos_results = list_products(
        &conn,
        &ProductFilter {
            query: Some("paracetamol".into()),
            category: Some(CategoryKind::Medicine),
            min_stock: Some(1),
            ..Default::default()
        },
        today,
    )
    .unwrap();
    assert_eq!(ids_of(&pos_results), vec![ids.biogesic]);

    // Inventory expiry alert: all statuses, in stock, expiring by 2026-12-01, soonest first
    let alert_results = list_products(
        &conn,
        &ProductFilter {
            status: None,
            min_stock: Some(1),
            expiry: Some(ExpiryFilter::ExpiringBy {
                cutoff: date(2026, 12, 1),
            }),
            sort_by: ProductSortBy::NextExpiry,
            sort_dir: SortDir::Asc,
            ..Default::default()
        },
        today,
    )
    .unwrap();
    assert_eq!(
        ids_of(&alert_results),
        vec![ids.amox, ids.bandage, ids.biogesic]
    );
}

#[test]
fn advancing_today_past_expensive_batch_expiry_updates_derived_cost_and_price() {
    let conn = open_in_memory().unwrap();
    let pid = insert_product(
        &conn,
        "Paracetamol",
        Some("10s"),
        pct("35"),
        None,
        &Category::Medicine(Drug {
            brand_name: Some("Biogesic".into()),
            strength: "500 mg".into(),
        }),
        ProductStatus::Active,
    );
    insert_batch(&conn, pid, 10, 5, cents("7.00"), Some(date(2026, 11, 26)));
    insert_batch(&conn, pid, 10, 10, cents("3.50"), Some(date(2027, 6, 1)));

    let on_expiry = get_product(&conn, pid, date(2026, 11, 26))
        .unwrap()
        .unwrap();
    assert_eq!(on_expiry.unit_cost, Some(cents("7.00")));
    assert_eq!(on_expiry.price, Some(cents("10.00")));

    // Next day, with zero DB writes, the expired ₱7.00 batch is skipped for ₱3.50.
    let day_after = get_product(&conn, pid, date(2026, 11, 27))
        .unwrap()
        .unwrap();
    assert_eq!(day_after.unit_cost, Some(cents("3.50")));
    assert_eq!(day_after.price, Some(cents("5.00")));
}

#[test]
fn list_sellable_products_excludes_expired_and_inactive_and_derives_pricing() {
    let conn = open_in_memory().unwrap();
    let ids = seed_catalog(&conn);
    let today = today_ref(); // 2026-11-25

    // Add an active medicine with mixed batches: 5 expired + 2 expiring today + 6 future, with override.
    let mixed_med = insert_product(
        &conn,
        "Cetirizine",
        Some("10s"),
        pct("50"),
        Some(cents("11.50")),
        &Category::Medicine(Drug {
            brand_name: Some("Alnix".into()),
            strength: "10 mg".into(),
        }),
        ProductStatus::Active,
    );
    insert_batch(&conn, mixed_med, 10, 5, cents("9.00"), Some(date(2026, 11, 24))); // expired
    insert_batch(&conn, mixed_med, 5, 2, cents("6.00"), Some(today)); // expiring today (eligible)
    insert_batch(&conn, mixed_med, 6, 6, cents("6.50"), Some(date(2027, 3, 1))); // future (eligible)

    let all = list_sellable_products(&conn, None, None, today).unwrap();

    // Inactive `bandage` is excluded; active rows sort by name NOCASE ASC.
    let got_ids: Vec<ProductId> = all.iter().map(|p| p.product.id).collect();
    assert_eq!(
        got_ids,
        vec![
            ids.amox,
            mixed_med,
            ids.shampoo,
            ids.water,
            ids.biogesic,
            ids.skyflakes,
        ]
    );

    // Every returned product's sellable_on_hand matches logic::stock::sellable_qty.
    for row in &all {
        let batches = list_product_batches(&conn, row.product.id).unwrap();
        assert_eq!(
            row.sellable_on_hand,
            sellable_qty(&batches, row.product.id, today)
        );
    }

    // Expired-only `amox`: 0 sellable, 4 expired, fallback unit_cost ₱7.00 -> ₱10.00 price, no sellable expiry.
    let amox_row = all.iter().find(|r| r.product.id == ids.amox).unwrap();
    assert_eq!(amox_row.sellable_on_hand, 0);
    assert_eq!(amox_row.expired_on_hand, 4);
    assert_eq!(amox_row.next_sellable_expiry, None);
    assert_eq!(amox_row.unit_cost, Some(cents("7.00")));
    assert_eq!(amox_row.price, Some(cents("10.00")));

    // Mixed `Cetirizine`: 8 sellable (2 + 6), 5 expired, next_sellable_expiry == today,
    // unit_cost ignores expired ₱9.00 batch -> ₱6.50, price uses override ₱11.50.
    let mixed_row = all.iter().find(|r| r.product.id == mixed_med).unwrap();
    assert_eq!(mixed_row.sellable_on_hand, 8);
    assert_eq!(mixed_row.expired_on_hand, 5);
    assert_eq!(mixed_row.next_sellable_expiry, Some(today));
    assert_eq!(mixed_row.unit_cost, Some(cents("6.50")));
    assert_eq!(mixed_row.price, Some(cents("11.50")));

    // Undated `shampoo`: 6 sellable, 0 expired, next_sellable_expiry == None.
    let shampoo_row = all.iter().find(|r| r.product.id == ids.shampoo).unwrap();
    assert_eq!(
        shampoo_row,
        &SellableProduct {
            product: shampoo_row.product.clone(),
            unit_cost: Some(cents("80.00")),
            price: Some(cents("120.00")),
            sellable_on_hand: 6,
            expired_on_hand: 0,
            next_sellable_expiry: None,
        }
    );

    // Unstocked `water`: 0 sellable, 0 expired, unit_cost: None, price: None.
    let water_row = all.iter().find(|r| r.product.id == ids.water).unwrap();
    assert_eq!(water_row.sellable_on_hand, 0);
    assert_eq!(water_row.expired_on_hand, 0);
    assert_eq!(water_row.unit_cost, None);
    assert_eq!(water_row.price, None);

    // Category + multi-token search filtering
    let filtered = list_sellable_products(
        &conn,
        Some("alnix 10"),
        Some(CategoryKind::Medicine),
        today,
    )
    .unwrap();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].product.id, mixed_med);
}

#[test]
fn restocking_expired_product_updates_next_expiry_keeps_expired_filter_until_discarded() {
    let mut conn = open_in_memory().unwrap();
    let ids = seed_catalog(&conn);
    let today = today_ref(); // 2026-11-25

    // Initially `amox` has only 4 expired units (2026-10-01).
    let before = get_product(&conn, ids.amox, today).unwrap().unwrap();
    assert_eq!(before.on_hand, 4);
    assert_eq!(before.expired_on_hand, 4);
    assert_eq!(before.next_expiry, Some(date(2026, 10, 1)));

    // Receive a valid dated batch (20 units, 2027-06-01) onto `amox`.
    insert_batch(
        &conn,
        ids.amox,
        20,
        20,
        cents("7.00"),
        Some(date(2027, 6, 1)),
    );

    let after_dated = get_product(&conn, ids.amox, today).unwrap().unwrap();
    assert_eq!(after_dated.on_hand, 24);
    assert_eq!(after_dated.expired_on_hand, 4);
    assert_eq!(after_dated.next_expiry, Some(date(2027, 6, 1)));

    // `Expired` filter STILL includes `amox` while expired units remain on hand.
    let expired_before_discard = list_products(
        &conn,
        &ProductFilter {
            expiry: Some(ExpiryFilter::Expired { as_of: today }),
            ..Default::default()
        },
        today,
    )
    .unwrap();
    assert_eq!(ids_of(&expired_before_discard), vec![ids.amox]);
    assert_eq!(expired_before_discard[0].next_expiry, Some(date(2027, 6, 1)));
    assert_eq!(expired_before_discard[0].expired_on_hand, 4);

    // `Between` matches `amox`'s active valid expiry window (2027-06-01).
    let in_2027_june = list_products(
        &conn,
        &ProductFilter {
            expiry: Some(ExpiryFilter::Between {
                from: date(2027, 5, 1),
                to: date(2027, 6, 30),
            }),
            ..Default::default()
        },
        today,
    )
    .unwrap();
    assert_eq!(ids_of(&in_2027_june), vec![ids.amox]);

    // `NextExpiry` Asc sorts `amox` by its active valid expiry (2027-06-01), after `skyflakes` (2027-02-15).
    let sorted_asc = list_products(
        &conn,
        &ProductFilter {
            sort_by: ProductSortBy::NextExpiry,
            sort_dir: SortDir::Asc,
            ..Default::default()
        },
        today,
    )
    .unwrap();
    assert_eq!(
        ids_of(&sorted_asc),
        vec![
            ids.biogesic,
            ids.skyflakes,
            ids.amox,
            ids.shampoo,
            ids.water,
        ]
    );

    // Discard `amox`'s expired batch -> on_hand drops to 20, expired_on_hand == 0, leaves Expired filter.
    let amox_batches = list_product_batches(&conn, ids.amox).unwrap();
    let expired_batch = amox_batches
        .iter()
        .find(|b| b.expiry == Some(date(2026, 10, 1)))
        .unwrap();
    discard_expired_batch(&mut conn, expired_batch.id, Utc::now(), today).unwrap();

    let after_discard = get_product(&conn, ids.amox, today).unwrap().unwrap();
    assert_eq!(after_discard.on_hand, 20);
    assert_eq!(after_discard.expired_on_hand, 0);
    assert_eq!(after_discard.next_expiry, Some(date(2027, 6, 1)));

    let expired_after_discard = list_products(
        &conn,
        &ProductFilter {
            expiry: Some(ExpiryFilter::Expired { as_of: today }),
            ..Default::default()
        },
        today,
    )
    .unwrap();
    assert!(expired_after_discard.is_empty());

    // Receiving an undated batch onto an expired-only product updates `next_expiry` to `None`
    // while keeping `expired_on_hand > 0` and keeping it in `ExpiryFilter::Expired`.
    let undated_restock = insert_product(
        &conn,
        "Zinc Syrup",
        None,
        pct("30"),
        None,
        &Category::Misc,
        ProductStatus::Active,
    );
    insert_batch(
        &conn,
        undated_restock,
        5,
        5,
        cents("10.00"),
        Some(date(2026, 10, 15)),
    );
    insert_batch(&conn, undated_restock, 10, 10, cents("10.00"), None);

    let mixed_undated = get_product(&conn, undated_restock, today).unwrap().unwrap();
    assert_eq!(mixed_undated.on_hand, 15);
    assert_eq!(mixed_undated.expired_on_hand, 5);
    assert_eq!(mixed_undated.next_expiry, None);

    let expired_with_undated = list_products(
        &conn,
        &ProductFilter {
            expiry: Some(ExpiryFilter::Expired { as_of: today }),
            ..Default::default()
        },
        today,
    )
    .unwrap();
    assert_eq!(ids_of(&expired_with_undated), vec![undated_restock]);
}

#[test]
fn list_products_across_chunk_boundaries_preserves_out_of_stock_reference_price() {
    let conn = open_in_memory().unwrap();
    let today = today_ref();
    let mut target_id = None;

    for i in 1..=1_100usize {
        let pid = insert_product(
            &conn,
            &format!("Product {i:04}"),
            None,
            pct("50"),
            None,
            &Category::Misc,
            ProductStatus::Active,
        );
        if i == 1_050 {
            target_id = Some(pid);
            insert_batch(&conn, pid, 10, 0, cents("10.00"), Some(date(2027, 6, 1)));
        } else if i % 3 == 0 {
            insert_batch(&conn, pid, 20, 12, cents("8.00"), Some(date(2027, 6, 1)));
        }
    }

    let target_id = target_id.expect("target product #1050 inserted");
    let items = list_products(&conn, &ProductFilter::default(), today).unwrap();
    assert_eq!(items.len(), 1_100);

    let item = &items[1_049];
    assert_eq!(item.product.id, target_id);
    assert_eq!(item.on_hand, 0);
    assert_eq!(item.unit_cost, Some(cents("10.00")));
    assert_eq!(item.price, Some(cents("15.00")));
}
