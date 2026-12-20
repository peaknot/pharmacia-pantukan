use std::cell::RefCell;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, FixedOffset, Utc};
use pharmacia_core::db::{DEFAULT_DAILY_BACKUP_KEEP, default_backups_dir, ensure_daily_backup, open};
use pharmacia_ui::BadgeTone;
use pharmacia_ui::SharedConn;
use pharmacia_ui::demo::seed_demo_if_empty_with_clock;
use pharmacia_ui::lock::{InstanceLock, LockError};
use pharmacia_ui::pos::PosController;
use pharmacia_ui::sales::SalesController;
use pharmacia_ui::time::Clock;
use tracing_subscriber::fmt::MakeWriter;

const SENTINEL_MODE: &str = "PHARMACIA_CRASH_CHILD_MODE";
const SENTINEL_DB: &str = "PHARMACIA_CRASH_DB";
const CHILD_READY: &str = "PHARMACIA_CHILD_READY";

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "pharmacia-crash-recovery-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp test dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[derive(Clone, Default)]
struct BufWriter(Arc<Mutex<Vec<u8>>>);

struct BufGuard(Arc<Mutex<Vec<u8>>>);

impl io::Write for BufGuard {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for BufWriter {
    type Writer = BufGuard;

    fn make_writer(&'a self) -> Self::Writer {
        BufGuard(Arc::clone(&self.0))
    }
}

fn capture_logs<F: FnOnce()>(f: F) -> String {
    let buf = BufWriter::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(buf.clone())
        .with_ansi(false)
        .without_time()
        .with_max_level(tracing::Level::TRACE)
        .finish();

    tracing::subscriber::with_default(subscriber, f);
    let bytes = buf.0.lock().unwrap().clone();
    String::from_utf8(bytes).unwrap()
}

fn fixed_clock_pht() -> Clock {
    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-20T10:00:00Z")
            .unwrap()
            .to_utc()
    }
    Clock::with_offset(now, FixedOffset::east_opt(8 * 3600).unwrap())
}

