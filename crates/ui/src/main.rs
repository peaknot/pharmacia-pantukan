use std::cell::RefCell;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;

use chrono::Utc;
use pharmacia_core::db;
use pharmacia_ui::eload::ELoadController;
use pharmacia_ui::inventory::InventoryController;
use pharmacia_ui::pos::PosController;
use pharmacia_ui::sales::SalesController;
use pharmacia_ui::{MainWindow, app, demo};
use slint::ComponentHandle;

#[derive(Debug, Clone, PartialEq, Eq)]
enum DbTarget {
    File(PathBuf),
    InMemory,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CliOptions {
    db: DbTarget,
    seed_demo: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CliAction {
    Run(CliOptions),
    Help,
}

fn main() -> ExitCode {
    let env_db = std::env::var_os("PHARMACIA_DB")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);

    let action = match parse_args(std::env::args_os().skip(1), env_db) {
        Ok(action) => action,
        Err(msg) => {
            eprintln!("error: {msg}");
            eprintln!("{}", help_text());
            return ExitCode::FAILURE;
        }
    };

    let opts = match action {
        CliAction::Help => {
            println!("{}", help_text());
            return ExitCode::SUCCESS;
        }
        CliAction::Run(opts) => opts,
    };

    if let Err(err) = run(opts) {
        eprintln!("error: {err}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

fn run(opts: CliOptions) -> Result<(), String> {
    let mut conn = match &opts.db {
        DbTarget::InMemory => db::open_in_memory().map_err(|e| e.to_string())?,
        DbTarget::File(path) => db::open(path).map_err(|e| e.to_string())?,
    };

    if opts.seed_demo {
        demo::seed_demo_if_empty(&mut conn, Utc::now()).map_err(|e| e.to_string())?;
    }

    let shared = Rc::new(RefCell::new(conn));
    let pos_controller = PosController::new(shared.clone()).map_err(|e| e.to_string())?;
    let sales_controller = SalesController::new(shared.clone()).map_err(|e| e.to_string())?;
    let inventory_controller =
        InventoryController::with_shared_conn(shared.clone(), Utc::now).map_err(|e| e.to_string())?;
    let eload_controller = ELoadController::new(shared).map_err(|e| e.to_string())?;
    let ui = MainWindow::new().map_err(|e| e.to_string())?;

    app::bind(
        &ui,
        pos_controller,
        sales_controller,
        inventory_controller,
        eload_controller,
    );

    ui.run().map_err(|e| e.to_string())
}

fn help_text() -> &'static str {
    "Usage: pharmacia-pantukan [--db <path> | --in-memory] [--seed-demo] [--help]"
}

fn parse_args<I, S>(args: I, env_db: Option<PathBuf>) -> Result<CliAction, String>
where
    I: IntoIterator<Item = S>,
    S: Into<OsString>,
{
    let mut db_path: Option<PathBuf> = None;
    let mut in_memory = false;
    let mut seed_demo = false;

    let mut iter = args.into_iter().map(Into::into);
    while let Some(arg) = iter.next() {
        let Some(s) = arg.to_str() else {
            return Err("command-line arguments must be valid UTF-8".to_owned());
        };

        match s {
            "-h" | "--help" => return Ok(CliAction::Help),
            "--in-memory" => in_memory = true,
            "--seed-demo" => seed_demo = true,
            "--db" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "--db requires a file path".to_owned())?;
                if value.is_empty() {
                    return Err("--db requires a non-empty file path".to_owned());
                }
                db_path = Some(PathBuf::from(value));
            }
            _ if s.starts_with("--db=") => {
                let value = &s["--db=".len()..];
                if value.is_empty() {
                    return Err("--db requires a non-empty file path".to_owned());
                }
                db_path = Some(PathBuf::from(value));
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }

    if in_memory && db_path.is_some() {
        return Err("cannot combine --db and --in-memory".to_owned());
    }

    let db = if in_memory {
        DbTarget::InMemory
    } else {
        DbTarget::File(
            db_path
                .or(env_db)
                .unwrap_or_else(|| PathBuf::from("pharmacia.db")),
        )
    };

    Ok(CliAction::Run(CliOptions { db, seed_demo }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_args_resolves_default_env_flag_and_in_memory() {
        let empty: [&str; 0] = [];
        assert_eq!(
            parse_args(empty, None),
            Ok(CliAction::Run(CliOptions {
                db: DbTarget::File(PathBuf::from("pharmacia.db")),
                seed_demo: false,
            }))
        );

        assert_eq!(
            parse_args(empty, Some(PathBuf::from("env.db"))),
            Ok(CliAction::Run(CliOptions {
                db: DbTarget::File(PathBuf::from("env.db")),
                seed_demo: false,
            }))
        );

        assert_eq!(
            parse_args(["--db", "custom.db"], Some(PathBuf::from("env.db"))),
            Ok(CliAction::Run(CliOptions {
                db: DbTarget::File(PathBuf::from("custom.db")),
                seed_demo: false,
            }))
        );

        assert_eq!(
            parse_args(["--db=inline.db", "--seed-demo"], None),
            Ok(CliAction::Run(CliOptions {
                db: DbTarget::File(PathBuf::from("inline.db")),
                seed_demo: true,
            }))
        );

        assert_eq!(
            parse_args(
                ["--in-memory", "--seed-demo"],
                Some(PathBuf::from("env.db"))
            ),
            Ok(CliAction::Run(CliOptions {
                db: DbTarget::InMemory,
                seed_demo: true,
            }))
        );

        assert_eq!(parse_args(["--help"], None), Ok(CliAction::Help));
    }

    #[test]
    fn parse_args_rejects_invalid_combinations_and_missing_values() {
        assert!(parse_args(["--db"], None).is_err());
        assert!(parse_args(["--db="], None).is_err());
        assert!(parse_args(["--db", "a.db", "--in-memory"], None).is_err());
        assert!(parse_args(["--unknown"], None).is_err());
    }
}
