use std::fs;
use std::path::PathBuf;

use pharmacia_ui::startup::{DbTarget, SeedMode, StartupError, StartupOptions, run_app};

#[test]
fn run_app_logs_lifecycle_and_returns_fatal_error_on_invalid_db_path() {
    let root = std::env::temp_dir().join(format!(
        "pharmacia-startup-pipeline-test-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let db_as_dir = root.join("not_a_sqlite_file");
    let logs_dir = root.join("logs");
    fs::create_dir_all(&db_as_dir).expect("create directory occupying db path");

    let opts = StartupOptions {
        db: DbTarget::File(db_as_dir.clone()),
        settings: root.join("pharmacia.conf"),
        logs_dir: Some(logs_dir.clone()),
        seed: SeedMode::None,
    };

    let result = run_app(opts);
    match result {
        Err(StartupError::Fatal(msg)) => {
            assert!(!msg.is_empty(), "expected non-empty fatal error message");
        }
        other => panic!("expected Err(StartupError::Fatal(_)), got {other:?}"),
    }

    let log_files: Vec<PathBuf> = fs::read_dir(&logs_dir)
        .expect("logs directory created by run_app")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().and_then(|ext| ext.to_str()) == Some("log"))
        .collect();
    assert_eq!(log_files.len(), 1, "expected one daily log file");

    let log_text = fs::read_to_string(&log_files[0]).expect("read daily log file");
    let starting_pos = log_text
        .find("app starting")
        .expect("expected 'app starting' in log");
    let fatal_pos = log_text
        .find("fatal application error")
        .expect("expected 'fatal application error' in log");
    let exiting_pos = log_text
        .find("app exiting")
        .expect("expected 'app exiting' in log");
    assert!(
        starting_pos < fatal_pos && fatal_pos < exiting_pos,
        "expected lifecycle log order starting -> fatal -> exiting, got:\n{log_text}"
    );
    assert!(
        log_text.contains("exit_code=1"),
        "expected exit_code=1 in shutdown log:\n{log_text}"
    );

    let _ = fs::remove_dir_all(&root);
}
