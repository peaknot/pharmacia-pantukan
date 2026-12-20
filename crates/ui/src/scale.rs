use std::time::Instant;

use chrono::{DateTime, Days, NaiveDate, TimeDelta, Utc};
use pharmacia_core::db::DbError;
use pharmacia_core::eload::{LoadBrand, Network, PhoneNumber, PromoStatus, load_price};
use pharmacia_core::money::{MarkupRate, PriceCents, batch_unit_cost, resolve_selling_price};
use pharmacia_core::product::{CategoryKind, ProductStatus};
use rusqlite::{Connection, TransactionBehavior, params};
use thiserror::Error;

use crate::time::Clock;

const MEDICINE_COUNT: usize = 720;
const COSMETICS_COUNT: usize = 120;
const FOOD_COUNT: usize = 120;
const BEVERAGE_COUNT: usize = 120;
const MISC_COUNT: usize = 120;

const HISTORICAL_SALES: usize = 1_920;
const LAST_7_DAYS_SALES: usize = 420;
const TODAY_SALES: usize = 60;
const TOTAL_COMPLETED_SALES: usize = HISTORICAL_SALES + LAST_7_DAYS_SALES + TODAY_SALES;
const HELD_SALES: usize = 3;

const MEDICINE_GENERICS: [&str; 24] = [
    "Paracetamol",
    "Ibuprofen",
    "Amoxicillin",
    "Cetirizine",
    "Loratadine",
    "Losartan",
    "Amlodipine",
    "Metformin",
    "Omeprazole",
    "Salbutamol",
    "Mefenamic Acid",
    "Carbocisteine",
    "Ascorbic Acid",
    "Multivitamins",
    "Loperamide",
    "Cotrimoxazole",
    "Cefalexin",
    "Azithromycin",
    "Diclofenac",
    "Clopidogrel",
    "Atorvastatin",
    "Simvastatin",
    "Gliclazide",
    "Domperidone",
];

const MEDICINE_BRANDS: [&str; 17] = [
    "Biogesic",
    "Tempra",
    "Advil",
    "Medicol",
    "Amoxil",
    "Virlix",
    "Allerta",
    "Lifezar",
    "Norvasc",
    "Glucophage",
    "Losec",
    "Ventolin",
    "Ponstan",
    "Solmux",
    "Ceelin",
    "Enervon",
    "Diatabs",
];

const MEDICINE_STRENGTHS: [&str; 10] = [
    "500 mg tab",
    "250 mg cap",
    "250 mg/5 ml susp",
    "10 mg tab",
    "20 mg cap",
    "100 mg/5 ml syr",
    "5 mg tab",
    "40 mg tab",
    "50 mg tab",
    "125 mg/5 ml susp",
];

const COSMETICS_NAMES: [&str; 10] = [
    "Daily Facial Wash",
    "Moisturizing Lotion",
    "Herbal Shampoo",
    "Conditioner Smooth",
    "Gentle Bath Soap",
    "Lip Balm Classic",
    "Sunscreen Gel SPF50",
    "Micellar Cleansing Water",
    "Deodorant Roll-On",
    "Baby Powder Mild",
];

const FOOD_NAMES: [&str; 10] = [
    "SkyFlakes Crackers",
    "Oatmeal Biscuits",
    "Butter Cookies",
    "Instant Cup Noodles",
    "Canned Tuna Flakes",
    "Peanut Butter Spread",
    "Honey Lozenges",
    "Mints Sugar-Free",
    "Corned Beef Classic",
    "Choco Malt Pack",
];

const BEVERAGE_NAMES: [&str; 10] = [
    "Mineral Water",
    "Electrolyte Drink",
    "Iced Tea Lemon",
    "Orange Juice Pack",
    "Coffee 3-in-1",
    "Sparkling Water",
    "Chocolate Milk",
    "Ginger Tea Sachet",
    "Green Tea Bottled",
    "Soy Milk Classic",
];

const MISC_NAMES: [&str; 10] = [
    "Isopropyl Alcohol 70%",
    "Cotton Balls",
    "Gauze Pads Sterile",
    "Adhesive Bandage",
    "Surgical Mask",
    "Digital Thermometer",
    "Medical Tape",
    "Wet Wipes Unscented",
    "Hand Sanitizer",
    "Hot Compress Pack",
];

const PHONE_PREFIXES: [&str; 4] = ["0917", "0918", "0905", "0928"];
const REGULAR_LOAD_AMOUNTS_CENTS: [u32; 5] = [2_000, 3_000, 5_000, 10_000, 15_000];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScaleCounts {
    pub products: usize,
    pub batches: usize,
    pub promos: usize,
    pub completed_sales: usize,
    pub refunds: usize,
    pub held_sales: usize,
}

