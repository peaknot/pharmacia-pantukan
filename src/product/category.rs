use super::Drug;

pub enum Category {
    Medicine(Drug),
    Cosmetics(Details),
    Food(Details),
    Beverage(Details),
    ELoad {
        number: i32,
        amount: i32,
        provider: NetworkProvider,
    },
    Msc,
}
pub(super) struct Details {
    name: String,
    size: i32,
}
pub enum NetworkProvider {
    Smart,
    Globe,
}
