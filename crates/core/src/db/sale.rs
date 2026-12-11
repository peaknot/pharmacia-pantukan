mod checkout;
mod read;
mod write;

use thiserror::Error;

use crate::db::DbError;
use crate::eload::PromoId;
use crate::product::ProductId;
use crate::sale::{SaleError, SaleId};
use crate::stock::StockError;

pub(super) use read::load_sale;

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
    #[error("sale {0} not found")]
    SaleNotFound(SaleId),
    #[error("product {0} not found")]
    ProductNotFound(ProductId),
    #[error("product {0} is inactive")]
    ProductInactive(ProductId),
    #[error("product {0} has no stock cost yet")]
    ProductUnpriced(ProductId),
    #[error("promo {0} not found")]
    PromoNotFound(PromoId),
    #[error("promo {0} is inactive")]
    PromoInactive(PromoId),
    #[error("promo {0} brand does not match line brand")]
    PromoBrandMismatch(PromoId),
    #[error("regular load amount must be greater than zero")]
    InvalidLoadAmount,
}

impl From<rusqlite::Error> for SaleOpError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Db(DbError::Sqlite(err))
    }
}
