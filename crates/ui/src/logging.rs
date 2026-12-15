use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, IsTerminal};
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, Once};

use chrono::{NaiveDate, SecondsFormat};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::fmt::time::FormatTime;
use tracing_subscriber::layer::SubscriberExt;

use crate::time::Clock;

pub const DEFAULT_DAILY_LOG_KEEP: usize = 30;
pub const DEFAULT_LOG_FILTER: &str = "info,pharmacia_core=info,pharmacia_ui=info";

#[derive(Debug, Clone)]
pub struct LogConfig {
    pub logs_dir: Option<PathBuf>,
    pub filter_override: Option<String>,
    pub clock: Clock,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogInitOutcome {
    pub active_logs_dir: Option<PathBuf>,
    pub warning: Option<String>,
}

pub fn resolve_filter_directive<F>(get_env: F) -> Option<String>
where
    F: Fn(&str) -> Option<String>,
{
    ["PHARMACIA_LOG", "RUST_LOG"]
        .into_iter()
        .find_map(|key| get_env(key).map(|v| v.trim().to_owned()).filter(|v| !v.is_empty()))
}

pub fn resolve_filter_from_env() -> Option<String> {
    resolve_filter_directive(|k| std::env::var(k).ok())
}

fn build_env_filter(filter_override: Option<&str>) -> (EnvFilter, Option<String>) {
    let Some(raw) = filter_override.map(str::trim).filter(|s| !s.is_empty()) else {
        return (EnvFilter::new(DEFAULT_LOG_FILTER), None);
    };

    match EnvFilter::try_new(raw) {
        Ok(filter) => (filter, None),
        Err(err) => (
            EnvFilter::new(DEFAULT_LOG_FILTER),
            Some(format!(
                "Invalid log filter '{raw}': {err}; using default '{DEFAULT_LOG_FILTER}'"
            )),
        ),
    }
}

#[derive(Debug, Clone, Copy)]
pub struct LocalRfc3339Timer {
    clock: Clock,
}

impl LocalRfc3339Timer {
    pub const fn new(clock: Clock) -> Self {
        Self { clock }
    }
}

impl FormatTime for LocalRfc3339Timer {
    fn format_time(&self, w: &mut Writer<'_>) -> fmt::Result {
        let local = self.clock.tz().to_local(self.clock.now_utc());
        w.write_str(&local.to_rfc3339_opts(SecondsFormat::Millis, false))
    }
}

pub fn daily_log_filename(date: NaiveDate) -> String {
    format!("pharmacia-{date}.log")
}

pub fn daily_log_path(logs_dir: &Path, date: NaiveDate) -> PathBuf {
    logs_dir.join(daily_log_filename(date))
}

fn open_daily_log_file(logs_dir: &Path, date: NaiveDate) -> io::Result<File> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(daily_log_path(logs_dir, date))
}

struct DailyLogInner {
    logs_dir: PathBuf,
    clock: Clock,
    keep: usize,
    current_date: NaiveDate,
    file: File,
}

#[derive(Clone)]
pub struct DailyLogWriter {
    inner: Arc<Mutex<DailyLogInner>>,
}

impl DailyLogWriter {
    pub fn open(logs_dir: PathBuf, clock: Clock, keep: usize) -> io::Result<Self> {
        fs::create_dir_all(&logs_dir)?;
        let today = clock.today();
        let file = open_daily_log_file(&logs_dir, today)?;
        prune_old_daily_logs(&logs_dir, keep);
        Ok(Self {
            inner: Arc::new(Mutex::new(DailyLogInner {
                logs_dir,
                clock,
                keep,
                current_date: today,
                file,
            })),
        })
    }
}

pub struct DailyLogGuard<'a> {
    guard: MutexGuard<'a, DailyLogInner>,
}

impl io::Write for DailyLogGuard<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let today = self.guard.clock.today();
        if today != self.guard.current_date {
            let next_file = open_daily_log_file(&self.guard.logs_dir, today)?;
            let _ = self.guard.file.flush();
            self.guard.file = next_file;
            self.guard.current_date = today;
            prune_old_daily_logs(&self.guard.logs_dir, self.guard.keep);
        }

        self.guard.file.write_all(buf)?;
        self.guard.file.flush()?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.guard.file.flush()
    }
}

impl<'a> MakeWriter<'a> for DailyLogWriter {
    type Writer = DailyLogGuard<'a>;

    fn make_writer(&'a self) -> Self::Writer {
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        DailyLogGuard { guard }
    }
}

struct DailyLogEntry {
    date: NaiveDate,
    path: PathBuf,
}