pub const DEFAULT_SCALE_TARGET: ScaleCounts = ScaleCounts {
    products: MEDICINE_COUNT + COSMETICS_COUNT + FOOD_COUNT + BEVERAGE_COUNT + MISC_COUNT,
    batches: 3_600,
    promos: 12,
    completed_sales: TOTAL_COMPLETED_SALES,
    refunds: 120,
    held_sales: HELD_SALES,
};

#[derive(Debug, Error)]
pub enum ScaleError {
    #[error(transparent)]
    Db(#[from] DbError),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
}

struct SeedPromo {
    id: i64,
    brand: LoadBrand,
    code: &'static str,
    description: &'static str,
    load_amount: PriceCents,
    price: PriceCents,
    status: PromoStatus,
}

struct SeedProduct {
    id: i64,
    name: String,
    category: CategoryKind,
    brand_name: Option<String>,
    strength: Option<String>,
    size: Option<String>,
    markup: MarkupRate,
    price_override: Option<PriceCents>,
    status: ProductStatus,
    selling_price: Option<PriceCents>,
}

struct SeedBatch {
    id: i64,
    product_id: i64,
    qty_received: u32,
    qty_on_hand: u32,
    total_cost: PriceCents,
    unit_cost: PriceCents,
    expiry: Option<NaiveDate>,
    received_at: DateTime<Utc>,
}

struct SeedSale {
    id: i64,
    created_at: DateTime<Utc>,
    closed_at: DateTime<Utc>,
}

struct SeedGoodsLine {
    sale_id: i64,
    product_id: i64,
    qty: u32,
    unit_cost: PriceCents,
    unit_price: PriceCents,
}

struct SeedGoodsLineBatch {
    sale_id: i64,
    product_id: i64,
    batch_id: i64,
    qty: u32,
}

struct SeedELoadLine {
    sale_id: i64,
    line_no: u32,
    brand: LoadBrand,
    promo_id: Option<i64>,
    recipient: PhoneNumber,
    load_amount: PriceCents,
    price: PriceCents,
    status: &'static str,
    reference: Option<String>,
    resolved_at: DateTime<Utc>,
}

struct SeedRefund {
    id: i64,
    sale_id: i64,
    created_at: DateTime<Utc>,
    reason: &'static str,
}

struct SeedRefundLine {
    refund_id: i64,
    product_id: i64,
    qty: u32,
    unit_price: PriceCents,
}

struct SeedRefundLineBatch {
    refund_id: i64,
    product_id: i64,
    batch_id: i64,
    qty: u32,
}

struct SeedHeldSale {
    id: i64,
    created_at: DateTime<Utc>,
}

pub fn seed_scale_if_empty_with_clock(
    conn: &mut Connection,
    clock: Clock,
) -> Result<Option<ScaleCounts>, ScaleError> {
    let started = Instant::now();
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

    let non_empty: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM product)
             OR EXISTS(SELECT 1 FROM eload_promo)
             OR EXISTS(SELECT 1 FROM sale)",
        [],
        |row| row.get(0),
    )?;
    if non_empty {
        return Ok(None);
    }

    let now = clock.now_utc();
    let tz = clock.tz();
    let today = tz.date(now);
    let (today_start, _) = tz.day_bounds_utc(today);
    let load_markup = MarkupRate::from_basis_point(400).expect("valid 4% markup");

    let promos = build_promos(load_markup);
    let active_promos: Vec<&SeedPromo> = promos
        .iter()
        .filter(|p| p.status == PromoStatus::Active)
        .collect();

    let (products, mut batches, product_batches) = build_catalog(now, today);
    let sellable_indices: Vec<usize> = (0..products.len())
        .filter(|&idx| matches!(idx % 20, 3..=18))
        .collect();

    let mut sales = Vec::with_capacity(TOTAL_COMPLETED_SALES);
    let mut goods_lines = Vec::with_capacity(TOTAL_COMPLETED_SALES * 2);
    let mut goods_line_batches = Vec::with_capacity(TOTAL_COMPLETED_SALES * 2);
    let mut eload_lines = Vec::with_capacity(TOTAL_COMPLETED_SALES / 4);
    let mut refunds = Vec::with_capacity(DEFAULT_SCALE_TARGET.refunds);
    let mut refund_lines = Vec::with_capacity(DEFAULT_SCALE_TARGET.refunds);
    let mut refund_line_batches = Vec::with_capacity(DEFAULT_SCALE_TARGET.refunds);

    let today_end = if now >= today_start + TimeDelta::minutes(5) {
        now - TimeDelta::minutes(2)
    } else {
        today_start + TimeDelta::seconds(30)
    };
    let hist_start = now - TimeDelta::days(60);
    let hist_end = now - TimeDelta::days(8);
    let week_start = (now - TimeDelta::days(7)) + TimeDelta::hours(1);
    let week_end = today_start - TimeDelta::minutes(10);

    let mut next_refund_id: i64 = 1;
    for sale_idx in 0..TOTAL_COMPLETED_SALES {
        let sale_id = i64::try_from(sale_idx + 1).expect("sale id fits i64");
        let created_at = if sale_idx < HISTORICAL_SALES {
            lerp_time(hist_start, hist_end, sale_idx, HISTORICAL_SALES)
        } else if sale_idx < HISTORICAL_SALES + LAST_7_DAYS_SALES {
            lerp_time(
                week_start,
                week_end,
                sale_idx - HISTORICAL_SALES,
                LAST_7_DAYS_SALES,
            )
        } else {
            lerp_time(
                today_start,
                today_end,
                sale_idx - HISTORICAL_SALES - LAST_7_DAYS_SALES,
                TODAY_SALES,
            )
        };
        let closed_at = created_at + TimeDelta::seconds(20);
        sales.push(SeedSale {
            id: sale_id,
            created_at,
            closed_at,
        });

        let line_count = (sale_idx % 3) + 1;
        let mut chosen_products: Vec<usize> = Vec::with_capacity(line_count);
        let mut first_alloc: Option<(i64, i64, u32, PriceCents)> = None;

        for line_offset in 0..line_count {
            let mut pick_pos = (sale_idx * 7 + line_offset * 13) % sellable_indices.len();
            // Ensure product 3 (Paracetamol) appears regularly in sales search.
            if line_offset == 0 && sale_idx % 12 == 0 {
                pick_pos = 0;
            }
            let prod_idx = loop {
                let candidate = sellable_indices[pick_pos];
                if !chosen_products.contains(&candidate) {
                    let qty = u32::try_from(((sale_idx + line_offset) % 3) + 1).expect("qty 1..=3");
                    if find_eligible_batch(&batches, &product_batches[candidate], qty, today)
                        .is_some()
                    {
                        break candidate;
                    }
                }
                pick_pos = (pick_pos + 1) % sellable_indices.len();
            };
            chosen_products.push(prod_idx);

            let qty = u32::try_from(((sale_idx + line_offset) % 3) + 1).expect("qty 1..=3");
            let batch_idx = find_eligible_batch(&batches, &product_batches[prod_idx], qty, today)
                .expect("sellable product has available batch");
            batches[batch_idx].qty_on_hand -= qty;

            let product = &products[prod_idx];
            let unit_cost = batches[batch_idx].unit_cost;
            let unit_price = product
                .selling_price
                .expect("sellable product has selling price");

            goods_lines.push(SeedGoodsLine {
                sale_id,
                product_id: product.id,
                qty,
                unit_cost,
                unit_price,
            });
            goods_line_batches.push(SeedGoodsLineBatch {
                sale_id,
                product_id: product.id,
                batch_id: batches[batch_idx].id,
                qty,
            });

            if first_alloc.is_none() {
                first_alloc = Some((product.id, batches[batch_idx].id, qty, unit_price));
            }
        }

        if sale_idx % 4 == 0 {
            let sent = (sale_idx / 4) % 10 != 9;
            let status = if sent { "sent" } else { "failed" };
            let reference = sent.then(|| format!("REF-{sale_id:05}"));
            let resolved_at = created_at + TimeDelta::seconds(10);
            let recipient = make_phone(sale_idx);

            if (sale_idx / 4) % 2 == 0 {
                let promo = active_promos[(sale_idx / 8) % active_promos.len()];
                eload_lines.push(SeedELoadLine {
                    sale_id,
                    line_no: 1,
                    brand: promo.brand,
                    promo_id: Some(promo.id),
                    recipient,
                    load_amount: promo.load_amount,
                    price: promo.price,
                    status,
                    reference,
                    resolved_at,
                });
            } else {
                let brand = match (sale_idx / 8) % 4 {
                    0 => LoadBrand::Smart,
                    1 => LoadBrand::Tnt,
                    2 => LoadBrand::Globe,
                    _ => LoadBrand::Tm,
                };
                let amount = PriceCents::from_cents(
                    REGULAR_LOAD_AMOUNTS_CENTS[(sale_idx / 8) % REGULAR_LOAD_AMOUNTS_CENTS.len()],
                );
                let price = load_price(load_markup, amount);
                eload_lines.push(SeedELoadLine {
                    sale_id,
                    line_no: 1,
                    brand,
                    promo_id: None,
                    recipient,
                    load_amount: amount,
                    price,
                    status,
                    reference,
                    resolved_at,
                });
            }
        }

        if sale_idx % 20 == 5 {
            let (product_id, batch_id, _sold_qty, unit_price) =
                first_alloc.expect("every completed sale has at least one goods line");
            let refund_id = next_refund_id;
            next_refund_id += 1;

            let refund_at = if sale_idx >= HISTORICAL_SALES + LAST_7_DAYS_SALES {
                closed_at + TimeDelta::seconds(60)
            } else {
                closed_at + TimeDelta::hours(2)
            };

            let batch_pos = usize::try_from(batch_id - 1).expect("batch id is 1-based");
            batches[batch_pos].qty_on_hand += 1;

            refunds.push(SeedRefund {
                id: refund_id,
                sale_id,
                created_at: refund_at,
                reason: "Customer returned unopened pack",
            });
            refund_lines.push(SeedRefundLine {
                refund_id,
                product_id,
                qty: 1,
                unit_price,
            });
            refund_line_batches.push(SeedRefundLineBatch {
                refund_id,
                product_id,
                batch_id,
                qty: 1,
            });
        }
    }

    let mut held_sales = Vec::with_capacity(HELD_SALES);
    let mut held_goods_lines = Vec::with_capacity(HELD_SALES * 2);
    for held_idx in 0..HELD_SALES {
        let sale_id = i64::try_from(TOTAL_COMPLETED_SALES + held_idx + 1).expect("sale id fits");
        let created_at = today_start + TimeDelta::seconds(i64::try_from(held_idx * 10).unwrap());
        held_sales.push(SeedHeldSale {
            id: sale_id,
            created_at,
        });
        let count = if held_idx == 2 { 2 } else { 1 };
        for offset in 0..count {
            let prod_idx = sellable_indices[(held_idx * 5 + offset) % sellable_indices.len()];
            let product = &products[prod_idx];
            let first_batch = &batches[product_batches[prod_idx][0]];
            held_goods_lines.push(SeedGoodsLine {
                sale_id,
                product_id: product.id,
                qty: 1,
                unit_cost: first_batch.unit_cost,
                unit_price: product
                    .selling_price
                    .expect("sellable product has selling price"),
            });
        }
    }

    debug_assert_eq!(products.len(), DEFAULT_SCALE_TARGET.products);
    debug_assert_eq!(batches.len(), DEFAULT_SCALE_TARGET.batches);
    debug_assert_eq!(promos.len(), DEFAULT_SCALE_TARGET.promos);
    debug_assert_eq!(sales.len(), DEFAULT_SCALE_TARGET.completed_sales);
    debug_assert_eq!(refunds.len(), DEFAULT_SCALE_TARGET.refunds);
    debug_assert_eq!(held_sales.len(), DEFAULT_SCALE_TARGET.held_sales);

    // 1. E-load markups and promos
    tx.execute(
        "UPDATE eload_markup SET rate_bp = ?1 WHERE network IN (?2, ?3)",
        params![load_markup, Network::Smart, Network::Globe],
    )?;
    {
        let mut stmt = tx.prepare(
            "INSERT INTO eload_promo (id, brand, code, description, load_amount_cents, status)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )?;
        for promo in &promos {
            stmt.execute(params![
                promo.id,
                promo.brand,
                promo.code,
                promo.description,
                promo.load_amount,
                promo.status,
            ])?;
        }
    }

    // 2. Products
    {
        let mut stmt = tx.prepare(
            "INSERT INTO product (id, name, category, brand_name, strength, size, markup_bp, price_override_cents, status)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        )?;
        for p in &products {
            stmt.execute(params![
                p.id,
                p.name,
                p.category,
                p.brand_name,
                p.strength,
                p.size,
                p.markup,
                p.price_override,
                p.status,
            ])?;
        }
    }

    // 3. Stock batches (final post-sale / post-refund qty_on_hand)
    {
        let mut stmt = tx.prepare(
            "INSERT INTO stock_batch (id, product_id, qty_received, qty_on_hand, total_cost_cents, unit_cost_cents, expiry_date, received_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        )?;
        for b in &batches {
            stmt.execute(params![
                b.id,
                b.product_id,
                b.qty_received,
                b.qty_on_hand,
                b.total_cost,
                b.unit_cost,
                b.expiry,
                b.received_at,
            ])?;
        }
    }

    // 4. Completed sales: insert as 'ongoing' first so line triggers permit inserts.
    {
        let mut stmt = tx.prepare(
            "INSERT INTO sale (id, created_at, status, closed_at)
             VALUES (?1, ?2, 'ongoing', NULL)",
        )?;
        for s in &sales {
            stmt.execute(params![s.id, s.created_at])?;
        }
    }
    {
        let mut stmt = tx.prepare(
            "INSERT INTO goods_line (sale_id, product_id, qty, unit_cost_cents, unit_price_cents)
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )?;
        for g in &goods_lines {
            stmt.execute(params![
                g.sale_id,
                g.product_id,
                g.qty,
                g.unit_cost,
                g.unit_price,
            ])?;
        }
    }
    {
        let mut stmt = tx.prepare(
            "INSERT INTO goods_line_batch (sale_id, product_id, batch_id, qty)
             VALUES (?1, ?2, ?3, ?4)",
        )?;
        for glb in &goods_line_batches {
            stmt.execute(params![glb.sale_id, glb.product_id, glb.batch_id, glb.qty])?;
        }
    }
    {
        let mut stmt = tx.prepare(
            "INSERT INTO eload_line (sale_id, line_no, brand, promo_id, recipient, load_amount_cents, price_cents, status, reference, resolved_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        )?;
        for e in &eload_lines {
            stmt.execute(params![
                e.sale_id,
                e.line_no,
                e.brand,
                e.promo_id,
                &e.recipient,
                e.load_amount,
                e.price,
                e.status,
                e.reference,
                e.resolved_at,
            ])?;
        }
    }
    {
        let mut stmt =
            tx.prepare("UPDATE sale SET status = 'completed', closed_at = ?2 WHERE id = ?1")?;
        for s in &sales {
            stmt.execute(params![s.id, s.closed_at])?;
        }
    }

    // 5. Refunds (after sales are marked 'completed')
    {
        let mut stmt = tx.prepare(
            "INSERT INTO refund (id, sale_id, created_at, reason)
             VALUES (?1, ?2, ?3, ?4)",
        )?;
        for r in &refunds {
            stmt.execute(params![r.id, r.sale_id, r.created_at, r.reason])?;
        }
    }
    {
        let mut stmt = tx.prepare(
            "INSERT INTO refund_line (refund_id, product_id, qty, unit_price_cents)
             VALUES (?1, ?2, ?3, ?4)",
        )?;
        for rl in &refund_lines {
            stmt.execute(params![rl.refund_id, rl.product_id, rl.qty, rl.unit_price])?;
        }
    }
    {
        let mut stmt = tx.prepare(
            "INSERT INTO refund_line_batch (refund_id, product_id, batch_id, qty)
             VALUES (?1, ?2, ?3, ?4)",
        )?;
        for rlb in &refund_line_batches {
            stmt.execute(params![
                rlb.refund_id,
                rlb.product_id,
                rlb.batch_id,
                rlb.qty,
            ])?;
        }
    }

    // 6. Paused held sales (no stock deduction)
    {
        let mut stmt = tx.prepare(
            "INSERT INTO sale (id, created_at, status, closed_at)
             VALUES (?1, ?2, 'paused', NULL)",
        )?;
        for hs in &held_sales {
            stmt.execute(params![hs.id, hs.created_at])?;
        }
    }
    {
        let mut stmt = tx.prepare(
            "INSERT INTO goods_line (sale_id, product_id, qty, unit_cost_cents, unit_price_cents)
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )?;
        for g in &held_goods_lines {
            stmt.execute(params![
                g.sale_id,
                g.product_id,
                g.qty,
                g.unit_cost,
                g.unit_price,
            ])?;
        }
    }

    tx.commit()?;

    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    tracing::info!(
        target: "pharmacia_ui::scale",
        products = DEFAULT_SCALE_TARGET.products,
        batches = DEFAULT_SCALE_TARGET.batches,
        promos = DEFAULT_SCALE_TARGET.promos,
        completed_sales = DEFAULT_SCALE_TARGET.completed_sales,
        refunds = DEFAULT_SCALE_TARGET.refunds,
        held_sales = DEFAULT_SCALE_TARGET.held_sales,
        elapsed_ms,
        "scale dataset seeded",
    );

    Ok(Some(DEFAULT_SCALE_TARGET))
}

fn build_promos(load_markup: MarkupRate) -> Vec<SeedPromo> {
    let specs: [(LoadBrand, &str, &str, u32, PromoStatus); 12] = [
        (
            LoadBrand::Smart,
            "GIGA50",
            "2GB + unli all-net texts, 3 days",
            5_000,
            PromoStatus::Active,
        ),
        (
            LoadBrand::Smart,
            "GIGA99",
            "6GB + unli all-net texts, 7 days",
            9_900,
            PromoStatus::Active,
        ),
        (
            LoadBrand::Smart,
            "ALLDATA30",
            "2GB shareable data, 3 days",
            3_000,
            PromoStatus::Active,
        ),
        (
            LoadBrand::Tnt,
            "SURFSAYA20",
            "200MB + unli TNT/Smart calls, 3 days",
            2_000,
            PromoStatus::Active,
        ),
        (
            LoadBrand::Tnt,
            "SURFSAYA50",
            "2GB + unli all-net texts, 3 days",
            5_000,
            PromoStatus::Active,
        ),
        (
            LoadBrand::Tnt,
            "ML10",
            "1GB gaming data, 3 days",
            1_000,
            PromoStatus::Active,
        ),
        (
            LoadBrand::Globe,
            "GO50",
            "5GB all-access data, 3 days",
            5_000,
            PromoStatus::Active,
        ),
        (
            LoadBrand::Globe,
            "GO90",
            "8GB all-access data, 7 days",
            9_000,
            PromoStatus::Active,
        ),
        (
            LoadBrand::Globe,
            "GO90_OLD",
            "Retired promo",
            9_000,
            PromoStatus::Inactive,
        ),
        (
            LoadBrand::Tm,
            "EZ50",
            "2GB + unli texts, 3 days",
            5_000,
            PromoStatus::Active,
        ),
        (
            LoadBrand::Tm,
            "EZ70",
            "3GB + unli all-net texts, 7 days",
            7_000,
            PromoStatus::Active,
        ),
        (
            LoadBrand::Tm,
            "EZ30_OLD",
            "Retired promo",
            3_000,
            PromoStatus::Inactive,
        ),
    ];

    specs
        .into_iter()
        .enumerate()
        .map(|(i, (brand, code, description, amount_cents, status))| {
            let load_amount = PriceCents::from_cents(amount_cents);
            let price = load_price(load_markup, load_amount);
            SeedPromo {
                id: i64::try_from(i + 1).expect("promo id fits i64"),
                brand,
                code,
                description,
                load_amount,
                price,
                status,
            }
        })
        .collect()
}

fn build_catalog(
    now: DateTime<Utc>,
    today: NaiveDate,
) -> (Vec<SeedProduct>, Vec<SeedBatch>, Vec<Vec<usize>>) {
    let total = DEFAULT_SCALE_TARGET.products;
    let mut products = Vec::with_capacity(total);
    let mut batches = Vec::with_capacity(DEFAULT_SCALE_TARGET.batches);
    let mut product_batches: Vec<Vec<usize>> = Vec::with_capacity(total);
    let mut next_batch_id: i64 = 1;

    for idx in 0..total {
        let product_id = i64::try_from(idx + 1).expect("product id fits i64");
        let slot = idx % 20;
        let status = if slot == 19 {
            ProductStatus::Inactive
        } else {
            ProductStatus::Active
        };
        let markup = MarkupRate::from_basis_point(u32::try_from(2500 + (idx % 6) * 500).unwrap())
            .expect("valid markup");
        let base_unit_cents = u32::try_from(350 + (idx % 40) * 125).unwrap();

        let (name, category, brand_name, strength, size) = if idx < MEDICINE_COUNT {
            let generic = MEDICINE_GENERICS[idx % MEDICINE_GENERICS.len()];
            let variant = idx / MEDICINE_GENERICS.len() + 1;
            let brand = if idx % 5 == 0 {
                None
            } else {
                Some(format!(
                    "{} V{variant}",
                    MEDICINE_BRANDS[idx % MEDICINE_BRANDS.len()]
                ))
            };
            let strength_str = if generic == "Paracetamol" && idx < 120 {
                "500 mg tab".to_owned()
            } else {
                MEDICINE_STRENGTHS[idx % MEDICINE_STRENGTHS.len()].to_owned()
            };
            let size_str = match idx % 4 {
                0 => Some("10s".to_owned()),
                1 => Some("20s".to_owned()),
                2 => Some("60 ml".to_owned()),
                _ => Some("100s".to_owned()),
            };
            (
                generic.to_owned(),
                CategoryKind::Medicine,
                brand,
                Some(strength_str),
                size_str,
            )
        } else if idx < MEDICINE_COUNT + COSMETICS_COUNT {
            let local = idx - MEDICINE_COUNT;
            let base = COSMETICS_NAMES[local % COSMETICS_NAMES.len()];
            (
                format!("{base} {:02}", local / COSMETICS_NAMES.len() + 1),
                CategoryKind::Cosmetics,
                None,
                None,
                Some(format!("{} ml", 50 + (local % 5) * 50)),
            )
        } else if idx < MEDICINE_COUNT + COSMETICS_COUNT + FOOD_COUNT {
            let local = idx - MEDICINE_COUNT - COSMETICS_COUNT;
            let base = FOOD_NAMES[local % FOOD_NAMES.len()];
            (
                format!("{base} {:02}", local / FOOD_NAMES.len() + 1),
                CategoryKind::Food,
                None,
                None,
                Some(format!("{} g", 25 + (local % 6) * 25)),
            )
        } else if idx < MEDICINE_COUNT + COSMETICS_COUNT + FOOD_COUNT + BEVERAGE_COUNT {
            let local = idx - MEDICINE_COUNT - COSMETICS_COUNT - FOOD_COUNT;
            let base = BEVERAGE_NAMES[local % BEVERAGE_NAMES.len()];
            (
                format!("{base} {:02}", local / BEVERAGE_NAMES.len() + 1),
                CategoryKind::Beverage,
                None,
                None,
                Some(format!("{} ml", 250 + (local % 4) * 250)),
            )
        } else {
            let local = idx - MEDICINE_COUNT - COSMETICS_COUNT - FOOD_COUNT - BEVERAGE_COUNT;
            let base = MISC_NAMES[local % MISC_NAMES.len()];
            (
                format!("{base} {:02}", local / MISC_NAMES.len() + 1),
                CategoryKind::Misc,
                None,
                None,
                Some("1 pack".to_owned()),
            )
        };

        let is_medicine = category == CategoryKind::Medicine;
        let specs = batch_specs_for_slot(slot, idx, is_medicine, today);
        let mut indices = Vec::with_capacity(specs.len());
        let mut active_max_unit_cost: Option<PriceCents> = None;

        for (b_i, (qty_received, qty_on_hand, expiry, cost_bump)) in specs.into_iter().enumerate() {
            let unit_cents = base_unit_cents + cost_bump;
            let total_cost = PriceCents::from_cents(unit_cents * qty_received);
            let unit_cost =
                batch_unit_cost(total_cost, qty_received).expect("qty_received is positive");
            let received_at = now - TimeDelta::days(i64::try_from(120 - b_i * 15).unwrap());

            if qty_on_hand > 0 && expiry.is_none_or(|d| d >= today) {
                active_max_unit_cost = Some(
                    active_max_unit_cost.map_or(unit_cost, |cur| cur.max(unit_cost)),
                );
            }

            let batch_idx = batches.len();
            batches.push(SeedBatch {
                id: next_batch_id,
                product_id,
                qty_received,
                qty_on_hand,
                total_cost,
                unit_cost,
                expiry,
                received_at,
            });
            next_batch_id += 1;
            indices.push(batch_idx);
        }

        let selling_price =
            resolve_selling_price(active_max_unit_cost, markup, None);

        products.push(SeedProduct {
            id: product_id,
            name,
            category,
            brand_name,
            strength,
            size,
            markup,
            price_override: None,
            status,
            selling_price,
        });
        product_batches.push(indices);
    }

    (products, batches, product_batches)
}

fn batch_specs_for_slot(
    slot: usize,
    idx: usize,
    is_medicine: bool,
    today: NaiveDate,
) -> Vec<(u32, u32, Option<NaiveDate>, u32)> {
    let soon_30 = 5 + u64::try_from(idx % 24).unwrap();
    let soon_90 = 35 + u64::try_from(idx % 51).unwrap();
    let future = |days: u64| Some(today.checked_add_days(Days::new(days)).expect("valid date"));
    let past = |days: u64| Some(today.checked_sub_days(Days::new(days)).expect("valid date"));

    match slot {
        // Unstocked out-of-stock (0 batches)
        0 => vec![],
        // Depleted historical batches (2 batches, qty_on_hand = 0)
        1 => vec![(20, 0, future(90), 0), (20, 0, future(180), 25)],
        // Expired-only (2 batches)
        2 => vec![(15, 8, past(45), 0), (15, 10, past(15), 20)],
        // Mixed expired + valid (4 batches)
        3 => vec![
            (20, 10, past(20), 0),
            (250, 250, future(120), 10),
            (250, 250, future(240), 20),
            (250, 250, future(360), 30),
        ],
        // Expiring <= 30d (4 batches)
        4 => vec![
            (250, 250, future(soon_30), 0),
            (250, 250, future(150), 10),
            (250, 250, future(270), 20),
            (250, 250, future(390), 30),
        ],
        // Expiring 31..=90d (3 batches)
        5 => vec![
            (250, 250, future(soon_90), 0),
            (250, 250, future(210), 15),
            (250, 250, future(330), 30),
        ],
        // Undated for non-medicine, long-dated for medicine (3 batches)
        6 => {
            let exp = if is_medicine { future(400) } else { None };
            vec![
                (250, 250, exp, 0),
                (250, 250, exp, 15),
                (250, 250, exp, 30),
            ]
        }
        // Standard future 4-batch slots (7..=10)
        7..=10 => vec![
            (250, 250, future(100), 0),
            (250, 250, future(220), 10),
            (250, 250, future(340), 20),
            (250, 250, future(460), 30),
        ],
        // Standard future 3-batch slots (11..=18)
        11..=18 => vec![
            (250, 250, future(140), 0),
            (250, 250, future(280), 15),
            (250, 250, future(420), 30),
        ],
        // Inactive (5% = 60 products, 2 batches)
        _ => vec![(40, 40, future(180), 0), (40, 40, future(360), 20)],
    }
}

fn find_eligible_batch(
    batches: &[SeedBatch],
    batch_indices: &[usize],
    needed: u32,
    today: NaiveDate,
) -> Option<usize> {
    batch_indices
        .iter()
        .copied()
        .filter(|&b_idx| {
            let b = &batches[b_idx];
            b.qty_on_hand >= needed && b.expiry.is_none_or(|d| d >= today)
        })
        .min_by_key(|&b_idx| {
            let b = &batches[b_idx];
            (b.expiry.is_none(), b.expiry, b.received_at, b.id)
        })
}

fn lerp_time(
    start: DateTime<Utc>,
    end: DateTime<Utc>,
    index: usize,
    count: usize,
) -> DateTime<Utc> {
    if count <= 1 || end <= start {
        return start;
    }
    let span_secs = (end - start).num_seconds();
    let offset_secs =
        span_secs * i64::try_from(index).unwrap() / i64::try_from(count - 1).unwrap();
    start + TimeDelta::seconds(offset_secs)
}

fn make_phone(sale_idx: usize) -> PhoneNumber {
    let prefix = PHONE_PREFIXES[sale_idx % PHONE_PREFIXES.len()];
    let suffix = (1_000_000 + (sale_idx * 7919) % 8_999_999) as u32;
    PhoneNumber::parse(&format!("{prefix}{suffix:07}")).expect("valid 11-digit phone number")
}

#[cfg(test)]
mod tests {
    use chrono::FixedOffset;
    use pharmacia_core::db::open_in_memory;

    use super::*;

    fn fixed_clock_pht() -> Clock {
        fn now() -> DateTime<Utc> {
            DateTime::parse_from_rfc3339("2026-12-20T10:00:00Z")
                .unwrap()
                .to_utc()
        }
        Clock::with_offset(now, FixedOffset::east_opt(8 * 3600).unwrap())
    }

    fn count(conn: &Connection, sql: &str) -> i64 {
        conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn seed_scale_populates_once_and_skips_any_non_empty_table() {
        let clock = fixed_clock_pht();
        let mut conn = open_in_memory().unwrap();

        let counts = seed_scale_if_empty_with_clock(&mut conn, clock)
            .unwrap()
            .expect("empty DB should be seeded");
        assert_eq!(counts, DEFAULT_SCALE_TARGET);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM product"), 1_200);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM stock_batch"), 3_600);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM eload_promo"), 12);
        assert_eq!(
            count(&conn, "SELECT COUNT(*) FROM sale WHERE status = 'completed'"),
            2_400
        );
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM refund"), 120);
        assert_eq!(
            count(&conn, "SELECT COUNT(*) FROM sale WHERE status = 'paused'"),
            3
        );

        // Calling a second time is a no-op and preserves counts.
        assert_eq!(seed_scale_if_empty_with_clock(&mut conn, clock).unwrap(), None);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM product"), 1_200);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM stock_batch"), 3_600);
        assert_eq!(
            count(&conn, "SELECT COUNT(*) FROM sale WHERE status = 'completed'"),
            2_400
        );

        // Non-empty product table skips seeding.
        let mut with_product = open_in_memory().unwrap();
        with_product
            .execute(
                "INSERT INTO product (name, category, brand_name, strength, size, markup_bp, price_override_cents, status)
                 VALUES ('Existing', 'misc', NULL, NULL, NULL, 2000, NULL, 'active')",
                [],
            )
            .unwrap();
        assert_eq!(
            seed_scale_if_empty_with_clock(&mut with_product, clock).unwrap(),
            None
        );

        // Non-empty eload_promo table skips seeding.
        let mut with_promo = open_in_memory().unwrap();
        with_promo
            .execute(
                "INSERT INTO eload_promo (brand, code, description, load_amount_cents, status)
                 VALUES ('smart', 'EXISTING', NULL, 5000, 'active')",
                [],
            )
            .unwrap();
        assert_eq!(
            seed_scale_if_empty_with_clock(&mut with_promo, clock).unwrap(),
            None
        );

        // Non-empty sale table skips seeding.
        let mut with_sale = open_in_memory().unwrap();
        with_sale
            .execute(
                "INSERT INTO sale (created_at, status, closed_at) VALUES (?1, 'new', NULL)",
                params![clock.now_utc()],
            )
            .unwrap();
        assert_eq!(
            seed_scale_if_empty_with_clock(&mut with_sale, clock).unwrap(),
            None
        );
    }
}
