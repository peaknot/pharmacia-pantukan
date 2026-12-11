mod text;

pub mod db;
pub mod eload;
pub mod money;
pub mod product;
pub mod refund;
pub mod sale;
pub mod stock;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SortDir {
    #[default]
    Asc,
    Desc,
}
