use std::fmt;

use chrono::NaiveDate;
use thiserror::Error;

use crate::SortDir;
use crate::money::{MarkupRate, PriceCents};
use crate::text;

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

impl Category {
    pub const fn kind(&self) -> CategoryKind {
        match self {
            Self::Medicine(_) => CategoryKind::Medicine,
            Self::Cosmetics => CategoryKind::Cosmetics,
            Self::Food => CategoryKind::Food,
            Self::Beverage => CategoryKind::Beverage,
            Self::Misc => CategoryKind::Misc,
        }
    }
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

#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum ProductError {
    #[error("product name cannot be blank")]
    BlankName,
    #[error("product size cannot be blank")]
    BlankSize,
    #[error("medicine brand name cannot be blank")]
    BlankBrandName,
    #[error("medicine strength cannot be blank")]
    BlankStrength,
}

pub fn validate_new_product(mut product: NewProduct) -> Result<NewProduct, ProductError> {
    product.name = text::trim_required(product.name, ProductError::BlankName)?;
    product.size = text::trim_optional(product.size, ProductError::BlankSize)?;
    product.category = validate_category(product.category)?;

    Ok(product)
}

pub fn validate_product(product: Product) -> Result<Product, ProductError> {
    let valid = validate_new_product(NewProduct {
        name: product.name,
        size: product.size,
        markup: product.markup,
        price_override: product.price_override,
        category: product.category,
        status: product.status,
    })?;

    Ok(Product {
        id: product.id,
        name: valid.name,
        size: valid.size,
        markup: valid.markup,
        price_override: valid.price_override,
        category: valid.category,
        status: valid.status,
    })
}

fn validate_category(category: Category) -> Result<Category, ProductError> {
    match category {
        Category::Medicine(drug) => Ok(Category::Medicine(Drug {
            brand_name: text::trim_optional(drug.brand_name, ProductError::BlankBrandName)?,
            strength: text::trim_required(drug.strength, ProductError::BlankStrength)?,
        })),
        other => Ok(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn medicine(brand: Option<&str>, strength: &str) -> Category {
        Category::Medicine(Drug {
            brand_name: brand.map(Into::into),
            strength: strength.into(),
        })
    }

    fn new_product(name: &str, size: Option<&str>, category: Category) -> NewProduct {
        NewProduct {
            name: name.into(),
            size: size.map(Into::into),
            markup: MarkupRate::try_from("30").unwrap(),
            price_override: Some(PriceCents::from_cents(300)),
            category,
            status: ProductStatus::Active,
        }
    }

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

    #[test]
    fn validate_new_product_trims_medicine_and_retail_fields() {
        let got = validate_new_product(new_product(
            "  Paracetamol ",
            Some(" 10s  "),
            medicine(Some(" Biogesic "), "\t500 mg "),
        ))
        .unwrap();

        assert_eq!(got.name, "Paracetamol");
        assert_eq!(got.size.as_deref(), Some("10s"));
        assert_eq!(got.category, medicine(Some("Biogesic"), "500 mg"));
        assert_eq!(got.markup, MarkupRate::try_from("30").unwrap());
        assert_eq!(got.price_override, Some(PriceCents::from_cents(300)));

        let food = validate_new_product(new_product(" SkyFlakes ", None, Category::Food)).unwrap();
        assert_eq!(food.name, "SkyFlakes");
        assert_eq!(food.category, Category::Food);
    }

    #[test]
    fn validate_new_product_allows_unbranded_medicine_and_no_size() {
        let input = NewProduct {
            price_override: None,
            ..new_product("Ibuprofen", None, medicine(None, "200 mg"))
        };
        assert_eq!(validate_new_product(input.clone()), Ok(input));
    }

    #[test]
    fn validate_new_product_rejects_blank_fields() {
        for blank in ["", " \t\n "] {
            assert_eq!(
                validate_new_product(new_product(blank, None, Category::Misc)),
                Err(ProductError::BlankName)
            );
            assert_eq!(
                validate_new_product(new_product("X", Some(blank), Category::Misc)),
                Err(ProductError::BlankSize)
            );
            assert_eq!(
                validate_new_product(new_product("X", None, medicine(Some(blank), "500 mg"))),
                Err(ProductError::BlankBrandName)
            );
            assert_eq!(
                validate_new_product(new_product("X", None, medicine(None, blank))),
                Err(ProductError::BlankStrength)
            );
        }
    }

    #[test]
    fn validate_product_preserves_id_status_and_rejects_blanks() {
        let product = Product {
            id: ProductId::new(42),
            name: " Cotton Bandage ".into(),
            size: None,
            markup: MarkupRate::try_from("50").unwrap(),
            price_override: None,
            category: Category::Misc,
            status: ProductStatus::Inactive,
        };

        let got = validate_product(product.clone()).unwrap();
        assert_eq!(got.id, ProductId::new(42));
        assert_eq!(got.status, ProductStatus::Inactive);
        assert_eq!(got.name, "Cotton Bandage");
        assert_eq!(got.markup, MarkupRate::try_from("50").unwrap());
        assert_eq!(got.price_override, None);

        let with_override = Product {
            price_override: Some(PriceCents::from_cents(3500)),
            ..product.clone()
        };
        assert_eq!(
            validate_product(with_override).unwrap().price_override,
            Some(PriceCents::from_cents(3500))
        );

        let blank_name = Product {
            name: "  ".into(),
            ..product.clone()
        };
        assert_eq!(validate_product(blank_name), Err(ProductError::BlankName));

        for blank in [" ", ""] {
            let blank_strength = Product {
                category: medicine(None, blank),
                ..product.clone()
            };
            assert_eq!(
                validate_product(blank_strength),
                Err(ProductError::BlankStrength)
            );
        }
    }

    #[test]
    fn category_kind_maps_all_variants() {
        let drug = Drug {
            brand_name: Some("Biogesic".into()),
            strength: "500 mg".into(),
        };
        assert_eq!(Category::Medicine(drug).kind(), CategoryKind::Medicine);
        assert_eq!(Category::Cosmetics.kind(), CategoryKind::Cosmetics);
        assert_eq!(Category::Food.kind(), CategoryKind::Food);
        assert_eq!(Category::Beverage.kind(), CategoryKind::Beverage);
        assert_eq!(Category::Misc.kind(), CategoryKind::Misc);
    }
}
