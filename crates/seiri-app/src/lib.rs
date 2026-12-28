//! Startup logging, settings persistence, library controller, and workspace state for Seiri.

pub mod gallery_layout;
pub mod library;
pub mod query_ux;
pub mod state;
pub mod thumb_cache;
pub mod zoom;

use std::io::Write;
use std::path::{Path, PathBuf};

use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::prelude::*;

/// Keeps the non-blocking log writer alive until process shutdown.
pub struct LogGuard {
    _worker: WorkerGuard,
}

/// Directory that holds `settings.toml`, `library.db`, and `themes/`.
#[must_use]
pub fn data_directory() -> PathBuf {
    data_directory_from(
        std::env::var_os("SEIRI_DATA_DIR").as_deref(),
        std::env::var_os("LOCALAPPDATA").as_deref(),
        std::env::var_os("XDG_DATA_HOME").as_deref(),
        std::env::var_os("HOME").as_deref(),
    )
}

#[must_use]
pub fn data_directory_from(
    override_dir: Option<&std::ffi::OsStr>,
    local_app_data: Option<&std::ffi::OsStr>,
    xdg_data: Option<&std::ffi::OsStr>,
    home: Option<&std::ffi::OsStr>,
) -> PathBuf {
    if let Some(dir) = override_dir {
        return PathBuf::from(dir);
    }
    let local_app_data = if cfg!(windows) { local_app_data } else { None };
    if let Some(local) = local_app_data {
        return PathBuf::from(local).join("Seiri");
    }
    if let Some(data) = xdg_data {
        return PathBuf::from(data).join("seiri");
    }
    if let Some(home) = home {
        return PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("seiri");
    }
    std::env::temp_dir().join("seiri")
}

#[must_use]
pub fn settings_path() -> PathBuf {
    data_directory().join("settings.toml")
}

#[must_use]
pub fn database_path() -> PathBuf {
    data_directory().join("library.db")
}

#[must_use]
pub fn updates_directory() -> PathBuf {
    data_directory().join("updates")
}

/// Probe whether `dir` permits writing files (detecing read-only installs such as Program Files).
#[must_use]
pub fn is_install_dir_writable(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let probe = dir.join(format!(".seiri-write-probe-{}-{nanos}", std::process::id()));
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(mut f) => {
            let ok = f.write_all(b"ok").is_ok();
            drop(f);
            let _ = std::fs::remove_file(&probe);
            ok
        }
        Err(_) => false,
    }
}

/// Remove any stale `*.old` update backup files left beside the executable.
pub fn sweep_stale_update_backups() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Some(dir) = exe.parent() else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file()
            && path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(".old"))
        {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Checkpoint and truncate SQLite WAL cleanly prior to updater handoff.
pub fn flush_sqlite_wal(db_path: &Path) {
    if let Ok(db) = seiri_db::LibraryDb::open(db_path) {
        let _ = db
            .connection()
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    }
}

/// Format update download progress concisely for Settings and banner UI.
#[must_use]
pub fn format_download_progress(progress: seiri_updater::DownloadProgress) -> String {
    let dl = state::format_bytes(i64::try_from(progress.downloaded_bytes).unwrap_or(i64::MAX));
    match progress.total_bytes {
        Some(total) if total > 0 => {
            let pct = ((progress.downloaded_bytes as f64 / total as f64) * 100.0)
                .clamp(0.0, 100.0)
                .round() as u32;
            format!(
                "{dl} / {} ({pct}%)",
                state::format_bytes(i64::try_from(total).unwrap_or(i64::MAX))
            )
        }
        _ => dl,
    }
}

/// Open an external `https://` or `http://` URL in the user's default browser.
///
/// # Errors
///
/// Returns an error for non-HTTP URLs or OS launch failures.
pub fn open_external_url(url: &str) -> Result<(), String> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("unsupported URL scheme".to_string());
    }
    #[cfg(windows)]
    {
        std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .spawn()
            .map_err(|err| format!("failed to open URL: {err}"))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = url;
        Ok(())
    }
}

/// Load `settings.toml` from [`data_directory`], falling back to defaults when missing
/// or unreadable (logging a warning on parse/read errors).
#[must_use]
pub fn load_settings() -> seiri_core::Settings {
    load_settings_at(&settings_path())
}

