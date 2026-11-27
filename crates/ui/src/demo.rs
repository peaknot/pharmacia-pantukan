use chrono::{DateTime, Days, Duration, NaiveDate, Utc};
use pharmacia_core::db::operations::product::{
    ProductOpError, create_product, receive_stock_batch,
};
use pharmacia_core::model::{
    Category, Drug, NewProduct, NewStockBatch, PriceCents, ProductId, ProductStatus,
};
use rusqlite::{Connection, params};

pub fn seed_demo_if_empty(
    conn: &mut Connection,
    now: DateTime<Utc>,
) -> Result<bool, ProductOpError> {
    let existing: i64 = conn.query_row("SELECT COUNT(*) FROM product", [], |row| row.get(0))?;
    if existing > 0 {
        return Ok(false);
    }

    let today = now.date_naive();

    let paracetamol = create_product(
        conn,
        NewProduct {
            name: "Paracetamol".into(),
            size: Some("10s".into()),
            cost: cents("3.50"),
            price: cents("5.00"),
            category: Category::Medicine(Drug {
                brand_name: Some("Biogesic".into()),
                strength: Some("500 mg tab".into()),
            }),
            status: ProductStatus::Active,
        },
    )?;
    add_batch(
        conn,
        paracetamol.id,
        12,
        0,
        "3.20",
        shift_days(today, -40),
        now - Duration::days(60),
    )?;
    add_batch(
        conn,
        paracetamol.id,
        20,
        20,
        "3.50",
        shift_days(today, 10),
        now - Duration::days(12),
    )?;
    add_batch(
        conn,
        paracetamol.id,
        15,
        15,
        "3.60",
        shift_days(today, 240),
        now - Duration::days(2),
    )?;

    let amoxicillin = create_product(
        conn,
        NewProduct {
            name: "Amoxicillin".into(),
            size: None,
            cost: cents("7.00"),
            price: cents("10.00"),
            category: Category::Medicine(Drug {
                brand_name: Some("Amoxil".into()),
                strength: Some("250 mg cap".into()),
            }),
            status: ProductStatus::Active,
        },
    )?;
    add_batch(
        conn,
        amoxicillin.id,
        4,
        4,
        "7.00",
        shift_days(today, -25),
        now - Duration::days(90),
    )?;

    let ibuprofen = create_product(
        conn,
        NewProduct {
            name: "Ibuprofen".into(),
            size: Some("10s".into()),
            cost: cents("4.00"),
            price: cents("6.00"),
            category: Category::Medicine(Drug {
                brand_name: None,
                strength: Some("200 mg tab".into()),
            }),
            status: ProductStatus::Active,
        },
    )?;
    add_batch(
        conn,
        ibuprofen.id,
        24,
        24,
        "4.00",
        shift_days(today, 60),
        now - Duration::days(15),
    )?;

    let skyflakes = create_product(
        conn,
        NewProduct {
            name: "SkyFlakes Crackers".into(),
            size: Some("25g".into()),
            cost: cents("7.00"),
            price: cents("10.00"),
            category: Category::Food,
            status: ProductStatus::Active,
        },
    )?;
    add_batch(
        conn,
        skyflakes.id,
        15,
        15,
        "7.00",
        shift_days(today, 120),
        now - Duration::days(5),
    )?;

    let shampoo = create_product(
        conn,
        NewProduct {
            name: "Herbal Shampoo".into(),
            size: Some("200 ml".into()),
            cost: cents("80.00"),
            price: cents("120.00"),
            category: Category::Cosmetics,
            status: ProductStatus::Active,
        },
    )?;
    add_batch(
        conn,
        shampoo.id,
        6,
        6,
        "80.00",
        None,
        now - Duration::days(20),
    )?;

    // Out-of-stock active beverage
    create_product(
        conn,
        NewProduct {
            name: "Mineral Water".into(),
            size: Some("500 ml".into()),
            cost: cents("10.00"),
            price: cents("15.00"),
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
            cost: cents("20.00"),
            price: cents("35.00"),
            category: Category::Misc,
            status: ProductStatus::Inactive,
        },
    )?;
    add_batch(
        conn,
        bandage.id,
        10,
        10,
        "20.00",
        shift_days(today, 90),
        now - Duration::days(30),
    )?;

    Ok(true)
}

fn cents(raw: &str) -> PriceCents {
    PriceCents::try_from(raw).expect("valid demo price literal")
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
    unit_cost: &str,
    expiry: Option<NaiveDate>,
    received_at: DateTime<Utc>,
) -> Result<(), ProductOpError> {
    let batch = receive_stock_batch(
        conn,
        NewStockBatch {
            product_id,
            qty_received,
            unit_cost: cents(unit_cost),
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
    use pharmacia_core::db::open_in_memory;
    use pharmacia_core::db::operations::list::list_products;
    use pharmacia_core::model::ProductFilter;

    use super::*;

    fn fixed_now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 27, 9, 0, 0).unwrap()
    }

    #[test]
    fn seed_demo_populates_empty_db_once_and_skips_non_empty() {
        let mut conn = open_in_memory().unwrap();
        assert!(seed_demo_if_empty(&mut conn, fixed_now()).unwrap());

        let first_count = list_products(
            &conn,
            &ProductFilter {
                status: None,
                ..Default::default()
            },
        )
        .unwrap()
        .len();
        assert!(first_count >= 6);

        assert!(!seed_demo_if_empty(&mut conn, fixed_now()).unwrap());
        let second_count = list_products(
            &conn,
            &ProductFilter {
                status: None,
                ..Default::default()
            },
        )
        .unwrap()
        .len();
        assert_eq!(second_count, first_count);
    }
}
