use std::fmt;

use chrono::NaiveDate;

use super::money::{MarkupRate, PriceCents};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ProductId(i64);

impl ProductId {
    pub const fn new(id: i64) -> Self {
        Self(id)
    }

    pub const fn get(self) -> i64 {
        self.0
    }
}

impl fmt::Display for ProductId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProductStatus {
    Active,
    Inactive,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drug {
    pub brand_name: Option<String>,
    pub strength: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Category {
    Medicine(Drug),
    Cosmetics,
    Food,
    Beverage,
    Misc,
}

// NOTE: could be expressed as bitflags
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CategoryKind {
    Medicine,
    Cosmetics,
    Food,
    Beverage,
    Misc,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewProduct {
    // Generic name for Category::Medicine. product name for all other categories.
    pub name: String,
    pub size: Option<String>,
    pub markup: MarkupRate,
    pub price_override: Option<PriceCents>,
    pub category: Category,
    pub status: ProductStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Product {
    pub id: ProductId,
    // Generic name for Category::Medicine. product name for all other categories.
    pub name: String,
    pub size: Option<String>,
    pub markup: MarkupRate,
    pub price_override: Option<PriceCents>,
    pub category: Category,
    pub status: ProductStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductWithStock {
    pub product: Product,
    pub unit_cost: Option<PriceCents>,
    pub price: Option<PriceCents>,
    pub on_hand: u32,
    pub expired_on_hand: u32,
    pub next_expiry: Option<NaiveDate>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SellableProduct {
    pub product: Product,
    pub unit_cost: Option<PriceCents>,
    pub price: Option<PriceCents>,
    pub sellable_on_hand: u32,
    pub expired_on_hand: u32,
    pub next_sellable_expiry: Option<NaiveDate>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExpiryFilter {
    // Earliest in-stock batch expired strictly before `as_of` (`next_expiry < as_of`).
    Expired { as_of: NaiveDate },
    // Earliest in-stock batch expires on or before `cutoff` (`next_expiry <= cutoff`).
    // Includes already-expired in-stock products.
    ExpiringBy { cutoff: NaiveDate },
    // Earliest in-stock batch expires within `from..=to` (inclusive).
    Between { from: NaiveDate, to: NaiveDate },
    // No `next_expiry` (out of stock or only undated batches on hand).
    NoExpiry,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProductSortBy {
    #[default]
    Name,
    Price,
    Stock,
    NextExpiry,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SortDir {
    #[default]
    Asc,
    Desc,
}
impl AsRef<str> for SortDir {
    fn as_ref(&self) -> &str {
        match self {
            Self::Asc => "s.created_at ASC, s.id ASC",
            Self::Desc => "s.created_at DESC, s.id DESC",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductFilter {
    pub query: Option<String>,
    pub category: Option<CategoryKind>,
    pub status: Option<ProductStatus>,
    pub min_price: Option<PriceCents>,
    pub max_price: Option<PriceCents>,
    pub min_stock: Option<u32>,
    pub max_stock: Option<u32>,
    pub expiry: Option<ExpiryFilter>,
    pub sort_by: ProductSortBy,
    pub sort_dir: SortDir,
}

impl Default for ProductFilter {
    fn default() -> Self {
        Self {
            query: None,
            category: None,
            status: Some(ProductStatus::Active),
            min_price: None,
            max_price: None,
            min_stock: None,
            max_stock: None,
            expiry: None,
            sort_by: ProductSortBy::default(),
            sort_dir: SortDir::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn product_filter_defaults_to_active_and_name_asc() {
        let filter = ProductFilter::default();

        assert_eq!(filter.query, None);
        assert_eq!(filter.category, None);
        assert_eq!(filter.status, Some(ProductStatus::Active));
        assert_eq!(filter.min_price, None);
        assert_eq!(filter.max_price, None);
        assert_eq!(filter.min_stock, None);
        assert_eq!(filter.max_stock, None);
        assert_eq!(filter.expiry, None);
        assert_eq!(filter.sort_by, ProductSortBy::Name);
        assert_eq!(filter.sort_dir, SortDir::Asc);
    }
}
