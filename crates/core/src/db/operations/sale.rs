pub mod checkout;
pub mod read;
pub mod write;

use thiserror::Error;

use crate::db::DbError;
use crate::logic::sale::SaleError;
use crate::logic::stock::StockError;
use crate::model::{ProductId, PromoId, SaleId};

pub use checkout::complete_sale;
pub use read::{get_sale, list_sales};
pub use write::{
    add_goods, add_load, cancel_sale, create_sale, pause_sale, remove_goods, remove_load,
    resolve_load, resume_sale, set_goods_qty,
};

#[derive(Debug, Error)]
pub enum SaleOpError {
    #[error(transparent)]
    Db(#[from] DbError),
    #[error(transparent)]
    Sale(#[from] SaleError),
    #[error(transparent)]
    Stock(#[from] StockError),
    #[error("sale {} not found", .0.0)]
    SaleNotFound(SaleId),
    #[error("product {} not found", .0.0)]
    ProductNotFound(ProductId),
    #[error("product {} is inactive", .0.0)]
    ProductInactive(ProductId),
    #[error("product {} has no stock cost yet", .0.0)]
    ProductUnpriced(ProductId),
    #[error("promo {} not found", .0.0)]
    PromoNotFound(PromoId),
    #[error("promo {} is inactive", .0.0)]
    PromoInactive(PromoId),
    #[error("promo {} brand does not match line brand", .0.0)]
    PromoBrandMismatch(PromoId),
    #[error("regular load amount must be greater than zero")]
    InvalidLoadAmount,
}

impl From<rusqlite::Error> for SaleOpError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Db(DbError::Sqlite(err))
    }
}
