use chrono::{DateTime, Utc};

use crate::product::Product;

pub struct Transaction {
    id: i32,
    created_at: DateTime<Utc>,
    order: Order,
    status: TransactionStatus,
}
struct Order {
    orders: Vec<Line>,
}

struct Line {
    product: Product,
    qty: i32,
}

pub enum TransactionStatus {
    New,
    OnGoing,
    Paused,
    Completed { completed_at: DateTime<Utc> },
    Cancelled { cancelled_at: DateTime<Utc> },
}
