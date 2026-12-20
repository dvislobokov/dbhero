use crate::Source;
use std::{io::IsTerminal, path::Path};
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

pub fn init() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("logs/db-hero.log");
    setup(cfg!(debug_assertions).then_some(path.as_path()));
}

// The application crate (`db_hero`) and the workspace crates (`dbhero_*`) log
// under their own crate names. Driver crates use targets like `postgres`.
fn app_log(target: &str) -> bool {
    target.starts_with("db_hero") || target.starts_with("dbhero_")
}

fn setup(path: Option<&Path>) {
    // Keep driver traces (which may contain SQL) out of both destinations.
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("db_hero=info,dbhero_engine=info"));
    use tracing_subscriber::{filter::filter_fn, prelude::*};
    let file = path.and_then(|path| match debug_log(path) {
        Ok(file) => Some(
            tracing_subscriber::fmt::layer()
                .with_writer(std::sync::Mutex::new(file))
                .with_ansi(false)
                .with_thread_ids(true)
                .with_filter(filter_fn(|m| {
                    app_log(m.target()) && *m.level() <= tracing::Level::DEBUG
                })),
        ),
        Err(err) => {
            eprintln!("Не удалось открыть журнал {}: {err}", path.display());
            None
        }
    });
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(std::io::stderr)
                .with_ansi(std::io::stderr().is_terminal())
                .with_filter(filter_fn(|m| app_log(m.target())))
                .with_filter(filter),
        )
        .with(file)
        .init();
    info!(
        version = env!("CARGO_PKG_VERSION"),
        pid = std::process::id(),
        "Запуск DB Hero"
    );
}

fn debug_log(path: &Path) -> std::io::Result<std::fs::File> {
    use std::{backtrace::Backtrace, fs, io::Write, panic, thread};
    use tracing_subscriber::fmt::{
        format::Writer,
        time::{FormatTime, SystemTime},
    };

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    // A panic may happen inside tracing itself. Avoid its locks and write synchronously.
    let panic_file = file.try_clone()?;
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        let mut timestamp = String::new();
        let _ = SystemTime.format_time(&mut Writer::new(&mut timestamp));
        let location = info
            .location()
            .map(|loc| loc.to_string())
            .unwrap_or_default();
        // Formatted panic payloads can contain SQL, credentials or result data.
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .copied()
            .unwrap_or("dynamic panic payload omitted");
        let report = format!(
            "{timestamp} ERROR panic pid={} thread={:?} at {location}: {message}\nstack backtrace:\n{}\n",
            std::process::id(),
            thread::current().name(),
            Backtrace::force_capture()
        );
        let _ = (&panic_file).write_all(report.as_bytes());
        let _ = panic_file.sync_data();
        previous(info);
    }));
    Ok(file)
}

pub fn kind(error: &anyhow::Error) -> String {
    if let Some(pg) = error.downcast_ref::<postgres::Error>() {
        if let Some(code) = pg.code() {
            return format!("SQLSTATE {}", code.code());
        }
        return "PostgreSQL connection".into();
    }
    if let Some(mysql::Error::MySqlError(e)) = error.downcast_ref::<mysql::Error>() {
        return format!("SQLSTATE {} ({})", e.state, e.code);
    }
    if let Some(e) = error.downcast_ref::<tiberius::error::Error>() {
        return format!("TDS {:?}", e.code());
    }
    if let Some(sqlite) = error.downcast_ref::<rusqlite::Error>() {
        return format!("SQLite {:?}", sqlite.sqlite_error_code());
    }
    if let Some(io) = error.downcast_ref::<std::io::Error>() {
        return format!("I/O {:?}", io.kind());
    }
    "validation".into()
}
pub fn operation<T>(
    source: &Source,
    action: &'static str,
    run: impl FnOnce() -> anyhow::Result<T>,
    count: impl FnOnce(&T) -> usize,
) -> anyhow::Result<T> {
    let engine = match source {
        Source::Demo(_) => "sqlite-demo",
        Source::File(_) => "sqlite",
        #[cfg(feature = "duckdb")]
        Source::DuckDb(_) => "duckdb",
        Source::Postgres(_) => "postgres",
        Source::Server(p) => p.engine.dialect().label(),
        Source::Driver(p) => p.engine.dialect().label(),
    };
    let start = std::time::Instant::now();
    tracing::debug!(engine, action, "Начало операции");
    let result = run();
    let elapsed_ms = start.elapsed().as_millis() as u64;
    match &result {
        Ok(value) => info!(
            engine,
            action,
            elapsed_ms,
            count = count(value),
            "Операция завершена"
        ),
        Err(err) => warn!(engine,action,elapsed_ms,error=%kind(err),"Ошибка операции"),
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, process::Command};

    #[test]
    fn panic_is_recorded_before_exit() {
        // Isolate both process-global hooks and the deliberate panic from the test runner.
        const PROBE: &str = "DB_HERO_LOG_TEST_CHILD";
        if let Some(dir) = std::env::var_os(PROBE) {
            setup(Some(&Path::new(&dir).join("logs/test.log")));
            let _ = Source::demo().query("SELECT 'secret_test_value'");
            tracing::warn!(target: "postgres", "driver_test_value");
            panic!("hover style already set");
        }
        let dir = std::env::temp_dir().join(format!("db-hero-log-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let result = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "logging::tests::panic_is_recorded_before_exit",
                "--nocapture",
            ])
            .env(PROBE, &dir)
            .env("RUST_LOG", "debug")
            .env("RUST_BACKTRACE", "0")
            .output()
            .unwrap();
        let file = dir.join("logs/test.log");
        let text = fs::read_to_string(&file).unwrap();
        fs::remove_file(file).unwrap();
        fs::remove_dir(dir.join("logs")).unwrap();
        fs::remove_dir(dir).unwrap();
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("hover style already set"));
        for expected in [
            "Запуск DB Hero",
            "action=\"query\"",
            "ERROR panic",
            "logging.rs:",
            "hover style already set",
            "stack backtrace:",
            "std::",
        ] {
            assert!(text.contains(expected), "missing {expected}");
        }
        assert!(!text.contains("secret_test_value"));
        assert!(!text.contains("driver_test_value"));
        assert!(!text.contains('\x1b'));
    }
}
