use std::collections::HashMap;

use chrono::{DateTime, Days, NaiveDate, Utc};
use pharmacia_core::eload::{
    ELoadError, LoadBrand, NetworkMarkup, NewPromo, PhoneNumber, Promo, PromoId, PromoStatus,
    checked_brand_load_price, load_price, validate_markup, validate_new_promo,
};
use pharmacia_core::money::{DecimalParseErr, MarkupRate, PriceCents};
use pharmacia_core::product::{
    Category, CategoryKind, Drug, NewProduct, Product, ProductId, ProductStatus, ProductWithStock,
    SellableProduct, validate_new_product,
};
use pharmacia_core::refund::{Refund, try_compute_refund_total};
use pharmacia_core::sale::{ELoadLine, LoadKind, LoadStatus, SaleStatus, SaleSummary};
use pharmacia_core::stock::{BatchId, StockBatch};
use slint::SharedString;

use crate::time::LocalTz;
use crate::{
    BadgeTone, BatchRow, CompletedSaleRow, ELoadPromoRow, PosProductRow, ProductRow,
    SaleDetailGoodsRow, SaleDetailLoadRow, SaleRefundHistoryRow, SelectedProductDetail,
};

pub const EXPIRING_SOON_DAYS: u64 = 30;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductFormValues {
    pub category_index: i32,
    pub name: SharedString,
    pub brand: SharedString,
    pub strength: SharedString,
    pub size: SharedString,
    pub markup: SharedString,
    pub price_override: SharedString,
    pub status_index: i32,
}

