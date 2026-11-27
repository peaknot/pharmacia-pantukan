use chrono::{Days, NaiveDate};
use pharmacia_core::decimal::DecimalParseErr;
use pharmacia_core::logic::product::validate_new_product;
use pharmacia_core::model::{
    BatchId, Category, CategoryKind, Drug, NewProduct, PriceCents, Product, ProductStatus,
    ProductWithStock, StockBatch,
};
use slint::SharedString;

use crate::{BadgeTone, BatchRow, ProductRow, SelectedProductDetail};

pub const EXPIRING_SOON_DAYS: u64 = 30;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductFormValues {
    pub category_index: i32,
    pub name: SharedString,
    pub brand: SharedString,
    pub strength: SharedString,
    pub size: SharedString,
    pub cost: SharedString,
    pub price: SharedString,
    pub status_index: i32,
}

impl ProductFormValues {
    pub fn from_product(product: &Product) -> Self {
        let (brand, strength) = match &product.category {
            Category::Medicine(drug) => (
                drug.brand_name.as_deref().unwrap_or_default().into(),
                drug.strength.as_deref().unwrap_or_default().into(),
            ),
            _ => (SharedString::new(), SharedString::new()),
        };

        Self {
            category_index: form_category_index(&product.category),
            name: product.name.as_str().into(),
            brand,
            strength,
            size: product.size.as_deref().unwrap_or_default().into(),
            cost: format_price_editable(product.cost),
            price: format_price_editable(product.price),
            status_index: form_status_index(product.status),
        }
    }
}

pub fn filter_category_from_index(index: i32) -> Option<CategoryKind> {
    match index {
        1 => Some(CategoryKind::Medicine),
        2 => Some(CategoryKind::Cosmetics),
        3 => Some(CategoryKind::Food),
        4 => Some(CategoryKind::Beverage),
        5 => Some(CategoryKind::Misc),
        _ => None,
    }
}

pub fn filter_status_from_index(index: i32) -> Option<ProductStatus> {
    match index {
        0 => Some(ProductStatus::Active),
        1 => Some(ProductStatus::Inactive),
        _ => None,
    }
}

pub fn form_category_index(category: &Category) -> i32 {
    match category {
        Category::Medicine(_) => 0,
        Category::Cosmetics => 1,
        Category::Food => 2,
        Category::Beverage => 3,
        Category::Misc => 4,
    }
}

pub fn form_status_index(status: ProductStatus) -> i32 {
    match status {
        ProductStatus::Active => 0,
        ProductStatus::Inactive => 1,
    }
}

pub fn format_price_editable(price: PriceCents) -> SharedString {
    slint::format!("{}.{:02}", price.cents() / 100, price.cents() % 100)
}

pub fn parse_price_field(label: &str, raw: &str) -> Result<PriceCents, String> {
    let cleaned = raw.trim().strip_prefix('₱').unwrap_or(raw).trim();
    PriceCents::try_from(cleaned).map_err(|err| match err {
        DecimalParseErr::Empty => format!("{label}: enter an amount (for example, 12.50)."),
        DecimalParseErr::NotANumber => format!("{label}: enter a valid amount like 12.50."),
        DecimalParseErr::TooManyDecimals => {
            format!("{label}: use at most two decimal places.")
        }
        DecimalParseErr::Negative => format!("{label}: amount cannot be negative."),
        DecimalParseErr::OutOfRange => format!("{label}: amount is too large."),
    })
}

pub fn parse_product_form(input: &ProductFormValues) -> Result<NewProduct, String> {
    let trimmed_name = input.name.trim();
    if trimmed_name.is_empty() {
        let msg = if input.category_index == 0 {
            "Generic name is required."
        } else {
            "Product name is required."
        };
        return Err(msg.to_owned());
    }

    let category = match input.category_index {
        0 => Category::Medicine(Drug {
            brand_name: non_empty_opt(&input.brand),
            strength: non_empty_opt(&input.strength),
        }),
        1 => Category::Cosmetics,
        2 => Category::Food,
        3 => Category::Beverage,
        4 => Category::Misc,
        _ => return Err("Select a valid category.".to_owned()),
    };

    let cost = parse_price_field("Cost", &input.cost)?;
    let price = parse_price_field("Selling price", &input.price)?;
    let status = match input.status_index {
        0 => ProductStatus::Active,
        1 => ProductStatus::Inactive,
        _ => return Err("Select a valid status.".to_owned()),
    };

    validate_new_product(NewProduct {
        name: trimmed_name.to_owned(),
        size: non_empty_opt(&input.size),
        cost,
        price,
        category,
        status,
    })
    .map_err(|err| err.to_string())
}

