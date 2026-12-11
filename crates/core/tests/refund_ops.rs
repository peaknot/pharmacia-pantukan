use chrono::{DateTime, NaiveDate, TimeDelta, TimeZone, Utc};
use pharmacia_core::db::open_in_memory;
use pharmacia_core::db::product::{create_product, get_product, update_product};
use pharmacia_core::db::refund::{RefundOpError, create_refund, list_refunds_for_sale};
use pharmacia_core::db::sale::{
    add_goods, add_load, complete_sale, create_sale, list_sales, resolve_load,
};
use pharmacia_core::db::stock::{
    discard_expired_batch, list_product_batches, receive_stock_batch,
};
use pharmacia_core::eload::{LoadBrand, PhoneNumber};
use pharmacia_core::money::{MarkupRate, PriceCents};
use pharmacia_core::product::{Category, Drug, NewProduct, Product, ProductStatus};
use pharmacia_core::refund::{NewRefund, NewRefundLine, RefundError};
use pharmacia_core::sale::{
    ELoadLineId, LoadKind, LoadOutcome, NewELoadLine, SaleFilter, SaleId, SaleStatusKind,
};
use pharmacia_core::stock::NewStockBatch;
use rusqlite::Connection;

fn cents(s: &str) -> PriceCents {
    PriceCents::try_from(s).unwrap()
}

fn pct(s: &str) -> MarkupRate {
    MarkupRate::try_from(s).unwrap()
}

fn ts(year: i32, month: u32, day: u32, hour: u32, min: u32, sec: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(year, month, day, hour, min, sec)
        .unwrap()
}

fn seed_medicine(conn: &mut Connection, name: &str) -> Product {
    create_product(
        conn,
        NewProduct {
            name: name.into(),
            category: Category::Medicine(Drug {
                brand_name: Some("Biogesic".into()),
                strength: "500 mg".into(),
            }),
            size: Some("10s".into()),
            markup: pct("25"),
            price_override: None,
            status: ProductStatus::Active,
        },
    )
    .unwrap()
}

