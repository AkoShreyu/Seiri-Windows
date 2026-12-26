//! Startup logging for Seiri. The rolling file lives under `%LOCALAPPDATA%\Seiri\logs`
//! on Windows and under `$XDG_STATE_HOME/seiri/logs` (or `~/.local/state/seiri/logs`) elsewhere.

use std::io::Write;
use std::path::{Path, PathBuf};

use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::prelude::*;

/// Keeps the non-blocking log writer alive until process shutdown.
pub struct LogGuard {
    _worker: WorkerGuard,
}

/// Directory that receives `seiri.YYYY-MM-DD.log` and `crash.log`.
#[must_use]
pub fn log_directory() -> PathBuf {
    log_directory_from(
        std::env::var_os("SEIRI_LOG_DIR").as_deref(),
        std::env::var_os("LOCALAPPDATA").as_deref(),
        std::env::var_os("XDG_STATE_HOME").as_deref(),
        std::env::var_os("HOME").as_deref(),
    )
}

#[must_use]
pub fn log_directory_from(
    override_dir: Option<&std::ffi::OsStr>,
    local_app_data: Option<&std::ffi::OsStr>,
    xdg_state: Option<&std::ffi::OsStr>,
    home: Option<&std::ffi::OsStr>,
) -> PathBuf {
    if let Some(dir) = override_dir {
        return PathBuf::from(dir);
    }
    let local_app_data = if cfg!(windows) { local_app_data } else { None };
    if let Some(local) = local_app_data {
        return PathBuf::from(local).join("Seiri").join("logs");
    }
    if let Some(state) = xdg_state {
        return PathBuf::from(state).join("seiri").join("logs");
    }
    if let Some(home) = home {
        return PathBuf::from(home)
            .join(".local")
            .join("state")
            .join("seiri")
            .join("logs");
    }
    std::env::temp_dir().join("seiri").join("logs")
}

/// Install the process subscriber and the panic hook. Call once at startup.
pub fn init_logging() -> LogGuard {
    let dir = log_directory();
    let _ = std::fs::create_dir_all(&dir);
    install_panic_hook(dir.clone());
    let appender = tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix("seiri")
        .filename_suffix("log")
        .max_log_files(14)
        .build(&dir)
        .unwrap_or_else(|_| {
            tracing_appender::rolling::RollingFileAppender::builder()
                .rotation(tracing_appender::rolling::Rotation::NEVER)
                .filename_prefix("seiri")
                .filename_suffix("log")
                .build(std::env::temp_dir())
                .expect("log file")
        });
    let (writer, guard) = tracing_appender::non_blocking(appender);
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(writer),
        )
        .try_init();
    LogGuard { _worker: guard }
}

/// Structured startup line. `version` is `CARGO_PKG_VERSION`, never a hardcoded string.
pub fn log_startup(gpu_renderer: &str, gpu_adapter: Option<&str>) {
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        gpu_renderer,
        gpu_adapter = gpu_adapter.unwrap_or("unknown"),
        "seiri starting"
    );
}

pub fn install_panic_hook(dir: PathBuf) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let location = info
            .location()
            .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()))
            .unwrap_or_else(|| "unknown location".to_string());
        let message = panic_payload(info.payload());
        let backtrace = std::backtrace::Backtrace::force_capture();
        let record = format!(
            "[{time}] panic at {location}: {message}\n{backtrace}\n\n",
            time = utc_now()
        );
        let _ = write_crash_record(&dir, &record);
        tracing::error!(%location, %message, "panic");
        previous(info);
    }));
}

pub fn write_crash_record(dir: &Path, record: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("crash.log"))?;
    file.write_all(record.as_bytes())?;
    Ok(())
}

fn panic_payload(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_string()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        "non-string panic payload".to_string()
    }
}

fn utc_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Howard Hinnant's `civil_from_days`, days since 1970-01-01.
fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let year = (if month <= 2 { y + 1 } else { y }) as i32;
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_log_dir_uses_local_app_data() {
        let dir = log_directory_from(
            None,
            Some(std::ffi::OsStr::new(r"C:\Users\Ada\AppData\Local")),
            None,
            None,
        );
        if cfg!(windows) {
            assert_eq!(
                dir,
                PathBuf::from(r"C:\Users\Ada\AppData\Local")
                    .join("Seiri")
                    .join("logs")
            );
        }
    }

    #[test]
    fn override_and_xdg_and_home_fallbacks() {
        let custom = log_directory_from(
            Some(std::ffi::OsStr::new("/tmp/seiri-logs")),
            None,
            None,
            None,
        );
        assert_eq!(custom, PathBuf::from("/tmp/seiri-logs"));
        let xdg = log_directory_from(
            None,
            None,
            Some(std::ffi::OsStr::new("/var/state")),
            Some(std::ffi::OsStr::new("/home/ada")),
        );
        assert_eq!(xdg, PathBuf::from("/var/state/seiri/logs"));
        let home = log_directory_from(None, None, None, Some(std::ffi::OsStr::new("/home/ada")));
        assert_eq!(home, PathBuf::from("/home/ada/.local/state/seiri/logs"));
    }

    #[test]
    fn crash_record_is_appended() {
        let dir = std::env::temp_dir().join(format!(
            "seiri-crash-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        write_crash_record(&dir, "first\n").unwrap();
        write_crash_record(&dir, "second\n").unwrap();
        let text = std::fs::read_to_string(dir.join("crash.log")).unwrap();
        assert!(text.contains("first"));
        assert!(text.contains("second"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn startup_line_records_package_version_and_adapter() {
        let dir = std::env::temp_dir().join(format!("seiri-logline-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let appender = tracing_appender::rolling::Builder::new()
            .rotation(tracing_appender::rolling::Rotation::DAILY)
            .filename_prefix("seiri")
            .filename_suffix("log")
            .max_log_files(4)
            .build(&dir)
            .unwrap();
        let (writer, guard) = tracing_appender::non_blocking(appender);
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(writer)
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            log_startup("d3d11", Some("Test Adapter"));
        });
        drop(guard);
        let mut blob = String::new();
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            blob.push_str(&std::fs::read_to_string(path).unwrap_or_default());
        }
        assert!(
            blob.contains(env!("CARGO_PKG_VERSION")),
            "log missing version: {blob}"
        );
        assert!(blob.contains("seiri starting"), "{blob}");
        assert!(blob.contains("Test Adapter"), "{blob}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn utc_timestamp_has_a_date_shape() {
        let text = utc_now();
        assert_eq!(text.len(), 20);
        assert!(text.ends_with('Z'));
        assert_eq!(&text[10..11], "T");
    }
}