pub fn parse_batch_form(
    qty_raw: &str,
    cost_raw: &str,
    expiry_raw: &str,
) -> Result<(u32, PriceCents, Option<NaiveDate>), String> {
    let qty: u32 = qty_raw
        .trim()
        .parse()
        .ok()
        .filter(|&n| n > 0)
        .ok_or_else(|| "Quantity must be a whole number greater than zero.".to_owned())?;

    let unit_cost = parse_price_field("Unit cost", cost_raw)?;

    let trimmed_expiry = expiry_raw.trim();
    let expiry = if trimmed_expiry.is_empty() {
        None
    } else {
        let date = NaiveDate::parse_from_str(trimmed_expiry, "%Y-%m-%d").map_err(|_| {
            "Expiry date: use YYYY-MM-DD (for example, 2027-06-30) or leave blank.".to_owned()
        })?;
        Some(date)
    };

    Ok((qty, unit_cost, expiry))
}

pub fn format_subtitle(product: &Product) -> SharedString {
    let mut parts: Vec<&str> = Vec::with_capacity(3);
    if let Category::Medicine(drug) = &product.category {
        if let Some(brand) = drug.brand_name.as_deref() {
            parts.push(brand);
        }
        if let Some(strength) = drug.strength.as_deref() {
            parts.push(strength);
        }
    }
    if let Some(size) = product.size.as_deref() {
        parts.push(size);
    }
    parts.join(" · ").into()
}

pub fn to_product_row(item: &ProductWithStock, today: NaiveDate) -> ProductRow {
    let (expiry_text, expiry_tone) = format_expiry_status(item.on_hand, item.next_expiry, today, true);

    ProductRow {
        name: item.product.name.as_str().into(),
        subtitle: format_subtitle(&item.product),
        category_label: category_label(&item.product.category).into(),
        price: item.product.price.to_string().into(),
        on_hand: slint::format!("{}", item.on_hand),
        expiry_text,
        expiry_tone,
        inactive: item.product.status == ProductStatus::Inactive,
    }
}

pub fn to_selected_detail(
    item: Option<&ProductWithStock>,
    today: NaiveDate,
) -> SelectedProductDetail {
    let Some(item) = item else {
        return SelectedProductDetail::default();
    };

    let (next_expiry_text, next_expiry_tone) =
        format_expiry_status(item.on_hand, item.next_expiry, today, false);
    let inactive = item.product.status == ProductStatus::Inactive;

    SelectedProductDetail {
        has_selection: true,
        name: item.product.name.as_str().into(),
        subtitle: format_subtitle(&item.product),
        category_label: category_label(&item.product.category).into(),
        status_label: if inactive { "Inactive" } else { "Active" }.into(),
        inactive,
        cost: item.product.cost.to_string().into(),
        price: item.product.price.to_string().into(),
        on_hand: slint::format!("{}", item.on_hand),
        next_expiry_text,
        next_expiry_tone,
    }
}

pub fn to_batch_rows(
    batches: &[StockBatch],
    next_fefo: Option<BatchId>,
    today: NaiveDate,
) -> Vec<BatchRow> {
    batches
        .iter()
        .map(|batch| {
            let depleted = batch.qty_on_hand == 0;
            let is_next_fefo = !depleted && Some(batch.id) == next_fefo;
            let is_expired = !depleted && batch.expiry.is_some_and(|d| d < today);

            let (tag_text, tag_tone) = if depleted {
                ("DEPLETED", BadgeTone::Muted)
            } else if is_next_fefo {
                ("NEXT FEFO", BadgeTone::Good)
            } else if is_expired {
                ("EXPIRED", BadgeTone::Danger)
            } else {
                ("", BadgeTone::Neutral)
            };

            let expiry_text = match batch.expiry {
                Some(d) => slint::format!("Exp {d}"),
                None => "No expiry".into(),
            };

            BatchRow {
                qty_text: slint::format!("{} / {}", batch.qty_on_hand, batch.qty_received),
                unit_cost: batch.unit_cost.to_string().into(),
                expiry_text,
                received_text: slint::format!("Received {}", batch.received_at.date_naive()),
                tag_text: tag_text.into(),
                tag_tone,
                is_next_fefo,
                depleted,
            }
        })
        .collect()
}

fn non_empty_opt(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn category_label(category: &Category) -> &'static str {
    match category {
        Category::Medicine(_) => "Medicine",
        Category::Cosmetics => "Cosmetics",
        Category::Food => "Food",
        Category::Beverage => "Beverage",
        Category::Misc => "Misc",
    }
}

