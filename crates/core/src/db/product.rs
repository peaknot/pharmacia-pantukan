mod read;
mod write;

use thiserror::Error;

use crate::db::DbError;
use crate::product::{ProductError, ProductId};

pub use read::{get_product, list_products, list_sellable_products};
pub use write::{create_product, update_product};

#[derive(Debug, Error)]
pub enum ProductOpError {
    #[error(transparent)]
    Db(#[from] DbError),
    #[error(transparent)]
    Product(#[from] ProductError),
    #[error("product {0} not found")]
    ProductNotFound(ProductId),
    #[error("computed selling price overflows maximum price")]
    PriceOverflow,
}

impl From<rusqlite::Error> for ProductOpError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Db(DbError::Sqlite(err))
    }
}
