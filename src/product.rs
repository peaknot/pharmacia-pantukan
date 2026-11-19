pub mod category;
pub mod drug;
pub mod price_cent;

pub use category::Category;
use chrono::{DateTime, Utc};
pub use drug::Drug;
pub use price_cent::PriceCents;

pub enum ProductStatus {
    Active,
    Inactive,
}

pub struct Product {
    // delegate auto increment to sqlite
    // there are only handful of items anyway
    id: i32,
    price: price_cent::PriceCents,
    on_hand: i32,
    expiry: Option<chrono::DateTime<Utc>>,
    category: Category,
    status: ProductStatus,
}
impl Product {
    pub fn builder() -> ProductBuilder {
        ProductBuilder::new()
    }
}
pub struct ProductBuilder {
    id: i32,
    price: PriceCents,
    on_hand: i32,
    expiry: Option<DateTime<Utc>>,
    category: Category,
    status: ProductStatus,
}
impl ProductBuilder {
    fn new() -> Self {
        Self {
            id: 0,
            price: PriceCents::ZERO,
            on_hand: 0,
            expiry: None,
            category: Category::Msc,
            status: ProductStatus::Inactive,
        }
    }
    pub fn id(mut self, id: i32) -> Self {
        self.id = id;
        self
    }
    pub fn price(mut self, price: PriceCents) -> Self {
        self.price = price;
        self
    }
    pub fn on_hand(mut self, on_hand: i32) -> Self {
        self.on_hand = on_hand;
        self
    }
    pub fn expiry(mut self, expiry: DateTime<Utc>) -> Self {
        self.expiry = Some(expiry);
        self
    }
    pub fn category(mut self, category: Category) -> Self {
        self.category = category;
        self
    }
    pub fn status(mut self, status: ProductStatus) -> Self {
        self.status = status;
        self
    }
    pub fn build(self) -> Product {
        Product {
            id: self.id,
            price: self.price,
            on_hand: self.on_hand,
            expiry: self.expiry,
            category: self.category,
            status: self.status,
        }
    }
}
