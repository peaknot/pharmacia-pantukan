slint::include_modules!();

use std::cell::RefCell;
use std::rc::Rc;

use rusqlite::Connection;

pub type SharedConn = Rc<RefCell<Connection>>;

pub mod app;
pub mod demo;
pub mod eload;
pub mod format;
pub mod inventory;
pub mod lock;
pub mod logging;
pub mod paths;
pub mod pos;
pub mod sales;
pub mod settings;
pub mod time;