fn spawn_and_wait_ready(mode: &str, db_path: &Path) -> Child {
    let exe = std::env::current_exe().expect("locate current test executable");
    let mut child = Command::new(exe)
        .args(["--exact", "crash_child_entrypoint", "--nocapture"])
        .env(SENTINEL_MODE, mode)
        .env(SENTINEL_DB, db_path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn crash child process");

    let stdout = child.stdout.take().expect("capture child stdout");
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    let mut saw_ready = false;

    loop {
        line.clear();
        let n = reader.read_line(&mut line).expect("read child stdout");
        if n == 0 {
            break;
        }
        if line.trim() == CHILD_READY {
            saw_ready = true;
            break;
        }
    }

    if !saw_ready {
        let mut stderr_text = String::new();
        if let Some(mut stderr) = child.stderr.take() {
            let _ = stderr.read_to_string(&mut stderr_text);
        }
        let status = child.wait().ok();
        panic!("crash child failed before READY (status={status:?}): {stderr_text}");
    }

    child
}

fn run_crash_child(mode: &str, db_path: &Path) {
    let clock = fixed_clock_pht();
    let _lock = InstanceLock::acquire_for_db(db_path).expect("child acquire lock");
    let mut conn = open(db_path).expect("child open db");
    seed_demo_if_empty_with_clock(&mut conn, clock).expect("child seed demo");

    let shared: SharedConn = Rc::new(RefCell::new(conn));
    let mut pos = PosController::with_local_clock(shared.clone(), clock).expect("child pos");

    let para_idx = pos
        .snapshot()
        .products
        .iter()
        .position(|p| p.name == "Paracetamol")
        .expect("Paracetamol exists in demo catalog");

    match mode {
        "sent" => {
            pos.add_product_row(para_idx).expect("add Paracetamol #1");
            pos.increment_goods_row(0).expect("increment Paracetamol #2");
            pos.add_regular_load("09171234567", "50")
                .expect("add regular load");
            pos.resolve_load_sent(0, "SMS-991")
                .expect("mark load sent");

            let backups_dir = default_backups_dir(db_path);
            fs::create_dir_all(&backups_dir).expect("create backups dir");
            let stale_tmp = backups_dir.join(format!(
                ".pharmacia-daily-{}.db.tmp.{}.0",
                clock.today(),
                std::process::id()
            ));
            fs::write(&stale_tmp, b"interrupted vacuum").expect("write stale backup tmp");
        }
        "pending" => {
            pos.add_product_row(para_idx).expect("add Paracetamol #1");
            pos.add_regular_load("09181234567", "50")
                .expect("add pending regular load");
        }
        other => panic!("unknown crash child mode: {other}"),
    }

    let mut out = io::stdout();
    writeln!(out, "{CHILD_READY}").expect("write READY sentinel");
    out.flush().expect("flush READY sentinel");

    loop {
        std::thread::park();
    }
}

#[test]
fn crash_child_entrypoint() {
    let Ok(mode) = std::env::var(SENTINEL_MODE) else {
        return;
    };
    let db_path = PathBuf::from(std::env::var_os(SENTINEL_DB).expect("PHARMACIA_CRASH_DB set"));
    run_crash_child(&mode, &db_path);
}

#[test]
fn sigkill_mid_sale_recovers_sent_load_releases_lock_and_cleans_stale_backup_tmp() {
    let temp = TempDirGuard::new("sent");
    let db_path = temp.path().join("pharmacia.db");
    let backups_dir = default_backups_dir(&db_path);
    let clock = fixed_clock_pht();

    let mut child = spawn_and_wait_ready("sent", &db_path);
    let child_pid = child.id();
    let stale_tmp = backups_dir.join(format!(
        ".pharmacia-daily-{}.db.tmp.{child_pid}.0",
        clock.today()
    ));

    assert!(stale_tmp.exists(), "expected stale backup tmp file to exist");
    assert!(
        matches!(
            InstanceLock::acquire_for_db(&db_path),
            Err(LockError::AlreadyRunning { .. })
        ),
        "expected AlreadyRunning while child holds lock"
    );

    child.kill().expect("kill child abruptly");
    let _ = child.wait();

    let _lock = InstanceLock::acquire_for_db(&db_path).expect("reacquire lock after SIGKILL");

    let logs = capture_logs(|| {
        let conn = open(&db_path).expect("reopen db after SIGKILL");
        ensure_daily_backup(&conn, &backups_dir, clock.today(), DEFAULT_DAILY_BACKUP_KEEP)
            .expect("ensure daily backup");

        assert!(
            !stale_tmp.exists(),
            "stale backup tmp should be cleaned up on reopen"
        );
        assert!(
            backups_dir
                .join(format!("pharmacia-daily-{}.db", clock.today()))
                .exists(),
            "expected daily backup snapshot to exist"
        );

        let shared: SharedConn = Rc::new(RefCell::new(conn));
        let mut pos = PosController::with_local_clock(shared.clone(), clock).expect("reopen pos");
        let mut sales =
            SalesController::with_local_clock(shared.clone(), clock).expect("reopen sales");

        let (banner, tone) = pos
            .take_startup_banner()
            .expect("expected recovery banner for sent e-load");
        assert_eq!(tone, BadgeTone::Warn);
        assert!(banner.contains("Sale #1"), "unexpected banner: {banner}");
        assert!(
            banner.contains("sent e-load — collect payment and complete sale"),
            "unexpected banner: {banner}"
        );
        assert_eq!(pos.take_startup_banner(), None);

        let snap = pos.snapshot();
        assert_eq!(snap.sale_label.as_str(), "Sale #1");
        assert_eq!(snap.goods.len(), 1);
        assert_eq!(snap.goods[0].qty_text.as_str(), "2");
        assert_eq!(snap.loads.len(), 1);
        assert_eq!(snap.loads[0].status_text.as_str(), "SENT · SMS-991");
        assert!(!snap.can_cancel);
        assert!(snap.can_complete);
        assert_eq!(snap.total_text.as_str(), "₱62.00");

        let para_before = snap
            .products
            .iter()
            .find(|p| p.name == "Paracetamol")
            .expect("Paracetamol row")
            .sellable_text
            .clone();
        assert_eq!(para_before.as_str(), "35");

        pos.complete_current_sale()
            .expect("complete recovered sale");

        let after_snap = pos.snapshot();
        assert!(!after_snap.has_active_sale);
        let para_after = after_snap
            .products
            .iter()
            .find(|p| p.name == "Paracetamol")
            .expect("Paracetamol row")
            .sellable_text
            .clone();
        assert_eq!(para_after.as_str(), "33");

        sales.refresh().expect("refresh sales");
        let sales_snap = sales.snapshot();
        assert_eq!(sales_snap.sales.len(), 1);
        assert_eq!(sales_snap.detail_goods.len(), 1);
        assert_eq!(sales_snap.detail_loads.len(), 1);
    });

    assert!(
        logs.contains("recovered unfinished ongoing sale"),
        "expected recovery log event, got:\n{logs}"
    );
    assert!(
        logs.contains("sent_loads=1"),
        "expected sent_loads=1 in log, got:\n{logs}"
    );
    assert!(
        !logs.contains("09171234567"),
        "raw phone number leaked in logs:\n{logs}"
    );
}

#[test]
fn sigkill_mid_sale_with_pending_load_blocks_checkout_until_resolved() {
    let temp = TempDirGuard::new("pending");
    let db_path = temp.path().join("pharmacia.db");
    let clock = fixed_clock_pht();

    let mut child = spawn_and_wait_ready("pending", &db_path);
    assert!(
        matches!(
            InstanceLock::acquire_for_db(&db_path),
            Err(LockError::AlreadyRunning { .. })
        ),
        "expected AlreadyRunning while child holds lock"
    );

    child.kill().expect("kill child abruptly");
    let _ = child.wait();

    let _lock = InstanceLock::acquire_for_db(&db_path).expect("reacquire lock after SIGKILL");

    let logs = capture_logs(|| {
        let conn = open(&db_path).expect("reopen db after SIGKILL");
        let shared: SharedConn = Rc::new(RefCell::new(conn));
        let mut pos = PosController::with_local_clock(shared.clone(), clock).expect("reopen pos");
        let mut sales =
            SalesController::with_local_clock(shared.clone(), clock).expect("reopen sales");

        let (banner, tone) = pos
            .take_startup_banner()
            .expect("expected recovery banner for pending e-load");
        assert_eq!(tone, BadgeTone::Warn);
        assert!(banner.contains("Sale #1"), "unexpected banner: {banner}");
        assert!(
            banner.contains("pending e-load — check loader phone SMS before resending"),
            "unexpected banner: {banner}"
        );

        let snap = pos.snapshot();
        assert!(!snap.can_complete);
        assert!(snap.can_cancel);
        assert!(pos.complete_current_sale().is_err());

        pos.resolve_load_failed(0).expect("mark pending load failed");
        let resolved = pos.snapshot();
        assert!(resolved.can_complete);
        assert_eq!(resolved.total_text.as_str(), "₱5.00");

        pos.complete_current_sale()
            .expect("complete sale after resolving load");

        let after_snap = pos.snapshot();
        let para_after = after_snap
            .products
            .iter()
            .find(|p| p.name == "Paracetamol")
            .expect("Paracetamol row")
            .sellable_text
            .clone();
        assert_eq!(para_after.as_str(), "34");

        sales.refresh().expect("refresh sales");
        assert_eq!(sales.snapshot().sales.len(), 1);
    });

    assert!(
        logs.contains("recovered unfinished ongoing sale"),
        "expected recovery log event, got:\n{logs}"
    );
    assert!(
        logs.contains("pending_loads=1"),
        "expected pending_loads=1 in log, got:\n{logs}"
    );
    assert!(
        !logs.contains("09181234567"),
        "raw phone number leaked in logs:\n{logs}"
    );
}