fn format_expiry_status(
    on_hand: u32,
    next_expiry: Option<NaiveDate>,
    today: NaiveDate,
    prefix_exp: bool,
) -> (SharedString, BadgeTone) {
    if on_hand == 0 {
        return ("Out of stock".into(), BadgeTone::Neutral);
    }

    let Some(exp) = next_expiry else {
        return ("No expiry".into(), BadgeTone::Neutral);
    };

    if exp < today {
        return (slint::format!("Expired {exp}"), BadgeTone::Danger);
    }

    let soon_cutoff = today
        .checked_add_days(Days::new(EXPIRING_SOON_DAYS))
        .unwrap_or(NaiveDate::MAX);
    let tone = if exp <= soon_cutoff {
        BadgeTone::Warn
    } else {
        BadgeTone::Good
    };
    let text = if prefix_exp {
        slint::format!("Exp {exp}")
    } else {
        slint::format!("{exp}")
    };
    (text, tone)
}

#[cfg(test)]
mod tests {
    use chrono::{DateTime, TimeZone, Utc};
    use pharmacia_core::model::{Drug, ProductId};

    use super::*;
    use crate::BadgeTone;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    fn ts(y: i32, m: u32, day: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, m, day, 9, 0, 0).unwrap()
    }

    fn cents(s: &str) -> PriceCents {
        PriceCents::try_from(s).unwrap()
    }

    #[test]
    fn price_editable_roundtrips_and_accepts_optional_peso_prefix() {
        assert_eq!(format_price_editable(cents("3.50")), "3.50");
        assert_eq!(format_price_editable(PriceCents::ZERO), "0.00");

        assert_eq!(parse_price_field("Cost", " 3.50 "), Ok(cents("3.50")));
        assert_eq!(parse_price_field("Cost", "₱12.5"), Ok(cents("12.50")));
        assert_eq!(parse_price_field("Cost", " ₱ 0 "), Ok(PriceCents::ZERO));

        assert!(parse_price_field("Cost", "").unwrap_err().contains("Cost"));
        assert!(parse_price_field("Price", "-5").unwrap_err().contains("Price"));
        assert!(parse_price_field("Price", "1.234").unwrap_err().contains("Price"));
    }

    #[test]
    fn parse_product_form_handles_medicine_retail_and_category_switch() {
        let med_form = ProductFormValues {
            category_index: 0,
            name: "  Paracetamol ".into(),
            brand: " Biogesic ".into(),
            strength: "  ".into(),
            size: " 10s ".into(),
            cost: "3.50".into(),
            price: "₱5.00".into(),
            status_index: 0,
        };
        assert_eq!(
            parse_product_form(&med_form).unwrap(),
            NewProduct {
                name: "Paracetamol".into(),
                size: Some("10s".into()),
                cost: cents("3.50"),
                price: cents("5.00"),
                category: Category::Medicine(Drug {
                    brand_name: Some("Biogesic".into()),
                    strength: None,
                }),
                status: ProductStatus::Active,
            }
        );

        // Switching from Medicine -> Food ignores leftover brand/strength text.
        let food_form = ProductFormValues {
            category_index: 2,
            name: "SkyFlakes".into(),
            brand: "Leftover Brand".into(),
            strength: "500 mg".into(),
            size: "".into(),
            cost: "7.00".into(),
            price: "10.00".into(),
            status_index: 1,
        };
        assert_eq!(
            parse_product_form(&food_form).unwrap(),
            NewProduct {
                name: "SkyFlakes".into(),
                size: None,
                cost: cents("7.00"),
                price: cents("10.00"),
                category: Category::Food,
                status: ProductStatus::Inactive,
            }
        );

        let blank_med = ProductFormValues {
            name: "   ".into(),
            ..med_form
        };
        assert!(parse_product_form(&blank_med).unwrap_err().contains("Generic name"));

        let blank_food = ProductFormValues {
            name: "".into(),
            ..food_form
        };
        assert!(parse_product_form(&blank_food).unwrap_err().contains("Product name"));
    }

    #[test]
    fn parse_batch_form_validates_qty_cost_and_optional_iso_date() {
        assert_eq!(
            parse_batch_form(" 12 ", "₱3.50", " 2027-06-30 ").unwrap(),
            (12, cents("3.50"), Some(d(2027, 6, 30)))
        );
        assert_eq!(
            parse_batch_form("5", "10", "   ").unwrap(),
            (5, cents("10.00"), None)
        );

        assert!(parse_batch_form("0", "10.00", "").is_err());
        assert!(parse_batch_form("abc", "10.00", "").is_err());
        assert!(parse_batch_form("5", "-1", "").is_err());
        let bad_date = parse_batch_form("5", "10.00", "2026-02-30").unwrap_err();
        assert!(bad_date.contains("YYYY-MM-DD"));
        let slash_date = parse_batch_form("5", "10.00", "12/01/2026").unwrap_err();
        assert!(slash_date.contains("YYYY-MM-DD"));
    }

    #[test]
    fn product_and_detail_formatters_classify_out_of_stock_expired_soon_and_good() {
        let today = d(2026, 11, 27);

        let med = Product {
            id: ProductId(1),
            name: "Paracetamol".into(),
            size: Some("10s".into()),
            cost: cents("3.50"),
            price: cents("5.00"),
            category: Category::Medicine(Drug {
                brand_name: Some("Biogesic".into()),
                strength: Some("500 mg tab".into()),
            }),
            status: ProductStatus::Active,
        };
        assert_eq!(format_subtitle(&med), "Biogesic · 500 mg tab · 10s");

        let form = ProductFormValues::from_product(&med);
        assert_eq!(form.category_index, 0);
        assert_eq!(form.brand, "Biogesic");
        assert_eq!(form.cost, "3.50");
        assert_eq!(form.price, "5.00");

        let soon = to_product_row(
            &ProductWithStock {
                product: med.clone(),
                on_hand: 20,
                next_expiry: Some(d(2026, 12, 27)),
            },
            today,
        );
        assert_eq!(soon.expiry_text, "Exp 2026-12-27");
        assert_eq!(soon.expiry_tone, BadgeTone::Warn);

        let good = to_product_row(
            &ProductWithStock {
                product: med.clone(),
                on_hand: 20,
                next_expiry: Some(d(2026, 12, 28)),
            },
            today,
        );
        assert_eq!(good.expiry_text, "Exp 2026-12-28");
        assert_eq!(good.expiry_tone, BadgeTone::Good);

        let expired_item = ProductWithStock {
            product: med.clone(),
            on_hand: 4,
            next_expiry: Some(d(2026, 11, 26)),
        };
        let expired = to_product_row(&expired_item, today);
        assert_eq!(expired.expiry_text, "Expired 2026-11-26");
        assert_eq!(expired.expiry_tone, BadgeTone::Danger);

        let detail = to_selected_detail(Some(&expired_item), today);
        assert!(detail.has_selection);
        assert_eq!(detail.next_expiry_text, "Expired 2026-11-26");
        assert_eq!(detail.next_expiry_tone, BadgeTone::Danger);

        let oos = to_product_row(
            &ProductWithStock {
                product: med,
                on_hand: 0,
                next_expiry: None,
            },
            today,
        );
        assert_eq!(oos.expiry_text, "Out of stock");
        assert_eq!(oos.expiry_tone, BadgeTone::Neutral);

        assert!(!to_selected_detail(None, today).has_selection);
    }

    #[test]
    fn batch_rows_mark_next_fefo_expired_and_depleted() {
        let today = d(2026, 11, 27);
        let batches = vec![
            StockBatch {
                id: BatchId(1),
                product_id: ProductId(1),
                qty_received: 10,
                qty_on_hand: 4,
                unit_cost: cents("7.00"),
                expiry: Some(d(2026, 10, 1)),
                received_at: ts(2026, 9, 1),
            },
            StockBatch {
                id: BatchId(2),
                product_id: ProductId(1),
                qty_received: 20,
                qty_on_hand: 12,
                unit_cost: cents("3.50"),
                expiry: Some(d(2026, 12, 1)),
                received_at: ts(2026, 11, 10),
            },
            StockBatch {
                id: BatchId(3),
                product_id: ProductId(1),
                qty_received: 15,
                qty_on_hand: 8,
                unit_cost: cents("3.60"),
                expiry: None,
                received_at: ts(2026, 11, 18),
            },
            StockBatch {
                id: BatchId(4),
                product_id: ProductId(1),
                qty_received: 10,
                qty_on_hand: 0,
                unit_cost: cents("3.20"),
                expiry: Some(d(2026, 1, 15)),
                received_at: ts(2025, 12, 2),
            },
        ];

        let rows = to_batch_rows(&batches, Some(BatchId(2)), today);
        assert_eq!(rows.len(), 4);

        assert_eq!(rows[0].tag_text, "EXPIRED");
        assert_eq!(rows[0].tag_tone, BadgeTone::Danger);
        assert!(!rows[0].is_next_fefo);

        assert_eq!(rows[1].qty_text, "12 / 20");
        assert_eq!(rows[1].tag_text, "NEXT FEFO");
        assert_eq!(rows[1].tag_tone, BadgeTone::Good);
        assert!(rows[1].is_next_fefo);

        assert_eq!(rows[2].expiry_text, "No expiry");
        assert_eq!(rows[2].tag_text, "");

        assert_eq!(rows[3].tag_text, "DEPLETED");
        assert_eq!(rows[3].tag_tone, BadgeTone::Muted);
        assert!(rows[3].depleted);
    }
}