fn parse_daily_log_date(name: &str) -> Option<NaiveDate> {
    let date_str = name
        .strip_prefix("pharmacia-")
        .and_then(|rest| rest.strip_suffix(".log"))?;
    if date_str.len() != 10 {
        return None;
    }
    NaiveDate::parse_from_str(date_str, "%Y-%m-%d").ok()
}

fn prune_old_daily_logs(logs_dir: &Path, keep: usize) {
    let Ok(entries) = fs::read_dir(logs_dir) else {
        return;
    };

    let mut daily_files: Vec<DailyLogEntry> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if let Some(date) = parse_daily_log_date(name) {
            daily_files.push(DailyLogEntry { date, path });
        }
    }

    daily_files.sort_by(|a, b| a.date.cmp(&b.date).then_with(|| a.path.cmp(&b.path)));
    if daily_files.len() > keep {
        let remove_count = daily_files.len() - keep;
        for old in daily_files.into_iter().take(remove_count) {
            let _ = fs::remove_file(&old.path);
        }
    }
}

fn build_subscriber(
    cfg: LogConfig,
    keep: usize,
    enable_stderr: bool,
) -> (
    impl tracing::Subscriber + Send + Sync,
    LogInitOutcome,
    Option<String>,
) {
    let (env_filter, filter_warning) = build_env_filter(cfg.filter_override.as_deref());
    let timer = LocalRfc3339Timer::new(cfg.clock);

    let stderr_layer = enable_stderr.then(|| {
        tracing_subscriber::fmt::layer()
            .with_timer(timer)
            .with_ansi(std::io::stderr().is_terminal())
            .with_writer(std::io::stderr)
    });

    let (file_layer, active_logs_dir, dir_warning) = match cfg.logs_dir {
        Some(dir) => match DailyLogWriter::open(dir.clone(), cfg.clock, keep) {
            Ok(writer) => {
                let layer = tracing_subscriber::fmt::layer()
                    .with_timer(timer)
                    .with_ansi(false)
                    .with_writer(writer);
                (Some(layer), Some(dir), None)
            }
            Err(err) => (
                None,
                None,
                Some(format!(
                    "Could not open logs folder {}: {err}",
                    dir.display()
                )),
            ),
        },
        None => (None, None, None),
    };

    let subscriber = tracing_subscriber::registry()
        .with(env_filter)
        .with(stderr_layer)
        .with(file_layer);

    let outcome = LogInitOutcome {
        active_logs_dir,
        warning: dir_warning,
    };
    (subscriber, outcome, filter_warning)
}

pub fn init(cfg: LogConfig) -> LogInitOutcome {
    let (subscriber, outcome, filter_warning) =
        build_subscriber(cfg, DEFAULT_DAILY_LOG_KEEP, true);
    let _ = tracing::subscriber::set_global_default(subscriber);

    if let Some(warning) = filter_warning {
        tracing::warn!(%warning, "log filter configuration warning");
    }
    if let Some(warning) = outcome.warning.as_deref() {
        tracing::warn!(warning, "file logging disabled, using stderr only");
    }

    outcome
}

pub fn log_panic(info: &PanicHookInfo<'_>) {
    let thread = std::thread::current()
        .name()
        .unwrap_or("<unnamed>")
        .to_owned();
    let location = info
        .location()
        .map_or_else(|| "<unknown>".to_owned(), |l| format!("{}:{}:{}", l.file(), l.line(), l.column()));
    let message = if let Some(s) = info.payload().downcast_ref::<&'static str>() {
        (*s).to_owned()
    } else if let Some(s) = info.payload().downcast_ref::<String>() {
        s.clone()
    } else {
        "non-string panic payload".to_owned()
    };
    let backtrace = std::backtrace::Backtrace::force_capture().to_string();

    tracing::error!(
        target: "pharmacia::panic",
        thread = thread.as_str(),
        location = location.as_str(),
        message = message.as_str(),
        backtrace = backtrace.as_str(),
        "unhandled application panic",
    );
}