#[test]
fn partial_and_followup_refunds_restore_fefo_batches_and_update_sale_summary() {
    let mut conn = open_in_memory().unwrap();
    let prod = seed_medicine(&mut conn, "Paracetamol");
    let today = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
    let t_recv = ts(2026, 12, 1, 8, 0, 0);

    let batch_a = receive_stock_batch(
        &mut conn,
        NewStockBatch {
            product_id: prod.id,
            qty_received: 3,
            total_cost: cents("12.00"),
            expiry: Some(NaiveDate::from_ymd_opt(2027, 1, 10).unwrap()),
            received_at: t_recv,
        },
    )
    .unwrap();
    let batch_b = receive_stock_batch(
        &mut conn,
        NewStockBatch {
            product_id: prod.id,
            qty_received: 5,
            total_cost: cents("20.00"),
            expiry: Some(NaiveDate::from_ymd_opt(2027, 6, 10).unwrap()),
            received_at: t_recv,
        },
    )
    .unwrap();

    let sale = create_sale(&mut conn, ts(2026, 12, 1, 9, 0, 0)).unwrap();
    add_goods(&mut conn, sale.id, prod.id, 5, today).unwrap();
    add_load(
        &mut conn,
        sale.id,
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
        sale.id,
        ELoadLineId::FIRST,
        LoadOutcome::Sent {
            reference: Some("REF1".into()),
        },
        ts(2026, 12, 1, 9, 2, 0),
    )
    .unwrap();
    let completed_at = ts(2026, 12, 1, 9, 5, 0);
    complete_sale(&mut conn, sale.id, completed_at, today).unwrap();

    // Check stock after checkout: batch_a = 0, batch_b = 3
    let batches_after_sale = list_product_batches(&conn, prod.id).unwrap();
    let qty_of = |id| {
        batches_after_sale
            .iter()
            .find(|b| b.id == id)
            .unwrap()
            .qty_on_hand
    };
    assert_eq!(qty_of(batch_a.id), 0);
    assert_eq!(qty_of(batch_b.id), 3);

    let summary0 = list_sales(
        &conn,
        &SaleFilter {
            statuses: Some(vec![SaleStatusKind::Completed]),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(summary0[0].goods_total, cents("25.00"));
    assert_eq!(summary0[0].total, cents("75.00"));
    assert_eq!(summary0[0].refunded, PriceCents::ZERO);

    // Refund 1: 2 units -> restores Batch A to 2
    let r1 = create_refund(
        &mut conn,
        NewRefund {
            sale_id: sale.id,
            reason: "  Bought wrong strength  ".into(),
            lines: vec![NewRefundLine {
                product_id: prod.id,
                qty: 2,
            }],
        },
        completed_at + TimeDelta::hours(2),
    )
    .unwrap();
    assert_eq!(r1.reason, "Bought wrong strength");
    assert_eq!(r1.lines.len(), 1);
    assert_eq!(r1.lines[0].qty, 2);
    assert_eq!(r1.lines[0].unit_price, cents("5.00"));

    let batches_after_r1 = list_product_batches(&conn, prod.id).unwrap();
    let qty_r1 = |id| {
        batches_after_r1
            .iter()
            .find(|b| b.id == id)
            .unwrap()
            .qty_on_hand
    };
    assert_eq!(qty_r1(batch_a.id), 2);
    assert_eq!(qty_r1(batch_b.id), 3);

    let summary1 = list_sales(&conn, &SaleFilter::default()).unwrap();
    assert_eq!(summary1[0].goods_total, cents("25.00"));
    assert_eq!(summary1[0].total, cents("75.00"));
    assert_eq!(summary1[0].refunded, cents("10.00"));

    // Refund 2: 2 units -> fills remaining 1 in Batch A (to 3) + 1 in Batch B (to 4)
    let r2 = create_refund(
        &mut conn,
        NewRefund {
            sale_id: sale.id,
            reason: "Returned extra strip".into(),
            lines: vec![NewRefundLine {
                product_id: prod.id,
                qty: 2,
            }],
        },
        completed_at + TimeDelta::hours(5),
    )
    .unwrap();

    let batches_after_r2 = list_product_batches(&conn, prod.id).unwrap();
    let qty_r2 = |id| {
        batches_after_r2
            .iter()
            .find(|b| b.id == id)
            .unwrap()
            .qty_on_hand
    };
    assert_eq!(qty_r2(batch_a.id), 3);
    assert_eq!(qty_r2(batch_b.id), 4);

    let summary2 = list_sales(&conn, &SaleFilter::default()).unwrap();
    assert_eq!(summary2[0].refunded, cents("20.00"));

    let history = list_refunds_for_sale(&conn, sale.id).unwrap();
    assert_eq!(history, vec![r1, r2]);
}

#[test]
fn refund_succeeds_after_batch_remainder_discarded_or_product_deactivated() {
    let mut conn = open_in_memory().unwrap();
    let mut prod = seed_medicine(&mut conn, "Amoxicillin");
    let sale_day = NaiveDate::from_ymd_opt(2026, 12, 2).unwrap();

    let batch = receive_stock_batch(
        &mut conn,
        NewStockBatch {
            product_id: prod.id,
            qty_received: 10,
            total_cost: cents("40.00"),
            expiry: Some(NaiveDate::from_ymd_opt(2026, 12, 3).unwrap()),
            received_at: ts(2026, 12, 1, 8, 0, 0),
        },
    )
    .unwrap();

    let sale = create_sale(&mut conn, ts(2026, 12, 2, 10, 0, 0)).unwrap();
    add_goods(&mut conn, sale.id, prod.id, 4, sale_day).unwrap();
    let completed_at = ts(2026, 12, 2, 10, 5, 0);
    complete_sale(&mut conn, sale.id, completed_at, sale_day).unwrap();

    // Advance past expiry, discard remaining 6 units, and deactivate product
    let discard_at = ts(2026, 12, 4, 9, 0, 0);
    discard_expired_batch(&mut conn, batch.id, discard_at, discard_at.date_naive()).unwrap();
    let prod_id = prod.id;
    prod.status = ProductStatus::Inactive;
    update_product(&mut conn, prod).unwrap();
    assert_eq!(
        get_product(&conn, prod_id, discard_at.date_naive())
            .unwrap()
            .unwrap()
            .product
            .status,
        ProductStatus::Inactive
    );

    // Customer returns 2 unopened units within 7 days of completion
    let refund_at = ts(2026, 12, 5, 11, 0, 0);
    create_refund(
        &mut conn,
        NewRefund {
            sale_id: sale.id,
            reason: "Unopened return".into(),
            lines: vec![NewRefundLine {
                product_id: prod_id,
                qty: 2,
            }],
        },
        refund_at,
    )
    .unwrap();

    let updated_batch = list_product_batches(&conn, prod_id)
        .unwrap()
        .into_iter()
        .find(|b| b.id == batch.id)
        .unwrap();
    assert_eq!(updated_batch.qty_on_hand, 2);
    assert_eq!(updated_batch.discarded.unwrap().qty, 6);
}

#[test]
fn create_refund_rolls_back_on_missing_sale_non_completed_expired_window_and_over_refund() {
    let mut conn = open_in_memory().unwrap();
    let prod = seed_medicine(&mut conn, "Cetirizine");
    let today = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();

    let batch = receive_stock_batch(
        &mut conn,
        NewStockBatch {
            product_id: prod.id,
            qty_received: 5,
            total_cost: cents("20.00"),
            expiry: None,
            received_at: ts(2026, 12, 1, 8, 0, 0),
        },
    )
    .unwrap();

    // Missing sale
    let missing = create_refund(
        &mut conn,
        NewRefund {
            sale_id: SaleId::new(9999),
            reason: "Missing".into(),
            lines: vec![NewRefundLine {
                product_id: prod.id,
                qty: 1,
            }],
        },
        ts(2026, 12, 2, 10, 0, 0),
    );
    assert!(matches!(missing, Err(RefundOpError::SaleNotFound(id)) if id == SaleId::new(9999)));

    // Open (ongoing) sale
    let open_sale = create_sale(&mut conn, ts(2026, 12, 1, 9, 0, 0)).unwrap();
    add_goods(&mut conn, open_sale.id, prod.id, 2, today).unwrap();
    let open_err = create_refund(
        &mut conn,
        NewRefund {
            sale_id: open_sale.id,
            reason: "Not closed".into(),
            lines: vec![NewRefundLine {
                product_id: prod.id,
                qty: 1,
            }],
        },
        ts(2026, 12, 1, 9, 5, 0),
    );
    assert!(matches!(
        open_err,
        Err(RefundOpError::Refund(RefundError::SaleNotCompleted))
    ));

    // Completed sale: expired window and over-refund both roll back cleanly
    let completed_at = ts(2026, 12, 1, 10, 0, 0);
    complete_sale(&mut conn, open_sale.id, completed_at, today).unwrap();

    let expired_err = create_refund(
        &mut conn,
        NewRefund {
            sale_id: open_sale.id,
            reason: "Too late".into(),
            lines: vec![NewRefundLine {
                product_id: prod.id,
                qty: 1,
            }],
        },
        completed_at + TimeDelta::days(7) + TimeDelta::seconds(1),
    );
    assert!(matches!(
        expired_err,
        Err(RefundOpError::Refund(RefundError::WindowExpired))
    ));

    let over_err = create_refund(
        &mut conn,
        NewRefund {
            sale_id: open_sale.id,
            reason: "Too many".into(),
            lines: vec![NewRefundLine {
                product_id: prod.id,
                qty: 3,
            }],
        },
        completed_at + TimeDelta::hours(1),
    );
    assert!(matches!(
        over_err,
        Err(RefundOpError::Refund(RefundError::ExceedsRemainingQty {
            product_id,
            remaining: 2,
            requested: 3,
        })) if product_id == prod.id
    ));

    assert!(list_refunds_for_sale(&conn, open_sale.id).unwrap().is_empty());
    assert!(list_refunds_for_sale(&conn, SaleId::new(9999)).unwrap().is_empty());

    let unchanged_batch = list_product_batches(&conn, prod.id)
        .unwrap()
        .into_iter()
        .find(|b| b.id == batch.id)
        .unwrap();
    assert_eq!(unchanged_batch.qty_on_hand, 3);
}
