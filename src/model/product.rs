use super::money::PriceCents;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ProductId(pub i64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProductStatus {
    Active,
    Inactive,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drug {
    pub generic_name: String,
    pub brand_name: Option<String>,
    pub strength: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Category {
    Medicine(Drug),
    Cosmetics,
    Food,
    Beverage,
    Misc,
}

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
    pub name: String,
    pub size: Option<String>,
    pub cost: PriceCents,
    pub price: PriceCents,
    pub category: Category,
    pub status: ProductStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Product {
    pub id: ProductId,
    pub name: String,
    pub size: Option<String>,
    pub cost: PriceCents,
    pub price: PriceCents,
    pub category: Category,
    pub status: ProductStatus,
}
