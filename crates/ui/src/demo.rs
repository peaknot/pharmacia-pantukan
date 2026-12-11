use chrono::{DateTime, Days, Duration, NaiveDate, Utc};
use pharmacia_core::db::DbError;
use pharmacia_core::db::eload::{ELoadOpError, create_promo, set_markup};
use pharmacia_core::db::product::{ProductOpError, create_product};
use pharmacia_core::db::stock::{StockOpError, receive_stock_batch};
use pharmacia_core::eload::{LoadBrand, Network, NewPromo, PromoStatus};
use pharmacia_core::money::{MarkupRate, PriceCents};
use pharmacia_core::product::{Category, Drug, NewProduct, ProductId, ProductStatus};
use pharmacia_core::stock::NewStockBatch;
use rusqlite::{Connection, params};
use thiserror::Error;

use crate::time::Clock;

#[derive(Debug, Error)]
pub enum DemoError {
    #[error(transparent)]
    Product(#[from] ProductOpError),
    #[error(transparent)]
    Stock(#[from] StockOpError),
    #[error(transparent)]
    ELoad(#[from] ELoadOpError),
    #[error(transparent)]
    Db(#[from] DbError),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
}

pub fn seed_demo_if_empty(
    conn: &mut Connection,
    now: DateTime<Utc>,
) -> Result<bool, DemoError> {
    seed_demo_if_empty_at(conn, now, now.date_naive())
}

pub fn seed_demo_if_empty_with_clock(
    conn: &mut Connection,
    clock: Clock,
) -> Result<bool, DemoError> {
    let now = clock.now_utc();
    let today = clock.tz().date(now);
    seed_demo_if_empty_at(conn, now, today)
}

fn seed_demo_if_empty_at(
    conn: &mut Connection,
    now: DateTime<Utc>,
    today: NaiveDate,
) -> Result<bool, DemoError> {
    let seeded_products = seed_products_if_empty(conn, now, today)?;
    let seeded_eload = seed_eload_if_empty(conn)?;
    Ok(seeded_products || seeded_eload)
}

fn seed_eload_if_empty(conn: &mut Connection) -> Result<bool, DemoError> {
    let existing: i64 =
        conn.query_row("SELECT COUNT(*) FROM eload_promo", [], |row| row.get(0))?;
    if existing > 0 {
        return Ok(false);
    }

    set_markup(conn, Network::Smart, pct("4"))?;
    set_markup(conn, Network::Globe, pct("4"))?;

    let promos = [
        (
            LoadBrand::Smart,
            "GIGA50",
            Some("2GB + unli all-net texts, 3 days"),
            "50.00",
            PromoStatus::Active,
        ),
        (
            LoadBrand::Tnt,
            "SURFSAYA20",
            Some("200MB + unli TNT/Smart calls, 3 days"),
            "20.00",
            PromoStatus::Active,
        ),
        (
            LoadBrand::Globe,
            "GO50",
            Some("5GB all-access data, 3 days"),
            "50.00",
            PromoStatus::Active,
        ),
        (
            LoadBrand::Tm,
            "EZ50",
            Some("2GB + unli texts, 3 days"),
            "50.00",
            PromoStatus::Active,
        ),
        (
            LoadBrand::Globe,
            "GO90_OLD",
            Some("Retired promo"),
            "90.00",
            PromoStatus::Inactive,
        ),
    ];

    for (brand, code, description, load_amount, status) in promos {
        create_promo(
            conn,
            NewPromo {
                brand,
                code: code.to_owned(),
                description: description.map(ToOwned::to_owned),
                load_amount: cents(load_amount),
                status,
            },
        )?;
    }

    Ok(true)
}

fn seed_products_if_empty(
    conn: &mut Connection,
    now: DateTime<Utc>,
    today: NaiveDate,
) -> Result<bool, DemoError> {
    let existing: i64 = conn.query_row("SELECT COUNT(*) FROM product", [], |row| row.get(0))?;
    if existing > 0 {
        return Ok(false);
    }

    let paracetamol = create_product(
        conn,
        NewProduct {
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
    )?;
    add_batch(
        conn,
        paracetamol.id,
        12,
        0,
        "38.40",
        shift_days(today, -40),
        now - Duration::days(60),
    )?;
    add_batch(
        conn,
        paracetamol.id,
        20,
        20,
        "70.00",
        shift_days(today, 10),
        now - Duration::days(12),
    )?;
    add_batch(
        conn,
        paracetamol.id,
        15,
        15,
        "54.00",
        shift_days(today, 240),
        now - Duration::days(2),
    )?;

    let amoxicillin = create_product(
        conn,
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
    )?;
    add_batch(
        conn,
        amoxicillin.id,
        4,
        4,
        "28.00",
        shift_days(today, -25),
        now - Duration::days(90),
    )?;

    let ibuprofen = create_product(
        conn,
        NewProduct {
            name: "Ibuprofen".into(),
            size: Some("10s".into()),
            markup: pct("50"),
            price_override: None,
            category: Category::Medicine(Drug {
                brand_name: None,
                strength: "200 mg tab".into(),
            }),
            status: ProductStatus::Active,
        },
    )?;
    add_batch(
        conn,
        ibuprofen.id,
        24,
        24,
        "96.00",
        shift_days(today, 60),
        now - Duration::days(15),
    )?;

    let skyflakes = create_product(
        conn,
        NewProduct {
            name: "SkyFlakes Crackers".into(),
            size: Some("25g".into()),
            markup: pct("40"),
            price_override: None,
            category: Category::Food,
            status: ProductStatus::Active,
        },
    )?;
    add_batch(
        conn,
        skyflakes.id,
        15,
        15,
        "105.00",
        shift_days(today, 120),
        now - Duration::days(5),
    )?;

    let shampoo = create_product(
        conn,
        NewProduct {
            name: "Herbal Shampoo".into(),
            size: Some("200 ml".into()),
            markup: pct("50"),
            price_override: None,
            category: Category::Cosmetics,
            status: ProductStatus::Active,
        },
    )?;
    add_batch(
        conn,
        shampoo.id,
        6,
        6,
        "480.00",
        None,
        now - Duration::days(20),
    )?;

    // Out-of-stock active beverage (0 batches -> unpriced "—" until stock arrives)
    create_product(
        conn,
        NewProduct {
            name: "Mineral Water".into(),
            size: Some("500 ml".into()),
            markup: pct("50"),
            price_override: None,
            category: Category::Beverage,
            status: ProductStatus::Active,
        },
    )?;

    // Inactive misc item
    let bandage = create_product(
        conn,
        NewProduct {
            name: "Cotton Bandage".into(),
            size: Some("1 roll".into()),
            markup: pct("75"),
            price_override: None,
            category: Category::Misc,
            status: ProductStatus::Inactive,
        },
    )?;
    add_batch(
        conn,
        bandage.id,
        10,
        10,
        "200.00",
        shift_days(today, 90),
        now - Duration::days(30),
    )?;

    Ok(true)
}

fn cents(raw: &str) -> PriceCents {
    PriceCents::try_from(raw).expect("valid demo price literal")
}

fn pct(raw: &str) -> MarkupRate {
    MarkupRate::try_from(raw).expect("valid demo markup literal")
}

fn shift_days(date: NaiveDate, delta_days: i64) -> Option<NaiveDate> {
    if delta_days >= 0 {
        date.checked_add_days(Days::new(delta_days as u64))
    } else {
        date.checked_sub_days(Days::new((-delta_days) as u64))
    }
}

fn add_batch(
    conn: &mut Connection,
    product_id: ProductId,
    qty_received: u32,
    qty_on_hand: u32,
    total_cost: &str,
    expiry: Option<NaiveDate>,
    received_at: DateTime<Utc>,
) -> Result<(), StockOpError> {
    let batch = receive_stock_batch(
        conn,
        NewStockBatch {
            product_id,
            qty_received,
            total_cost: cents(total_cost),
            expiry,
            received_at,
        },
    )?;

    if qty_on_hand != qty_received {
        conn.execute(
            "UPDATE stock_batch SET qty_on_hand = ?1 WHERE id = ?2",
            params![qty_on_hand, batch.id],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;
    use pharmacia_core::db::eload::{list_markups, list_promos};
    use pharmacia_core::db::open_in_memory;
    use pharmacia_core::db::product::list_products;
    use pharmacia_core::eload::{NetworkMarkup, PromoFilter};
    use pharmacia_core::product::ProductFilter;

    use super::*;

    fn fixed_now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 27, 9, 0, 0).unwrap()
    }

    #[test]
    fn seed_demo_populates_empty_db_once_and_skips_non_empty() {
        let mut conn = open_in_memory().unwrap();
        let today = fixed_now().date_naive();
        assert!(seed_demo_if_empty(&mut conn, fixed_now()).unwrap());

        let first = list_products(
            &conn,
            &ProductFilter {
                status: None,
                ..Default::default()
            },
            today,
        )
        .unwrap();
        let first_count = first.len();
        assert!(first_count >= 6);

        let water = first
            .iter()
            .find(|p| p.product.name == "Mineral Water")
            .unwrap();
        assert_eq!(water.unit_cost, None);
        assert_eq!(water.price, None);

        let paracetamol = first
            .iter()
            .find(|p| p.product.name == "Paracetamol")
            .unwrap();
        assert_eq!(paracetamol.unit_cost, Some(cents("3.60")));
        assert_eq!(paracetamol.price, Some(cents("5.00")));

        assert!(!seed_demo_if_empty(&mut conn, fixed_now()).unwrap());
        let second_count = list_products(
            &conn,
            &ProductFilter {
                status: None,
                ..Default::default()
            },
            today,
        )
        .unwrap()
        .len();
        assert_eq!(second_count, first_count);

        assert_eq!(
            list_markups(&conn).unwrap(),
            vec![
                NetworkMarkup {
                    network: Network::Globe,
                    markup: pct("4"),
                },
                NetworkMarkup {
                    network: Network::Smart,
                    markup: pct("4"),
                },
            ]
        );

        let active_promos = list_promos(&conn, &PromoFilter::default()).unwrap();
        let active_codes: Vec<&str> = active_promos.iter().map(|p| p.code.as_str()).collect();
        assert_eq!(
            active_codes,
            vec!["GO50", "GIGA50", "EZ50", "SURFSAYA20"]
        );

        let inactive_promos = list_promos(
            &conn,
            &PromoFilter {
                status: Some(PromoStatus::Inactive),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(inactive_promos.len(), 1);
        assert_eq!(inactive_promos[0].code, "GO90_OLD");
    }

    #[test]
    fn seed_demo_with_clock_anchors_batch_expiries_to_local_date() {
        fn now_0730_ph() -> DateTime<Utc> {
            Utc.with_ymd_and_hms(2026, 12, 11, 23, 30, 0).unwrap()
        }

        let tz = crate::time::LocalTz::fixed_east_opt(8 * 3600).unwrap();
        let mut conn = open_in_memory().unwrap();
        assert!(seed_demo_if_empty_with_clock(&mut conn, Clock::with_tz(now_0730_ph, tz)).unwrap());

        let local_today = NaiveDate::from_ymd_opt(2026, 12, 12).unwrap();
        let products = list_products(&conn, &ProductFilter::default(), local_today).unwrap();
        let paracetamol = products
            .iter()
            .find(|p| p.product.name == "Paracetamol")
            .unwrap();
        assert_eq!(
            paracetamol.next_expiry,
            Some(NaiveDate::from_ymd_opt(2026, 12, 22).unwrap())
        );
    }
}