pub fn install_panic_hook() {
    static HOOK_INSTALLED: Once = Once::new();
    HOOK_INSTALLED.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            log_panic(info);
            prev(info);
        }));
    });
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};

    use chrono::{DateTime, TimeZone, Utc};

    use super::*;
    use crate::time::LocalTz;

    // Serialize `with_default` tests so concurrent `Dispatch::new` calls do not race
    // on `tracing_core`'s global callsite interest cache.
    static LOG_TEST_LOCK: Mutex<()> = Mutex::new(());

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(tag: &str) -> Self {
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "pharmacia-ui-log-test-{}-{}-{n}",
                tag,
                std::process::id()
            ));
            fs::create_dir_all(&dir).expect("create temp test dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn rotates_at_local_midnight_within_same_utc_day() {
        static NOW_MS: AtomicI64 = AtomicI64::new(0);
        fn fake_now() -> DateTime<Utc> {
            DateTime::from_timestamp_millis(NOW_MS.load(Ordering::Relaxed)).unwrap()
        }

        let _lock = LOG_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let dir = TempDirGuard::new("rotate-midnight");

        // 2026-12-14 23:59:10.123 +08:00 == 2026-12-14 15:59:10.123 UTC
        let t1 = Utc
            .with_ymd_and_hms(2026, 12, 14, 15, 59, 10)
            .unwrap()
            + chrono::TimeDelta::milliseconds(123);
        // 2026-12-15 00:01:05.456 +08:00 == 2026-12-14 16:01:05.456 UTC (still Dec 14 UTC!)
        let t2 = Utc
            .with_ymd_and_hms(2026, 12, 14, 16, 1, 5)
            .unwrap()
            + chrono::TimeDelta::milliseconds(456);
        NOW_MS.store(t1.timestamp_millis(), Ordering::Relaxed);

        let clock = Clock::with_tz(fake_now, LocalTz::fixed_east_opt(8 * 3600).unwrap());
        let (subscriber, outcome, filter_warning) = build_subscriber(
            LogConfig {
                logs_dir: Some(dir.path().to_path_buf()),
                filter_override: None,
                clock,
            },
            DEFAULT_DAILY_LOG_KEEP,
            false,
        );
        assert!(filter_warning.is_none());
        assert_eq!(outcome.active_logs_dir, Some(dir.path().to_path_buf()));
        assert!(outcome.warning.is_none());

        tracing::subscriber::with_default(subscriber, || {
            tracing::info!("late evening sale");
            NOW_MS.store(t2.timestamp_millis(), Ordering::Relaxed);
            tracing::info!("after midnight sale");
        });

        let day1 = fs::read_to_string(dir.path().join("pharmacia-2026-12-14.log")).unwrap();
        let day2 = fs::read_to_string(dir.path().join("pharmacia-2026-12-15.log")).unwrap();

        assert!(day1.contains("2026-12-14T23:59:10.123+08:00"));
        assert!(day1.contains("late evening sale"));
        assert!(!day1.contains("after midnight sale"));

        assert!(day2.contains("2026-12-15T00:01:05.456+08:00"));
        assert!(day2.contains("after midnight sale"));
        assert!(!day2.contains("late evening sale"));
    }

    #[test]
    fn prunes_oldest_daily_logs_beyond_30_and_preserves_unrelated_files() {
        static NOW_MS: AtomicI64 = AtomicI64::new(0);
        fn fake_now() -> DateTime<Utc> {
            DateTime::from_timestamp_millis(NOW_MS.load(Ordering::Relaxed)).unwrap()
        }

        let _lock = LOG_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let dir = TempDirGuard::new("prune-30");

        let start = NaiveDate::from_ymd_opt(2026, 11, 1).unwrap();
        for offset in 0..33 {
            let date = start + chrono::Days::new(offset);
            fs::write(daily_log_path(dir.path(), date), b"old log\n").unwrap();
        }
        fs::write(dir.path().join("notes.txt"), b"keep").unwrap();
        fs::write(dir.path().join("other.log"), b"keep").unwrap();
        fs::write(dir.path().join("pharmacia-custom.log"), b"keep").unwrap();

        let dec_4 = Utc.with_ymd_and_hms(2026, 12, 4, 10, 0, 0).unwrap();
        let dec_5 = Utc.with_ymd_and_hms(2026, 12, 5, 10, 0, 0).unwrap();
        NOW_MS.store(dec_4.timestamp_millis(), Ordering::Relaxed);

        let clock = Clock::with_tz(fake_now, LocalTz::fixed_east_opt(8 * 3600).unwrap());
        let (subscriber, _, _) = build_subscriber(
            LogConfig {
                logs_dir: Some(dir.path().to_path_buf()),
                filter_override: None,
                clock,
            },
            DEFAULT_DAILY_LOG_KEEP,
            false,
        );

        tracing::subscriber::with_default(subscriber, || {
            tracing::info!("day 34");
            NOW_MS.store(dec_5.timestamp_millis(), Ordering::Relaxed);
            tracing::info!("day 35");
        });

        for offset in 0..5 {
            let pruned = start + chrono::Days::new(offset);
            assert!(
                !daily_log_path(dir.path(), pruned).exists(),
                "expected {pruned} to be pruned"
            );
        }

        let kept_start = NaiveDate::from_ymd_opt(2026, 11, 6).unwrap();
        for offset in 0..30 {
            let kept = kept_start + chrono::Days::new(offset);
            assert!(
                daily_log_path(dir.path(), kept).exists(),
                "expected {kept} to be kept"
            );
        }

        assert!(dir.path().join("notes.txt").exists());
        assert!(dir.path().join("other.log").exists());
        assert!(dir.path().join("pharmacia-custom.log").exists());
    }

    #[test]
    fn disk_output_has_no_ansi_and_degrades_gracefully_on_bad_filter_or_dir() {
        fn fixed_now() -> DateTime<Utc> {
            Utc.with_ymd_and_hms(2026, 12, 15, 2, 0, 0).unwrap()
        }

        let _lock = LOG_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let dir = TempDirGuard::new("ansi-and-fallback");

        let env_from = |pairs: &[(&str, &str)]| {
            let map: HashMap<String, String> = pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect();
            move |k: &str| map.get(k).cloned()
        };

        assert_eq!(
            resolve_filter_directive(env_from(&[
                ("PHARMACIA_LOG", "  debug "),
                ("RUST_LOG", "warn"),
            ])),
            Some("debug".to_owned())
        );
        assert_eq!(
            resolve_filter_directive(env_from(&[
                ("PHARMACIA_LOG", "  "),
                ("RUST_LOG", "warn"),
            ])),
            Some("warn".to_owned())
        );
        assert_eq!(resolve_filter_directive(env_from(&[])), None);

        let clock = Clock::with_tz(fixed_now, LocalTz::fixed_east_opt(8 * 3600).unwrap());
        let (subscriber, outcome, filter_warning) = build_subscriber(
            LogConfig {
                logs_dir: Some(dir.path().to_path_buf()),
                filter_override: Some("not[valid".to_owned()),
                clock,
            },
            DEFAULT_DAILY_LOG_KEEP,
            false,
        );
        assert!(filter_warning.is_some());
        assert!(outcome.warning.is_none());

        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(payload = "\x1b[31mred\x1b[0m", "clean disk test");
            tracing::warn!("warning line");
            tracing::error!("error line");
        });

        let log_text =
            fs::read_to_string(dir.path().join("pharmacia-2026-12-15.log")).unwrap();
        assert!(log_text.contains("clean disk test"));
        assert!(log_text.contains("warning line"));
        assert!(log_text.contains("error line"));
        assert!(!log_text.contains("\x1b["));

        let file_instead_of_dir = dir.path().join("not_a_dir");
        fs::write(&file_instead_of_dir, b"file").unwrap();
        let (_, bad_outcome, _) = build_subscriber(
            LogConfig {
                logs_dir: Some(file_instead_of_dir),
                filter_override: None,
                clock,
            },
            DEFAULT_DAILY_LOG_KEEP,
            false,
        );
        assert_eq!(bad_outcome.active_logs_dir, None);
        assert!(bad_outcome.warning.is_some());
    }

    #[inline(never)]
    fn trigger_test_panic() {
        panic!("simulated pos crash");
    }

    #[test]
    fn panic_hook_writes_payload_location_thread_and_backtrace_to_log_file() {
        fn fixed_now() -> DateTime<Utc> {
            Utc.with_ymd_and_hms(2026, 12, 15, 4, 0, 0).unwrap()
        }

        let _lock = LOG_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let dir = TempDirGuard::new("panic-hook");
        install_panic_hook();

        let logs_dir = dir.path().to_path_buf();
        let handle = std::thread::Builder::new()
            .name("cashier-ui".to_owned())
            .spawn(move || {
                let clock =
                    Clock::with_tz(fixed_now, LocalTz::fixed_east_opt(8 * 3600).unwrap());
                let (subscriber, _, _) = build_subscriber(
                    LogConfig {
                        logs_dir: Some(logs_dir),
                        filter_override: None,
                        clock,
                    },
                    DEFAULT_DAILY_LOG_KEEP,
                    false,
                );
                tracing::subscriber::with_default(subscriber, || {
                    let _ = std::panic::catch_unwind(trigger_test_panic);
                });
            })
            .unwrap();
        handle.join().unwrap();

        let log_text =
            fs::read_to_string(dir.path().join("pharmacia-2026-12-15.log")).unwrap();
        assert!(log_text.contains("ERROR"));
        assert!(log_text.contains("pharmacia::panic"));
        assert!(log_text.contains("unhandled application panic"));
        assert!(log_text.contains("thread=\"cashier-ui\""));
        assert!(log_text.contains("logging.rs:"));
        assert!(log_text.contains("simulated pos crash"));
        assert!(log_text.contains("backtrace="));
        assert!(!log_text.contains("\x1b["));
    }
}