#[must_use]
pub fn load_settings_at(path: &Path) -> seiri_core::Settings {
    match std::fs::read_to_string(path) {
        Ok(text) => match seiri_core::Settings::from_toml(&text) {
            Ok(settings) => settings,
            Err(err) => {
                tracing::warn!(path = %path.display(), error = %err, "failed to parse settings.toml; using defaults");
                seiri_core::Settings::default()
            }
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => seiri_core::Settings::default(),
        Err(err) => {
            tracing::warn!(path = %path.display(), error = %err, "failed to read settings.toml; using defaults");
            seiri_core::Settings::default()
        }
    }
}

/// Persist `settings` atomically to [`settings_path`].
///
/// # Errors
///
/// Returns an error if TOML serialization or writing fails.
pub fn save_settings(settings: &seiri_core::Settings) -> Result<(), String> {
    save_settings_at(&settings_path(), settings)
}

pub fn save_settings_at(path: &Path, settings: &seiri_core::Settings) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| format!("create config dir: {err}"))?;
    }
    let toml_text = settings.to_toml().map_err(|err| err.to_string())?;
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, toml_text.as_bytes())
        .map_err(|err| format!("write settings tmp: {err}"))?;
    std::fs::rename(&tmp, path).map_err(|err| format!("replace settings.toml: {err}"))?;
    Ok(())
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
        version = seiri_core::VERSION,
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

#[must_use]
pub fn format_utc_as_local(utc_iso: &str) -> String {
    let trimmed = utc_iso.trim();
    if trimmed.is_empty() {
        return "—".to_string();
    }
    let Some((y, m, d, hh, mm, ss)) = parse_utc_iso_parts(trimmed) else {
        return trimmed.to_string();
    };
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::SYSTEMTIME;
        use windows::Win32::System::Time::SystemTimeToTzSpecificLocalTime;
        let utc_st = SYSTEMTIME {
            wYear: y,
            wMonth: m,
            wDayOfWeek: 0,
            wDay: d,
            wHour: hh,
            wMinute: mm,
            wSecond: ss,
            wMilliseconds: 0,
        };
        let mut local_st = SYSTEMTIME::default();
        #[expect(
            unsafe_code,
            reason = "Convert UTC SYSTEMTIME to current Windows local time"
        )]
        // SAFETY: Valid SYSTEMTIME pointers on stack; null timezone uses current system local timezone.
        let ok = unsafe { SystemTimeToTzSpecificLocalTime(None, &utc_st, &mut local_st).is_ok() };
        if ok {
            return format!(
                "{:04}-{:02}-{:02} {:02}:{:02}",
                local_st.wYear, local_st.wMonth, local_st.wDay, local_st.wHour, local_st.wMinute
            );
        }
    }
    format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02} UTC")
}

fn parse_utc_iso_parts(raw: &str) -> Option<(u16, u16, u16, u16, u16, u16)> {
    let core = raw.split(['Z', '+']).next()?.split('.').next()?;
    let (date, time) = core.split_once('T').or_else(|| core.split_once(' '))?;
    let mut dp = date.split('-');
    let y: u16 = dp.next()?.parse().ok()?;
    let m: u16 = dp.next()?.parse().ok()?;
    let d: u16 = dp.next()?.parse().ok()?;
    let mut tp = time.split(':');
    let hh: u16 = tp.next()?.parse().ok()?;
    let mm: u16 = tp.next()?.parse().ok()?;
    let ss: u16 = tp.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    Some((y, m, d, hh, mm, ss))
}

#[must_use]
pub fn utc_now() -> String {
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
        let local = format_utc_as_local(&text);
        assert!(local.len() >= 16, "unexpected local timestamp: {local}");
        assert_eq!(format_utc_as_local("   "), "—");
    }

    #[test]
    fn settings_round_trip_on_disk() {
        let dir = std::env::temp_dir().join(format!(
            "seiri-settings-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = dir.join("settings.toml");
        let mut settings = seiri_core::Settings::default();
        settings.appearance.theme = "nord".to_string();
        settings.cache.disk_limit_mb = 1024;
        save_settings_at(&path, &settings).unwrap();
        let loaded = load_settings_at(&path);
        assert_eq!(loaded, settings);
        let _ = std::fs::remove_dir_all(dir);
    }
}