impl ProductFormValues {
    pub fn from_product(product: &Product) -> Self {
        let (brand, strength) = match &product.category {
            Category::Medicine(drug) => (
                drug.brand_name.as_deref().unwrap_or_default().into(),
                drug.strength.as_str().into(),
            ),
            _ => (SharedString::new(), SharedString::new()),
        };

        Self {
            category_index: form_category_index(&product.category),
            name: product.name.as_str().into(),
            brand,
            strength,
            size: product.size.as_deref().unwrap_or_default().into(),
            markup: format_markup_editable(product.markup),
            price_override: product
                .price_override
                .map(format_price_editable)
                .unwrap_or_default(),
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

pub fn filter_promo_status_from_index(index: i32) -> Option<PromoStatus> {
    match index {
        0 => Some(PromoStatus::Active),
        1 => Some(PromoStatus::Inactive),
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

pub fn form_promo_status_index(status: PromoStatus) -> i32 {
    match status {
        PromoStatus::Active => 0,
        PromoStatus::Inactive => 1,
    }
}

pub fn format_price_editable(price: PriceCents) -> SharedString {
    slint::format!("{}.{:02}", price.cents() / 100, price.cents() % 100)
}

pub fn format_markup_editable(rate: MarkupRate) -> SharedString {
    let bp = rate.basis_point();
    if bp.is_multiple_of(100) {
        slint::format!("{}", bp / 100)
    } else {
        slint::format!("{}.{:02}", bp / 100, bp % 100)
    }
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

pub fn parse_optional_price_field(label: &str, raw: &str) -> Result<Option<PriceCents>, String> {
    let cleaned = raw.trim().strip_prefix('₱').unwrap_or(raw).trim();
    if cleaned.is_empty() {
        return Ok(None);
    }
    parse_price_field(label, cleaned).map(Some)
}

pub fn parse_markup_field(raw: &str) -> Result<MarkupRate, String> {
    let cleaned = raw.trim().strip_suffix('%').unwrap_or(raw).trim();
    MarkupRate::try_from(cleaned).map_err(|err| match err {
        DecimalParseErr::Empty => {
            "Markup %: enter a percentage (for example, 30 or 25.5).".to_owned()
        }
        DecimalParseErr::NotANumber => {
            "Markup %: enter a valid percentage like 30 or 25.5.".to_owned()
        }
        DecimalParseErr::TooManyDecimals => {
            "Markup %: use at most two decimal places.".to_owned()
        }
        DecimalParseErr::Negative => "Markup %: percentage cannot be negative.".to_owned(),
        DecimalParseErr::OutOfRange => "Markup %: percentage cannot exceed 1000%.".to_owned(),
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
        0 => {
            let trimmed_strength = input.strength.trim();
            if trimmed_strength.is_empty() {
                return Err("Strength is required.".to_owned());
            }
            Category::Medicine(Drug {
                brand_name: non_empty_opt(&input.brand),
                strength: trimmed_strength.to_owned(),
            })
        }
        1 => Category::Cosmetics,
        2 => Category::Food,
        3 => Category::Beverage,
        4 => Category::Misc,
        _ => return Err("Select a valid category.".to_owned()),
    };

    let markup = parse_markup_field(&input.markup)?;
    let price_override = parse_optional_price_field("Price override", &input.price_override)?;
    let status = match input.status_index {
        0 => ProductStatus::Active,
        1 => ProductStatus::Inactive,
        _ => return Err("Select a valid status.".to_owned()),
    };

    validate_new_product(NewProduct {
        name: trimmed_name.to_owned(),
        size: non_empty_opt(&input.size),
        markup,
        price_override,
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

    let total_cost = parse_price_field("Total cost", cost_raw)?;

    let trimmed_expiry = expiry_raw.trim();
    let expiry = if trimmed_expiry.is_empty() {
        None
    } else {
        let date = NaiveDate::parse_from_str(trimmed_expiry, "%Y-%m-%d").map_err(|_| {
            "Expiry date: use YYYY-MM-DD (for example, 2027-06-30) or leave blank.".to_owned()
        })?;
        Some(date)
    };

    Ok((qty, total_cost, expiry))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CashEvaluation {
    Exact,
    Change(PriceCents),
    Short(PriceCents),
    Invalid(String),
}

pub fn to_pos_product_row(item: &SellableProduct, today: NaiveDate) -> PosProductRow {
    let (stock_pill_text, stock_pill_tone) =
        if item.sellable_on_hand == 0 && item.expired_on_hand > 0 {
            (
                slint::format!("{} expired", item.expired_on_hand),
                BadgeTone::Danger,
            )
        } else {
            format_expiry_status(item.sellable_on_hand, item.next_sellable_expiry, today, true)
        };

    PosProductRow {
        name: item.product.name.as_str().into(),
        subtitle: format_subtitle(&item.product),
        category_label: category_label(&item.product.category).into(),
        price: item
            .price
            .map_or_else(|| "—".into(), |p| p.to_string().into()),
        sellable_text: slint::format!("{}", item.sellable_on_hand),
        stock_pill_text,
        stock_pill_tone,
        can_add: item.sellable_on_hand > 0 && item.price.is_some(),
    }
}

pub fn load_brand_index(brand: LoadBrand) -> i32 {
    match brand {
        LoadBrand::Smart => 0,
        LoadBrand::Tnt => 1,
        LoadBrand::Globe => 2,
        LoadBrand::Tm => 3,
    }
}

pub fn filter_load_brand_from_index(index: i32) -> Option<LoadBrand> {
    match index {
        1 => Some(LoadBrand::Smart),
        2 => Some(LoadBrand::Tnt),
        3 => Some(LoadBrand::Globe),
        4 => Some(LoadBrand::Tm),
        _ => None,
    }
}

pub fn load_brand_from_index(index: i32) -> Result<LoadBrand, String> {
    match index {
        0 => Ok(LoadBrand::Smart),
        1 => Ok(LoadBrand::Tnt),
        2 => Ok(LoadBrand::Globe),
        3 => Ok(LoadBrand::Tm),
        _ => Err("Select a valid e-load brand.".to_owned()),
    }
}

pub fn load_brand_label(brand: LoadBrand) -> &'static str {
    match brand {
        LoadBrand::Smart => "Smart",
        LoadBrand::Tnt => "TNT",
        LoadBrand::Globe => "Globe",
        LoadBrand::Tm => "TM",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromoFormValues {
    pub brand_index: i32,
    pub code: SharedString,
    pub description: SharedString,
    pub load_amount: SharedString,
    pub status_index: i32,
}

impl PromoFormValues {
    pub fn from_promo(promo: &Promo) -> Self {
        Self {
            brand_index: load_brand_index(promo.brand),
            code: promo.code.as_str().into(),
            description: promo.description.as_deref().unwrap_or_default().into(),
            load_amount: format_price_editable(promo.load_amount),
            status_index: form_promo_status_index(promo.status),
        }
    }
}

pub fn parse_promo_form(input: &PromoFormValues) -> Result<NewPromo, String> {
    let brand = load_brand_from_index(input.brand_index)?;
    let trimmed_code = input.code.trim();
    if trimmed_code.is_empty() {
        return Err("Promo code is required.".to_owned());
    }

    let load_amount = parse_price_field("Load amount", &input.load_amount)?;
    if load_amount == PriceCents::ZERO {
        return Err("Load amount must be greater than zero.".to_owned());
    }

    let status = match input.status_index {
        0 => PromoStatus::Active,
        1 => PromoStatus::Inactive,
        _ => return Err("Select a valid status.".to_owned()),
    };

    validate_new_promo(NewPromo {
        brand,
        code: trimmed_code.to_owned(),
        description: non_empty_opt(&input.description),
        load_amount,
        status,
    })
    .map_err(|err| err.to_string())
}

pub fn parse_eload_markup_field(label: &str, raw: &str) -> Result<MarkupRate, String> {
    let cleaned = raw.trim().strip_suffix('%').unwrap_or(raw).trim();
    let rate = MarkupRate::try_from(cleaned).map_err(|err| match err {
        DecimalParseErr::Empty => {
            format!("{label}: enter a percentage between 0% and 100%.")
        }
        DecimalParseErr::NotANumber => {
            format!("{label}: enter a valid percentage like 4 or 2.5.")
        }
        DecimalParseErr::TooManyDecimals => {
            format!("{label}: use at most two decimal places.")
        }
        DecimalParseErr::Negative => format!("{label}: percentage cannot be negative."),
        DecimalParseErr::OutOfRange => {
            format!("{label}: percentage must be between 0% and 100%.")
        }
    })?;

    validate_markup(rate).map_err(|err| match err {
        ELoadError::MarkupOutOfRange(_) => {
            format!("{label}: percentage must be between 0% and 100%.")
        }
        other => other.to_string(),
    })
}

pub fn to_eload_promo_row(promo: &Promo, markups: &[NetworkMarkup]) -> ELoadPromoRow {
    let inactive = promo.status == PromoStatus::Inactive;
    let price = checked_brand_load_price(markups, promo.brand, promo.load_amount)
        .map_or_else(|| "—".into(), |p| p.to_string().into());
    ELoadPromoRow {
        code: promo.code.as_str().into(),
        description: promo.description.as_deref().unwrap_or_default().into(),
        brand_label: load_brand_label(promo.brand).into(),
        load_amount: promo.load_amount.to_string().into(),
        price,
        status_text: if inactive { "Inactive" } else { "Active" }.into(),
        status_tone: if inactive {
            BadgeTone::Muted
        } else {
            BadgeTone::Good
        },
        inactive,
    }
}

pub fn format_eload_markup_sample(rate: MarkupRate) -> SharedString {
    let p50 = load_price(rate, PriceCents::from_cents(5_000));
    let p100 = load_price(rate, PriceCents::from_cents(10_000));
    slint::format!("₱50.00 → {p50} · ₱100.00 → {p100}")
}

pub fn evaluate_cash(total: PriceCents, cash_raw: &str) -> CashEvaluation {
    if cash_raw.trim().is_empty() {
        return CashEvaluation::Exact;
    }

    let cash = match parse_price_field("Cash received", cash_raw) {
        Ok(c) => c,
        Err(msg) => return CashEvaluation::Invalid(msg),
    };

    if cash.cents() >= total.cents() {
        CashEvaluation::Change(PriceCents::from_cents(cash.cents() - total.cents()))
    } else {
        CashEvaluation::Short(PriceCents::from_cents(total.cents() - cash.cents()))
    }
}

pub fn parse_promo_phone(phone_raw: &str) -> Result<PhoneNumber, String> {
    PhoneNumber::parse(phone_raw).map_err(|err| err.to_string())
}

pub fn parse_regular_load_form(
    brand_idx: i32,
    phone_raw: &str,
    amount_raw: &str,
) -> Result<(LoadBrand, PhoneNumber, PriceCents), String> {
    let brand = load_brand_from_index(brand_idx)?;
    let recipient = parse_promo_phone(phone_raw)?;
    let amount = parse_price_field("Load amount", amount_raw)?;
    if amount == PriceCents::ZERO {
        return Err("Load amount must be greater than zero.".to_owned());
    }
    Ok((brand, recipient, amount))
}

pub fn format_subtitle(product: &Product) -> SharedString {
    let mut parts: Vec<&str> = Vec::with_capacity(3);
    if let Category::Medicine(drug) = &product.category {
        if let Some(brand) = drug.brand_name.as_deref() {
            parts.push(brand);
        }
        parts.push(drug.strength.as_str());
    }
    if let Some(size) = product.size.as_deref() {
        parts.push(size);
    }
    parts.join(" · ").into()
}

pub fn to_product_row(item: &ProductWithStock, today: NaiveDate) -> ProductRow {
    let (expiry_text, expiry_tone, expired_warning_text) =
        format_inventory_expiry(item, today, true);

    ProductRow {
        name: item.product.name.as_str().into(),
        subtitle: format_subtitle(&item.product),
        category_label: category_label(&item.product.category).into(),
        price: item
            .price
            .map_or_else(|| "—".into(), |p| p.to_string().into()),
        on_hand: slint::format!("{}", item.on_hand),
        expiry_text,
        expiry_tone,
        expired_warning_text,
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

    let (next_expiry_text, next_expiry_tone, expired_warning_text) =
        format_inventory_expiry(item, today, false);
    let inactive = item.product.status == ProductStatus::Inactive;

    SelectedProductDetail {
        has_selection: true,
        name: item.product.name.as_str().into(),
        subtitle: format_subtitle(&item.product),
        category_label: category_label(&item.product.category).into(),
        status_label: if inactive { "Inactive" } else { "Active" }.into(),
        inactive,
        cost: item
            .unit_cost
            .map_or_else(|| "—".into(), |c| c.to_string().into()),
        markup: item.product.markup.to_string().into(),
        price: item
            .price
            .map_or_else(|| "—".into(), |p| p.to_string().into()),
        has_price_override: item.product.price_override.is_some(),
        on_hand: slint::format!("{}", item.on_hand),
        next_expiry_text,
        next_expiry_tone,
        expired_warning_text,
    }
}

pub fn to_batch_rows(
    batches: &[StockBatch],
    next_fefo: Option<BatchId>,
    today: NaiveDate,
    tz: LocalTz,
) -> Vec<BatchRow> {
    batches
        .iter()
        .map(|batch| {
            let depleted = batch.qty_on_hand == 0;
            let is_next_fefo = !depleted && Some(batch.id) == next_fefo;
            let is_expired = !depleted && batch.expiry.is_some_and(|d| d < today);
            let can_discard = is_expired;

            let (tag_text, tag_tone) = if batch.discarded.is_some() {
                ("DISCARDED", BadgeTone::Muted)
            } else if depleted {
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

            let qty_text = match batch.discarded {
                Some(d) => slint::format!("{} / {} discarded", d.qty, batch.qty_received),
                None => slint::format!("{} / {}", batch.qty_on_hand, batch.qty_received),
            };

            BatchRow {
                qty_text,
                unit_cost: slint::format!("{}/unit ({})", batch.unit_cost, batch.total_cost),
                expiry_text,
                received_text: slint::format!("Received {}", tz.date(batch.received_at)),
                tag_text: tag_text.into(),
                tag_tone,
                is_next_fefo,
                depleted,
                can_discard,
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

fn format_inventory_expiry(
    item: &ProductWithStock,
    today: NaiveDate,
    prefix_exp: bool,
) -> (SharedString, BadgeTone, SharedString) {
    let sellable_on_hand = item.on_hand.saturating_sub(item.expired_on_hand);
    if sellable_on_hand > 0 {
        let (text, tone) =
            format_expiry_status(sellable_on_hand, item.next_expiry, today, prefix_exp);
        let warning = if item.expired_on_hand > 0 {
            slint::format!("{} expired", item.expired_on_hand)
        } else {
            SharedString::new()
        };
        (text, tone, warning)
    } else {
        let (text, tone) =
            format_expiry_status(item.on_hand, item.next_expiry, today, prefix_exp);
        (text, tone, SharedString::new())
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SalesDateFilter {
    Today,
    Last7Days,
    All,
}

pub fn sales_date_filter_from_index(index: i32) -> SalesDateFilter {
    match index {
        0 => SalesDateFilter::Today,
        1 => SalesDateFilter::Last7Days,
        _ => SalesDateFilter::All,
    }
}

pub fn format_timestamp(ts: DateTime<Utc>, tz: LocalTz) -> SharedString {
    tz.to_local(ts).format("%Y-%m-%d %H:%M").to_string().into()
}

pub fn format_timestamp_local(ts: DateTime<Utc>) -> SharedString {
    format_timestamp(ts, LocalTz::System)
}

pub fn sale_refund_badge(
    goods_total: PriceCents,
    refunded: PriceCents,
) -> (&'static str, BadgeTone) {
    if refunded == PriceCents::ZERO {
        ("Completed", BadgeTone::Good)
    } else if goods_total > PriceCents::ZERO && refunded >= goods_total {
        ("Refunded", BadgeTone::Neutral)
    } else {
        ("Partial Refund", BadgeTone::Warn)
    }
}

pub fn to_completed_sale_row(summary: &SaleSummary, tz: LocalTz) -> CompletedSaleRow {
    let completed_at = match summary.status {
        SaleStatus::Completed { completed_at } => completed_at,
        _ => summary.created_at,
    };
    let (status_text, status_tone) = sale_refund_badge(summary.goods_total, summary.refunded);

    CompletedSaleRow {
        title: slint::format!("Sale #{}", summary.id),
        completed_at: format_timestamp(completed_at, tz),
        summary: slint::format!(
            "{} · {}",
            pluralize(summary.goods_lines, "item"),
            pluralize(summary.load_lines, "load")
        ),
        total: summary.total.to_string().into(),
        status_text: status_text.into(),
        status_tone,
    }
}

pub fn to_sale_detail_goods_row(
    product: Option<&Product>,
    product_id: ProductId,
    sold_qty: u32,
    unit_price: PriceCents,
    refunded_qty: u32,
) -> SaleDetailGoodsRow {
    SaleDetailGoodsRow {
        name: product.map_or_else(
            || slint::format!("Product #{product_id}"),
            |p| p.name.as_str().into(),
        ),
        subtitle: product.map(format_subtitle).unwrap_or_default(),
        qty_price: slint::format!("{sold_qty} × {unit_price}"),
        line_total: unit_price
            .checked_mul(sold_qty)
            .map_or_else(|| "—".into(), |t| t.to_string().into()),
        refunded_pill: if refunded_qty > 0 {
            slint::format!("Refunded {refunded_qty} of {sold_qty}")
        } else {
            SharedString::new()
        },
    }
}

pub fn to_sale_detail_load_row(
    line: &ELoadLine,
    promos: &HashMap<PromoId, Promo>,
) -> SaleDetailLoadRow {
    let description: SharedString = match line.kind {
        LoadKind::Regular { amount } => slint::format!("Regular {amount}"),
        LoadKind::Promo(promo_id) => match promos.get(&promo_id) {
            Some(promo) => slint::format!("Promo {}", promo.code),
            None => slint::format!("Promo #{promo_id}"),
        },
    };

    let (status_text, status_tone, price, recipient): (&str, BadgeTone, SharedString, SharedString) =
        match &line.status {
            LoadStatus::Pending => (
                "PENDING",
                BadgeTone::Warn,
                line.price.to_string().into(),
                line.recipient.as_str().into(),
            ),
            LoadStatus::Sent { reference, .. } => (
                "SENT",
                BadgeTone::Good,
                line.price.to_string().into(),
                match reference {
                    Some(r) => slint::format!("{} · Ref {r}", line.recipient.as_str()),
                    None => line.recipient.as_str().into(),
                },
            ),
            LoadStatus::Failed { .. } => (
                "FAILED",
                BadgeTone::Muted,
                slint::format!("{} (failed)", PriceCents::ZERO),
                line.recipient.as_str().into(),
            ),
        };

    SaleDetailLoadRow {
        brand_label: load_brand_label(line.brand).into(),
        description,
        recipient,
        price,
        status_text: status_text.into(),
        status_tone,
    }
}

pub fn to_sale_refund_history_row(
    refund: &Refund,
    products: &HashMap<ProductId, Product>,
    tz: LocalTz,
) -> SaleRefundHistoryRow {
    let items = refund
        .lines
        .iter()
        .map(|line| {
            let name = products.get(&line.product_id).map_or_else(
                || format!("Product #{}", line.product_id),
                |p| p.name.clone(),
            );
            format!("{name} × {}", line.qty)
        })
        .collect::<Vec<_>>()
        .join(", ");

    SaleRefundHistoryRow {
        header: slint::format!(
            "Refund #{} · {}",
            refund.id,
            format_timestamp(refund.created_at, tz)
        ),
        amount: try_compute_refund_total(&refund.lines)
            .map_or_else(|| "—".into(), |t| t.to_string().into()),
        items: items.into(),
        reason: refund.reason.as_str().into(),
    }
}

pub fn parse_refund_qty_input(raw: &str, max_remaining: u32) -> Result<u32, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(0);
    }

    let not_whole = || "Refund quantity must be a whole number.".to_owned();
    if !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return Err(not_whole());
    }

    let qty: u32 = trimmed.parse().map_err(|_| not_whole())?;
    if qty > max_remaining {
        return Err(format!(
            "Cannot refund more than {max_remaining} remaining unit(s)."
        ));
    }

    Ok(qty)
}

fn pluralize(count: u32, noun: &str) -> String {
    if count == 1 {
        format!("{count} {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

#[cfg(test)]
mod tests {
    use chrono::{DateTime, TimeZone, Utc};
    use pharmacia_core::money::MarkupRate;
    use pharmacia_core::product::{Drug, ProductId};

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

    fn pct(s: &str) -> MarkupRate {
        MarkupRate::try_from(s).unwrap()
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

        assert_eq!(parse_optional_price_field("Price override", "  "), Ok(None));
        assert_eq!(
            parse_optional_price_field("Price override", "₱4.50"),
            Ok(Some(cents("4.50")))
        );
        assert!(
            parse_optional_price_field("Price override", "-1")
                .unwrap_err()
                .contains("Price override")
        );
    }

    #[test]
    fn markup_editable_and_parser_validate_bounds_and_optional_percent_suffix() {
        assert_eq!(format_markup_editable(pct("30")), "30");
        assert_eq!(format_markup_editable(pct("25.5")), "25.50");
        assert_eq!(format_markup_editable(MarkupRate::ZERO), "0");

        assert_eq!(parse_markup_field(" 30 "), Ok(pct("30")));
        assert_eq!(parse_markup_field("25.5%"), Ok(pct("25.5")));
        assert_eq!(parse_markup_field("0%"), Ok(MarkupRate::ZERO));
        assert_eq!(parse_markup_field("1000"), Ok(pct("1000")));

        assert!(parse_markup_field("").unwrap_err().contains("Markup"));
        assert!(parse_markup_field("-5").unwrap_err().contains("negative"));
        assert!(parse_markup_field("1000.01").unwrap_err().contains("1000"));
        assert!(parse_markup_field("1.234").unwrap_err().contains("decimal"));
        assert!(parse_markup_field("abc").unwrap_err().contains("Markup"));
    }

    #[test]
    fn parse_product_form_handles_medicine_retail_and_category_switch() {
        let med_form = ProductFormValues {
            category_index: 0,
            name: "  Paracetamol ".into(),
            brand: " Biogesic ".into(),
            strength: " 500 mg tab ".into(),
            size: " 10s ".into(),
            markup: "35%".into(),
            price_override: "  ".into(),
            status_index: 0,
        };
        assert_eq!(
            parse_product_form(&med_form).unwrap(),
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
            }
        );

        let unbranded_med = ProductFormValues {
            brand: "  ".into(),
            strength: " 200 mg ".into(),
            ..med_form.clone()
        };
        assert_eq!(
            parse_product_form(&unbranded_med).unwrap(),
            NewProduct {
                name: "Paracetamol".into(),
                size: Some("10s".into()),
                markup: pct("35"),
                price_override: None,
                category: Category::Medicine(Drug {
                    brand_name: None,
                    strength: "200 mg".into(),
                }),
                status: ProductStatus::Active,
            }
        );

        for blank in ["", "   "] {
            let missing_strength = ProductFormValues {
                strength: blank.into(),
                ..med_form.clone()
            };
            assert_eq!(
                parse_product_form(&missing_strength),
                Err("Strength is required.".to_owned())
            );
        }

        // Switching from Medicine -> Food ignores leftover brand/strength text.
        let food_form = ProductFormValues {
            category_index: 2,
            name: "SkyFlakes".into(),
            brand: "Leftover Brand".into(),
            strength: "500 mg".into(),
            size: "".into(),
            markup: "40".into(),
            price_override: "₱10.00".into(),
            status_index: 1,
        };
        assert_eq!(
            parse_product_form(&food_form).unwrap(),
            NewProduct {
                name: "SkyFlakes".into(),
                size: None,
                markup: pct("40"),
                price_override: Some(cents("10.00")),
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
    fn parse_batch_form_validates_qty_total_cost_and_optional_iso_date() {
        assert_eq!(
            parse_batch_form(" 12 ", "₱42.00", " 2027-06-30 ").unwrap(),
            (12, cents("42.00"), Some(d(2027, 6, 30)))
        );
        assert_eq!(
            parse_batch_form("5", "50", "   ").unwrap(),
            (5, cents("50.00"), None)
        );

        assert!(parse_batch_form("0", "10.00", "").is_err());
        assert!(parse_batch_form("abc", "10.00", "").is_err());
        assert!(parse_batch_form("5", "-1", "").is_err());
        assert!(
            parse_batch_form("5", "", "")
                .unwrap_err()
                .contains("Total cost")
        );
        let bad_date = parse_batch_form("5", "10.00", "2026-02-30").unwrap_err();
        assert!(bad_date.contains("YYYY-MM-DD"));
        let slash_date = parse_batch_form("5", "10.00", "12/01/2026").unwrap_err();
        assert!(slash_date.contains("YYYY-MM-DD"));
    }

    #[test]
    fn product_and_detail_formatters_classify_out_of_stock_expired_soon_and_good() {
        let today = d(2026, 11, 27);

        let med = Product {
            id: ProductId::new(1),
            name: "Paracetamol".into(),
            size: Some("10s".into()),
            markup: pct("35"),
            price_override: None,
            category: Category::Medicine(Drug {
                brand_name: Some("Biogesic".into()),
                strength: "500 mg tab".into(),
            }),
            status: ProductStatus::Active,
        };
        assert_eq!(format_subtitle(&med), "Biogesic · 500 mg tab · 10s");

        let form = ProductFormValues::from_product(&med);
        assert_eq!(form.category_index, 0);
        assert_eq!(form.brand, "Biogesic");
        assert_eq!(form.strength, "500 mg tab");
        assert_eq!(form.markup, "35");
        assert_eq!(form.price_override, "");

        let soon = to_product_row(
            &ProductWithStock {
                product: med.clone(),
                unit_cost: Some(cents("3.50")),
                price: Some(cents("5.00")),
                on_hand: 20,
                expired_on_hand: 0,
                next_expiry: Some(d(2026, 12, 27)),
            },
            today,
        );
        assert_eq!(soon.price, "₱5.00");
        assert_eq!(soon.expiry_text, "Exp 2026-12-27");
        assert_eq!(soon.expiry_tone, BadgeTone::Warn);
        assert_eq!(soon.expired_warning_text, "");

        let good = to_product_row(
            &ProductWithStock {
                product: med.clone(),
                unit_cost: Some(cents("3.50")),
                price: Some(cents("5.00")),
                on_hand: 20,
                expired_on_hand: 0,
                next_expiry: Some(d(2026, 12, 28)),
            },
            today,
        );
        assert_eq!(good.expiry_text, "Exp 2026-12-28");
        assert_eq!(good.expiry_tone, BadgeTone::Good);
        assert_eq!(good.expired_warning_text, "");

        let expired_item = ProductWithStock {
            product: Product {
                price_override: Some(cents("4.50")),
                ..med.clone()
            },
            unit_cost: Some(cents("3.50")),
            price: Some(cents("4.50")),
            on_hand: 4,
            expired_on_hand: 4,
            next_expiry: Some(d(2026, 11, 26)),
        };
        let expired = to_product_row(&expired_item, today);
        assert_eq!(expired.expiry_text, "Expired 2026-11-26");
        assert_eq!(expired.expiry_tone, BadgeTone::Danger);
        assert_eq!(expired.expired_warning_text, "");

        let detail = to_selected_detail(Some(&expired_item), today);
        assert!(detail.has_selection);
        assert_eq!(detail.cost, "₱3.50");
        assert_eq!(detail.markup, "35.00%");
        assert_eq!(detail.price, "₱4.50");
        assert!(detail.has_price_override);
        assert_eq!(detail.next_expiry_text, "Expired 2026-11-26");
        assert_eq!(detail.next_expiry_tone, BadgeTone::Danger);
        assert_eq!(detail.expired_warning_text, "");

        // Mixed dated valid + expired shows valid FEFO expiry plus "<N> expired" warning.
        let mixed_dated_item = ProductWithStock {
            product: med.clone(),
            unit_cost: Some(cents("7.00")),
            price: Some(cents("10.00")),
            on_hand: 24,
            expired_on_hand: 4,
            next_expiry: Some(d(2027, 6, 1)),
        };
        let mixed_dated_row = to_product_row(&mixed_dated_item, today);
        assert_eq!(mixed_dated_row.on_hand, "24");
        assert_eq!(mixed_dated_row.expiry_text, "Exp 2027-06-01");
        assert_eq!(mixed_dated_row.expiry_tone, BadgeTone::Good);
        assert_eq!(mixed_dated_row.expired_warning_text, "4 expired");

        let mixed_dated_detail = to_selected_detail(Some(&mixed_dated_item), today);
        assert_eq!(mixed_dated_detail.next_expiry_text, "2027-06-01");
        assert_eq!(mixed_dated_detail.next_expiry_tone, BadgeTone::Good);
        assert_eq!(mixed_dated_detail.expired_warning_text, "4 expired");

        // Mixed undated valid + expired shows "No expiry" plus "<N> expired" warning.
        let mixed_undated_item = ProductWithStock {
            product: med.clone(),
            unit_cost: Some(cents("7.00")),
            price: Some(cents("10.00")),
            on_hand: 14,
            expired_on_hand: 4,
            next_expiry: None,
        };
        let mixed_undated_row = to_product_row(&mixed_undated_item, today);
        assert_eq!(mixed_undated_row.expiry_text, "No expiry");
        assert_eq!(mixed_undated_row.expiry_tone, BadgeTone::Neutral);
        assert_eq!(mixed_undated_row.expired_warning_text, "4 expired");

        let mixed_undated_detail = to_selected_detail(Some(&mixed_undated_item), today);
        assert_eq!(mixed_undated_detail.next_expiry_text, "No expiry");
        assert_eq!(mixed_undated_detail.next_expiry_tone, BadgeTone::Neutral);
        assert_eq!(mixed_undated_detail.expired_warning_text, "4 expired");

        // Unstocked product with no override shows em-dash for unit cost and selling price.
        let unstocked = ProductWithStock {
            product: med,
            unit_cost: None,
            price: None,
            on_hand: 0,
            expired_on_hand: 0,
            next_expiry: None,
        };
        let oos = to_product_row(&unstocked, today);
        assert_eq!(oos.price, "—");
        assert_eq!(oos.expiry_text, "Out of stock");
        assert_eq!(oos.expiry_tone, BadgeTone::Neutral);
        assert_eq!(oos.expired_warning_text, "");

        let oos_detail = to_selected_detail(Some(&unstocked), today);
        assert_eq!(oos_detail.cost, "—");
        assert_eq!(oos_detail.price, "—");
        assert_eq!(oos_detail.markup, "35.00%");
        assert!(!oos_detail.has_price_override);
        assert_eq!(oos_detail.expired_warning_text, "");

        assert!(!to_selected_detail(None, today).has_selection);
    }

    #[test]
    fn batch_rows_mark_next_fefo_expired_and_depleted() {
        use pharmacia_core::stock::BatchDiscard;

        let today = d(2026, 11, 27);
        let batches = vec![
            StockBatch {
                id: BatchId::new(1),
                product_id: ProductId::new(1),
                qty_received: 10,
                qty_on_hand: 4,
                total_cost: cents("70.00"),
                unit_cost: cents("7.00"),
                expiry: Some(d(2026, 10, 1)),
                received_at: ts(2026, 9, 1),
                discarded: None,
            },
            StockBatch {
                id: BatchId::new(2),
                product_id: ProductId::new(1),
                qty_received: 20,
                qty_on_hand: 12,
                total_cost: cents("70.00"),
                unit_cost: cents("3.50"),
                expiry: Some(d(2026, 12, 1)),
                received_at: ts(2026, 11, 10),
                discarded: None,
            },
            StockBatch {
                id: BatchId::new(3),
                product_id: ProductId::new(1),
                qty_received: 15,
                qty_on_hand: 8,
                total_cost: cents("54.00"),
                unit_cost: cents("3.60"),
                expiry: None,
                received_at: ts(2026, 11, 18),
                discarded: None,
            },
            StockBatch {
                id: BatchId::new(4),
                product_id: ProductId::new(1),
                qty_received: 10,
                qty_on_hand: 0,
                total_cost: cents("32.00"),
                unit_cost: cents("3.20"),
                expiry: Some(d(2026, 1, 15)),
                received_at: ts(2025, 12, 2),
                discarded: None,
            },
            StockBatch {
                id: BatchId::new(5),
                product_id: ProductId::new(1),
                qty_received: 10,
                qty_on_hand: 0,
                total_cost: cents("70.00"),
                unit_cost: cents("7.00"),
                expiry: Some(d(2026, 10, 1)),
                received_at: ts(2026, 8, 20),
                discarded: Some(BatchDiscard {
                    qty: 4,
                    discarded_at: ts(2026, 11, 27),
                }),
            },
        ];

        let rows = to_batch_rows(&batches, Some(BatchId::new(2)), today, LocalTz::utc());
        assert_eq!(rows.len(), 5);

        assert_eq!(rows[0].tag_text, "EXPIRED");
        assert_eq!(rows[0].tag_tone, BadgeTone::Danger);
        assert!(!rows[0].is_next_fefo);
        assert!(rows[0].can_discard);

        assert_eq!(rows[1].qty_text, "12 / 20");
        assert_eq!(rows[1].unit_cost, "₱3.50/unit (₱70.00)");
        assert_eq!(rows[1].tag_text, "NEXT FEFO");
        assert_eq!(rows[1].tag_tone, BadgeTone::Good);
        assert!(rows[1].is_next_fefo);
        assert!(!rows[1].can_discard);

        assert_eq!(rows[2].expiry_text, "No expiry");
        assert_eq!(rows[2].tag_text, "");
        assert!(!rows[2].can_discard);

        assert_eq!(rows[3].tag_text, "DEPLETED");
        assert_eq!(rows[3].tag_tone, BadgeTone::Muted);
        assert!(rows[3].depleted);
        assert!(!rows[3].can_discard);

        assert_eq!(rows[4].qty_text, "4 / 10 discarded");
        assert_eq!(rows[4].tag_text, "DISCARDED");
        assert_eq!(rows[4].tag_tone, BadgeTone::Muted);
        assert!(rows[4].depleted);
        assert!(!rows[4].can_discard);
        assert_eq!(rows[4].received_text, "Received 2026-08-20");
    }

    #[test]
    fn pos_product_row_handles_sellable_expired_only_and_unpriced() {
        let today = d(2026, 11, 27);
        let med = Product {
            id: ProductId::new(1),
            name: "Paracetamol".into(),
            size: Some("10s".into()),
            markup: pct("35"),
            price_override: None,
            category: Category::Medicine(Drug {
                brand_name: Some("Biogesic".into()),
                strength: "500 mg tab".into(),
            }),
            status: ProductStatus::Active,
        };

        let sellable = to_pos_product_row(
            &SellableProduct {
                product: med.clone(),
                unit_cost: Some(cents("3.50")),
                price: Some(cents("5.00")),
                sellable_on_hand: 35,
                expired_on_hand: 0,
                next_sellable_expiry: Some(d(2026, 12, 1)),
            },
            today,
        );
        assert_eq!(sellable.price, "₱5.00");
        assert_eq!(sellable.sellable_text, "35");
        assert_eq!(sellable.stock_pill_text, "Exp 2026-12-01");
        assert_eq!(sellable.stock_pill_tone, BadgeTone::Warn);
        assert!(sellable.can_add);

        // Expired-only product keeps fallback price but cannot be added in POS.
        let expired_only = to_pos_product_row(
            &SellableProduct {
                product: med.clone(),
                unit_cost: Some(cents("7.00")),
                price: Some(cents("10.00")),
                sellable_on_hand: 0,
                expired_on_hand: 4,
                next_sellable_expiry: None,
            },
            today,
        );
        assert_eq!(expired_only.price, "₱10.00");
        assert_eq!(expired_only.sellable_text, "0");
        assert_eq!(expired_only.stock_pill_text, "4 expired");
        assert_eq!(expired_only.stock_pill_tone, BadgeTone::Danger);
        assert!(!expired_only.can_add);

        let unstocked = to_pos_product_row(
            &SellableProduct {
                product: med,
                unit_cost: None,
                price: None,
                sellable_on_hand: 0,
                expired_on_hand: 0,
                next_sellable_expiry: None,
            },
            today,
        );
        assert_eq!(unstocked.price, "—");
        assert_eq!(unstocked.stock_pill_text, "Out of stock");
        assert_eq!(unstocked.stock_pill_tone, BadgeTone::Neutral);
        assert!(!unstocked.can_add);
    }

    #[test]
    fn cash_and_eload_parsers_validate_inputs_and_change() {
        assert_eq!(
            evaluate_cash(cents("62.00"), "   "),
            CashEvaluation::Exact
        );
        assert_eq!(
            evaluate_cash(cents("62.00"), "₱100"),
            CashEvaluation::Change(cents("38.00"))
        );
        assert_eq!(
            evaluate_cash(cents("62.00"), "62.00"),
            CashEvaluation::Change(PriceCents::ZERO)
        );
        assert_eq!(
            evaluate_cash(cents("62.00"), "50"),
            CashEvaluation::Short(cents("12.00"))
        );
        assert!(matches!(
            evaluate_cash(cents("62.00"), "abc"),
            CashEvaluation::Invalid(_)
        ));

        assert_eq!(load_brand_from_index(0), Ok(LoadBrand::Smart));
        assert_eq!(load_brand_from_index(1), Ok(LoadBrand::Tnt));
        assert_eq!(load_brand_from_index(2), Ok(LoadBrand::Globe));
        assert_eq!(load_brand_from_index(3), Ok(LoadBrand::Tm));
        assert!(load_brand_from_index(9).is_err());

        assert_eq!(load_brand_label(LoadBrand::Smart), "Smart");
        assert_eq!(load_brand_label(LoadBrand::Tnt), "TNT");
        assert_eq!(load_brand_label(LoadBrand::Globe), "Globe");
        assert_eq!(load_brand_label(LoadBrand::Tm), "TM");

        assert_eq!(
            parse_promo_phone("+63918 123 4567").unwrap().as_str(),
            "09181234567"
        );
        assert!(parse_promo_phone("12345").is_err());

        assert_eq!(
            parse_regular_load_form(1, "09181234567", "₱50").unwrap(),
            (
                LoadBrand::Tnt,
                PhoneNumber::parse("09181234567").unwrap(),
                cents("50.00")
            )
        );
        assert!(parse_regular_load_form(0, "09181234567", "0").is_err());
        assert!(parse_regular_load_form(0, "bad-phone", "50").is_err());
    }

    #[test]
    fn promo_form_roundtrip_validation_and_row_formatting() {
        use pharmacia_core::eload::Network;

        assert_eq!(load_brand_index(LoadBrand::Smart), 0);
        assert_eq!(load_brand_index(LoadBrand::Tnt), 1);
        assert_eq!(load_brand_index(LoadBrand::Globe), 2);
        assert_eq!(load_brand_index(LoadBrand::Tm), 3);

        assert_eq!(filter_load_brand_from_index(0), None);
        assert_eq!(filter_load_brand_from_index(1), Some(LoadBrand::Smart));
        assert_eq!(filter_load_brand_from_index(2), Some(LoadBrand::Tnt));
        assert_eq!(filter_load_brand_from_index(3), Some(LoadBrand::Globe));
        assert_eq!(filter_load_brand_from_index(4), Some(LoadBrand::Tm));

        let promo = Promo {
            id: PromoId::new(12),
            brand: LoadBrand::Tnt,
            code: "SURFSAYA20".into(),
            description: Some("200MB + unli calls".into()),
            load_amount: cents("20.00"),
            status: PromoStatus::Active,
        };
        let form = PromoFormValues::from_promo(&promo);
        assert_eq!(form.brand_index, 1);
        assert_eq!(form.code, "SURFSAYA20");
        assert_eq!(form.description, "200MB + unli calls");
        assert_eq!(form.load_amount, "20.00");
        assert_eq!(form.status_index, 0);

        let parsed = parse_promo_form(&PromoFormValues {
            code: "  SURFSAYA20 ".into(),
            description: "  200MB + unli calls ".into(),
            load_amount: "₱20.00".into(),
            ..form.clone()
        })
        .unwrap();
        assert_eq!(
            parsed,
            NewPromo {
                brand: LoadBrand::Tnt,
                code: "SURFSAYA20".into(),
                description: Some("200MB + unli calls".into()),
                load_amount: cents("20.00"),
                status: PromoStatus::Active,
            }
        );

        let no_desc = parse_promo_form(&PromoFormValues {
            description: "   ".into(),
            status_index: 1,
            ..form.clone()
        })
        .unwrap();
        assert_eq!(no_desc.description, None);
        assert_eq!(no_desc.load_amount, cents("20.00"));
        assert_eq!(no_desc.status, PromoStatus::Inactive);

        assert_eq!(
            parse_promo_form(&PromoFormValues {
                code: "   ".into(),
                ..form.clone()
            }),
            Err("Promo code is required.".to_owned())
        );
        assert_eq!(
            parse_promo_form(&PromoFormValues {
                load_amount: "0".into(),
                ..form
            }),
            Err("Load amount must be greater than zero.".to_owned())
        );

        let markups = [NetworkMarkup {
            network: Network::Smart,
            markup: pct("4"),
        }];
        let active_row = to_eload_promo_row(&promo, &markups);
        assert_eq!(active_row.brand_label, "TNT");
        assert_eq!(active_row.load_amount, "₱20.00");
        assert_eq!(active_row.price, "₱21.00");
        assert_eq!(active_row.status_text, "Active");
        assert_eq!(active_row.status_tone, BadgeTone::Good);
        assert!(!active_row.inactive);

        let no_markup_row = to_eload_promo_row(&promo, &[]);
        assert_eq!(no_markup_row.price, "₱20.00");

        let overflow_row = to_eload_promo_row(
            &Promo {
                load_amount: PriceCents::from_cents(u32::MAX),
                ..promo.clone()
            },
            &markups,
        );
        assert_eq!(overflow_row.price, "—");

        let inactive_row = to_eload_promo_row(
            &Promo {
                description: None,
                status: PromoStatus::Inactive,
                ..promo
            },
            &markups,
        );
        assert_eq!(inactive_row.description, "");
        assert_eq!(inactive_row.status_text, "Inactive");
        assert_eq!(inactive_row.status_tone, BadgeTone::Muted);
        assert!(inactive_row.inactive);
    }

    #[test]
    fn eload_markup_parser_and_sample_formatter() {
        assert_eq!(parse_eload_markup_field("Smart & TNT markup", "0"), Ok(MarkupRate::ZERO));
        assert_eq!(parse_eload_markup_field("Smart & TNT markup", " 4% "), Ok(pct("4")));
        assert_eq!(parse_eload_markup_field("Globe & TM markup", "2.5"), Ok(pct("2.5")));
        assert_eq!(parse_eload_markup_field("Globe & TM markup", "100%"), Ok(pct("100")));

        assert_eq!(
            parse_eload_markup_field("Smart & TNT markup", "100.01"),
            Err("Smart & TNT markup: percentage must be between 0% and 100%.".to_owned())
        );
        assert_eq!(
            parse_eload_markup_field("Smart & TNT markup", "1500"),
            Err("Smart & TNT markup: percentage must be between 0% and 100%.".to_owned())
        );
        assert_eq!(
            parse_eload_markup_field("Globe & TM markup", "-1"),
            Err("Globe & TM markup: percentage cannot be negative.".to_owned())
        );
        assert_eq!(
            parse_eload_markup_field("Globe & TM markup", "  "),
            Err("Globe & TM markup: enter a percentage between 0% and 100%.".to_owned())
        );
        assert_eq!(
            parse_eload_markup_field("Globe & TM markup", "abc"),
            Err("Globe & TM markup: enter a valid percentage like 4 or 2.5.".to_owned())
        );

        assert_eq!(
            format_eload_markup_sample(MarkupRate::ZERO),
            "₱50.00 → ₱50.00 · ₱100.00 → ₱100.00"
        );
        assert_eq!(
            format_eload_markup_sample(pct("2")),
            "₱50.00 → ₱51.00 · ₱100.00 → ₱102.00"
        );
    }
}

#[cfg(test)]
mod sales_tests {
    use chrono::TimeZone;
    use pharmacia_core::eload::PromoId;
    use pharmacia_core::money::MarkupRate;
    use pharmacia_core::refund::{RefundId, RefundLine};
    use pharmacia_core::sale::{ELoadLineId, LoadKind, SaleId};

    use super::*;

    fn cents(s: &str) -> PriceCents {
        PriceCents::try_from(s).unwrap()
    }

    fn ts(day: u32, hour: u32, min: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, day, hour, min, 0).unwrap()
    }

    fn product(id: i64, name: &str) -> Product {
        Product {
            id: ProductId::new(id),
            name: name.into(),
            category: Category::Medicine(Drug {
                brand_name: Some("Biogesic".into()),
                strength: "500 mg".into(),
            }),
            size: Some("10s".into()),
            markup: MarkupRate::try_from("25").unwrap(),
            price_override: None,
            status: ProductStatus::Active,
        }
    }

    fn summary(goods: &str, total: &str, refunded: &str, goods_lines: u32, load_lines: u32) -> SaleSummary {
        SaleSummary {
            id: SaleId::new(14),
            created_at: ts(3, 10, 0),
            status: SaleStatus::Completed {
                completed_at: ts(3, 10, 42),
            },
            goods_total: cents(goods),
            total: cents(total),
            refunded: cents(refunded),
            goods_lines,
            load_lines,
            pending_loads: 0,
        }
    }

    #[test]
    fn sale_refund_badge_marks_mixed_goods_and_eload_sale_refunded_when_all_goods_returned() {
        assert_eq!(
            sale_refund_badge(cents("10.00"), cents("10.00")),
            ("Refunded", BadgeTone::Neutral)
        );
        assert_eq!(
            sale_refund_badge(cents("10.00"), cents("5.00")),
            ("Partial Refund", BadgeTone::Warn)
        );
        assert_eq!(
            sale_refund_badge(PriceCents::ZERO, PriceCents::ZERO),
            ("Completed", BadgeTone::Good)
        );
        assert_eq!(
            sale_refund_badge(cents("10.00"), PriceCents::ZERO),
            ("Completed", BadgeTone::Good)
        );

        assert_eq!(sales_date_filter_from_index(0), SalesDateFilter::Today);
        assert_eq!(sales_date_filter_from_index(1), SalesDateFilter::Last7Days);
        assert_eq!(sales_date_filter_from_index(2), SalesDateFilter::All);
        assert_eq!(sales_date_filter_from_index(99), SalesDateFilter::All);

        // Mixed sale: goods 10.00 fully refunded, 52.00 sent load keeps total at 62.00
        let row = to_completed_sale_row(&summary("10.00", "62.00", "10.00", 1, 1), LocalTz::utc());
        assert_eq!(row.title.as_str(), "Sale #14");
        assert_eq!(row.completed_at.as_str(), "2026-12-03 10:42");
        assert_eq!(row.summary.as_str(), "1 item · 1 load");
        assert_eq!(row.total.as_str(), "₱62.00");
        assert_eq!(row.status_text.as_str(), "Refunded");
        assert_eq!(row.status_tone, BadgeTone::Neutral);

        let plural = to_completed_sale_row(&summary("30.00", "81.00", "0.00", 2, 2), LocalTz::utc());
        assert_eq!(plural.summary.as_str(), "2 items · 2 loads");
        assert_eq!(plural.status_text.as_str(), "Completed");
    }

    #[test]
    fn parse_refund_qty_input_accepts_zero_to_remaining_and_rejects_non_digits_or_excess() {
        assert_eq!(parse_refund_qty_input("", 3), Ok(0));
        assert_eq!(parse_refund_qty_input("  ", 3), Ok(0));
        assert_eq!(parse_refund_qty_input("0", 3), Ok(0));
        assert_eq!(parse_refund_qty_input(" 3 ", 3), Ok(3));

        for bad in ["abc", "-1", "1.5", "99999999999"] {
            assert_eq!(
                parse_refund_qty_input(bad, 3),
                Err("Refund quantity must be a whole number.".to_owned()),
                "input {bad}"
            );
        }

        assert_eq!(
            parse_refund_qty_input("4", 3),
            Err("Cannot refund more than 3 remaining unit(s).".to_owned())
        );
    }

    #[test]
    fn detail_goods_load_and_refund_history_rows_format_counts_totals_and_fallbacks() {
        let para = product(1, "Paracetamol");

        let known = to_sale_detail_goods_row(Some(&para), ProductId::new(1), 5, cents("5.00"), 0);
        assert_eq!(known.name.as_str(), "Paracetamol");
        assert_eq!(known.subtitle.as_str(), "Biogesic · 500 mg · 10s");
        assert_eq!(known.qty_price.as_str(), "5 × ₱5.00");
        assert_eq!(known.line_total.as_str(), "₱25.00");
        assert_eq!(known.refunded_pill.as_str(), "");

        let missing = to_sale_detail_goods_row(None, ProductId::new(9), 5, cents("5.00"), 2);
        assert_eq!(missing.name.as_str(), "Product #9");
        assert_eq!(missing.subtitle.as_str(), "");
        assert_eq!(missing.refunded_pill.as_str(), "Refunded 2 of 5");

        let mut promos: HashMap<PromoId, Promo> = HashMap::new();
        promos.insert(
            PromoId::new(7),
            Promo {
                id: PromoId::new(7),
                brand: LoadBrand::Smart,
                code: "GIGA50".into(),
                description: None,
                load_amount: cents("50.00"),
                status: PromoStatus::Active,
            },
        );
        let phone = PhoneNumber::parse("09181234567").unwrap();

        let sent_promo = to_sale_detail_load_row(
            &ELoadLine {
                id: ELoadLineId::FIRST,
                brand: LoadBrand::Smart,
                kind: LoadKind::Promo(PromoId::new(7)),
                recipient: phone.clone(),
                price: cents("53.00"),
                status: LoadStatus::Sent {
                    at: ts(3, 10, 30),
                    reference: Some("REF1".into()),
                },
            },
            &promos,
        );
        assert_eq!(sent_promo.brand_label.as_str(), "Smart");
        assert_eq!(sent_promo.description.as_str(), "Promo GIGA50");
        assert_eq!(sent_promo.recipient.as_str(), "09181234567 · Ref REF1");
        assert_eq!(sent_promo.price.as_str(), "₱53.00");
        assert_eq!(sent_promo.status_text.as_str(), "SENT");
        assert_eq!(sent_promo.status_tone, BadgeTone::Good);

        let sent_regular = to_sale_detail_load_row(
            &ELoadLine {
                id: ELoadLineId::FIRST,
                brand: LoadBrand::Globe,
                kind: LoadKind::Regular {
                    amount: cents("50.00"),
                },
                recipient: phone.clone(),
                price: cents("52.00"),
                status: LoadStatus::Sent {
                    at: ts(3, 10, 30),
                    reference: None,
                },
            },
            &promos,
        );
        assert_eq!(sent_regular.description.as_str(), "Regular ₱50.00");
        assert_eq!(sent_regular.recipient.as_str(), "09181234567");

        let failed = to_sale_detail_load_row(
            &ELoadLine {
                id: ELoadLineId::FIRST,
                brand: LoadBrand::Tnt,
                kind: LoadKind::Promo(PromoId::new(99)),
                recipient: phone,
                price: cents("22.00"),
                status: LoadStatus::Failed { at: ts(3, 10, 31) },
            },
            &promos,
        );
        assert_eq!(failed.description.as_str(), "Promo #99");
        assert_eq!(failed.price.as_str(), "₱0.00 (failed)");
        assert_eq!(failed.status_text.as_str(), "FAILED");
        assert_eq!(failed.status_tone, BadgeTone::Muted);

        let mut products: HashMap<ProductId, Product> = HashMap::new();
        products.insert(ProductId::new(1), para);
        products.insert(ProductId::new(2), product(2, "SkyFlakes"));
        let history = to_sale_refund_history_row(
            &Refund {
                id: RefundId::new(3),
                sale_id: SaleId::new(14),
                created_at: ts(3, 11, 20),
                reason: "Bought wrong strength".into(),
                lines: vec![
                    RefundLine {
                        product_id: ProductId::new(1),
                        qty: 2,
                        unit_price: cents("5.00"),
                    },
                    RefundLine {
                        product_id: ProductId::new(2),
                        qty: 1,
                        unit_price: cents("10.00"),
                    },
                ],
            },
            &products,
            LocalTz::utc(),
        );
        assert_eq!(history.header.as_str(), "Refund #3 · 2026-12-03 11:20");
        assert_eq!(history.amount.as_str(), "₱20.00");
        assert_eq!(history.items.as_str(), "Paracetamol × 2, SkyFlakes × 1");
        assert_eq!(history.reason.as_str(), "Bought wrong strength");
    }

    #[test]
    fn timestamps_and_batch_received_dates_convert_to_local_tz() {
        let tz = LocalTz::fixed_east_opt(8 * 3600).unwrap();
        let late_utc = Utc.with_ymd_and_hms(2026, 12, 11, 23, 30, 0).unwrap();

        assert_eq!(format_timestamp(late_utc, tz).as_str(), "2026-12-12 07:30");
        assert_eq!(
            format_timestamp_local(late_utc).as_str(),
            late_utc
                .with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        );

        let sale_row = to_completed_sale_row(
            &SaleSummary {
                id: SaleId::new(14),
                created_at: late_utc,
                status: SaleStatus::Completed {
                    completed_at: late_utc,
                },
                goods_total: cents("10.00"),
                total: cents("10.00"),
                refunded: PriceCents::ZERO,
                goods_lines: 1,
                load_lines: 0,
                pending_loads: 0,
            },
            tz,
        );
        assert_eq!(sale_row.completed_at.as_str(), "2026-12-12 07:30");

        let refund_row = to_sale_refund_history_row(
            &Refund {
                id: RefundId::new(3),
                sale_id: SaleId::new(14),
                created_at: late_utc,
                reason: "Wrong item".into(),
                lines: vec![RefundLine {
                    product_id: ProductId::new(1),
                    qty: 1,
                    unit_price: cents("10.00"),
                }],
            },
            &HashMap::new(),
            tz,
        );
        assert_eq!(refund_row.header.as_str(), "Refund #3 · 2026-12-12 07:30");

        let batch_rows = to_batch_rows(
            &[StockBatch {
                id: BatchId::new(1),
                product_id: ProductId::new(1),
                qty_received: 5,
                qty_on_hand: 5,
                total_cost: cents("25.00"),
                unit_cost: cents("5.00"),
                expiry: None,
                received_at: late_utc,
                discarded: None,
            }],
            None,
            NaiveDate::from_ymd_opt(2026, 12, 12).unwrap(),
            tz,
        );
        assert_eq!(batch_rows[0].received_text.as_str(), "Received 2026-12-12");
    }
}
