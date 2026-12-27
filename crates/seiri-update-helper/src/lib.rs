//! Out-of-process portable swapper for Seiri (`M5-T07`, ADR-007).
//!
//! Waits for the exiting Seiri process, verifies install-directory writability,
//! backs up replaced files as `*.old`, swaps staged files in, rolls back cleanly
//! on failure, relaunches `seiri.exe`, and logs solely to `%LOCALAPPDATA%\Seiri\logs`
//! without ever modifying user library data (`%LOCALAPPDATA%\Seiri`).

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const RELEASES_PAGE_URL: &str = "https://github.com/AkoShreyu/Seiri-Windows/releases";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateJob {
    pub pid: Option<u32>,
    pub install_dir: PathBuf,
    pub staging_dir: PathBuf,
    pub exe_name: String,
    pub no_relaunch: bool,
    pub extra_args: Vec<String>,
    pub log_dir: Option<PathBuf>,
}

/// Parse helper CLI arguments cleanly.
///
/// # Errors
///
/// Returns a human-readable message if required flags (`--install-dir`, `--staging-dir`) are missing.
pub fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Result<UpdateJob, String> {
    let mut iter = args.into_iter();
    let _prog = iter.next();

    let mut pid = None;
    let mut install_dir = None;
    let mut staging_dir = None;
    let mut exe_name = "seiri.exe".to_string();
    let mut no_relaunch = false;
    let mut extra_args = Vec::new();
    let mut log_dir = None;

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--pid" => {
                let raw = iter.next().ok_or("missing value for --pid")?;
                pid = Some(
                    raw.parse::<u32>()
                        .map_err(|e| format!("invalid --pid '{raw}': {e}"))?,
                );
            }
            "--install-dir" => {
                install_dir = Some(PathBuf::from(
                    iter.next().ok_or("missing value for --install-dir")?,
                ));
            }
            "--staging-dir" => {
                staging_dir = Some(PathBuf::from(
                    iter.next().ok_or("missing value for --staging-dir")?,
                ));
            }
            "--exe-name" => {
                exe_name = iter.next().ok_or("missing value for --exe-name")?;
            }
            "--log-dir" => {
                log_dir = Some(PathBuf::from(
                    iter.next().ok_or("missing value for --log-dir")?,
                ));
            }
            "--no-relaunch" => no_relaunch = true,
            "--extra-arg" => {
                extra_args.push(iter.next().ok_or("missing value for --extra-arg")?);
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }

    Ok(UpdateJob {
        pid,
        install_dir: install_dir.ok_or("--install-dir is required")?,
        staging_dir: staging_dir.ok_or("--staging-dir is required")?,
        exe_name,
        no_relaunch,
        extra_args,
        log_dir,
    })
}

/// Default log directory: `%LOCALAPPDATA%\Seiri\logs` on Windows (XDG/HOME fallback elsewhere).
#[must_use]
pub fn default_log_dir() -> PathBuf {
    #[cfg(windows)]
    if let Ok(local) = std::env::var("LOCALAPPDATA")
        && !local.trim().is_empty()
    {
        return PathBuf::from(local).join("Seiri").join("logs");
    }
    if let Ok(xdg) = std::env::var("XDG_STATE_HOME")
        && !xdg.trim().is_empty()
    {
        return PathBuf::from(xdg).join("seiri").join("logs");
    }
    if let Ok(home) = std::env::var("HOME")
        && !home.trim().is_empty()
    {
        return PathBuf::from(home).join(".seiri").join("logs");
    }
    std::env::temp_dir().join("seiri-logs")
}

/// Probe whether `dir` permits file creation/deletion (detects read-only installs such as Program Files).
#[must_use]
pub fn is_dir_writable(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let probe = dir.join(format!(".seiri-write-probe-{}-{stamp}", std::process::id()));
    match OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(mut f) => {
            let ok = f.write_all(b"ok").is_ok();
            drop(f);
            let _ = fs::remove_file(&probe);
            ok
        }
        Err(_) => false,
    }
}

/// Remove any leftover `*.old` backup files inside `dir`.
pub fn sweep_old_backups(dir: &Path) -> usize {
    let mut removed = 0usize;
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            removed += sweep_old_backups(&path);
        } else if path
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|n| n.ends_with(".old"))
            && fs::remove_file(&path).is_ok()
        {
            removed += 1;
        }
    }
    removed
}

#[cfg(windows)]
/// Wait up to `timeout` for process `pid` to exit.
///
/// # Errors
///
/// Returns an error if the timeout expires before `pid` exits.
pub fn wait_for_process_exit(pid: u32, timeout: Duration) -> Result<(), String> {
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };

    #[expect(
        unsafe_code,
        reason = "Open target PID with SYNCHRONIZE to wait for clean exit"
    )]
    // SAFETY: `OpenProcess` returns an owned handle or error when process already exited.
    let Ok(handle) = (unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }) else {
        return Ok(());
    };
    let ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);
    #[expect(unsafe_code, reason = "Wait on valid process synchronization handle")]
    // SAFETY: `handle` is valid and closed unconditionally immediately after waiting.
    let wait_res = unsafe { WaitForSingleObject(handle, ms) };
    #[expect(unsafe_code, reason = "Close owned Win32 process handle")]
    // SAFETY: `handle` was returned by `OpenProcess` above.
    unsafe {
        let _ = CloseHandle(handle);
    }
    if wait_res == WAIT_OBJECT_0 {
        Ok(())
    } else if wait_res == WAIT_TIMEOUT {
        Err(format!(
            "timed out after {}s waiting for process {pid} to exit",
            timeout.as_secs()
        ))
    } else {
        Err(format!(
            "WaitForSingleObject failed for process {pid}: {wait_res:?}"
        ))
    }
}

#[cfg(not(windows))]
/// Cross-platform fallback wait helper used by non-Windows builds and tests.
///
/// # Errors
///
/// Never fails unless an invalid wait state occurs.
pub fn wait_for_process_exit(_pid: u32, _timeout: Duration) -> Result<(), String> {
    std::thread::sleep(Duration::from_millis(50));
    Ok(())
}

fn collect_relative_files(base: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = fs::read_dir(dir)
        .map_err(|e| format!("failed to read staging dir {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("read_dir entry error: {e}"))?;
        let path = entry.path();
        if path.is_dir() {
            collect_relative_files(base, &path, out)?;
        } else {
            let rel = path
                .strip_prefix(base)
                .map_err(|e| format!("strip_prefix error: {e}"))?;
            out.push(rel.to_path_buf());
        }
    }
    Ok(())
}

fn backup_path_for(dest: &Path) -> PathBuf {
    let name = dest
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    dest.with_file_name(format!("{name}.old"))
}

fn retry_fs<T>(mut op: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let mut last_err = None;
    for attempt in 0..20 {
        match op() {
            Ok(v) => return Ok(v),
            Err(err) => {
                last_err = Some(err);
                if attempt < 19 {
                    std::thread::sleep(Duration::from_millis(120));
                }
            }
        }
    }
    Err(last_err.unwrap_or_else(|| std::io::Error::other("operation failed")))
}

/// Swap all files from `staging_dir` into `install_dir` with `*.old` backups and rollback on failure.
///
/// # Errors
///
/// Rolls back every replaced file if any move/copy fails and returns a detailed error.
pub fn swap_staged_files(install_dir: &Path, staging_dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut rels = Vec::new();
    collect_relative_files(staging_dir, staging_dir, &mut rels)?;
    if rels.is_empty() {
        return Err(format!(
            "staging directory {} contains no files",
            staging_dir.display()
        ));
    }

    let mut backed_up: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut created_only: Vec<PathBuf> = Vec::new();
    let mut installed = Vec::with_capacity(rels.len());

    let res: Result<(), String> = (|| {
        for rel in &rels {
            let src = staging_dir.join(rel);
            let dest = install_dir.join(rel);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("cannot create directory {}: {e}", parent.display()))?;
            }
            let backup = backup_path_for(&dest);
            if backup.exists() {
                let _ = retry_fs(|| fs::remove_file(&backup));
            }
            if dest.exists() {
                retry_fs(|| fs::rename(&dest, &backup)).map_err(|e| {
                    format!(
                        "cannot back up {} -> {}: {e}",
                        dest.display(),
                        backup.display()
                    )
                })?;
                backed_up.push((dest.clone(), backup));
            } else {
                created_only.push(dest.clone());
            }
            retry_fs(|| fs::copy(&src, &dest).map(|_| ()))
                .map_err(|e| format!("cannot copy {} -> {}: {e}", src.display(), dest.display()))?;
            installed.push(dest);
        }
        Ok(())
    })();

    if let Err(err) = res {
        for created in &created_only {
            let _ = fs::remove_file(created);
        }
        for (orig, backup) in backed_up.iter().rev() {
            let _ = fs::remove_file(orig);
            let _ = retry_fs(|| fs::rename(backup, orig));
        }
        return Err(format!("{err} (rolled back all changes)"));
    }

    for (_, backup) in &backed_up {
        let _ = fs::remove_file(backup);
    }
    Ok(installed)
}

fn open_logger(log_dir: &Path) -> Option<File> {
    if fs::create_dir_all(log_dir).is_err() {
        return None;
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_dir.join("seiri-updater.log"))
        .ok()
}

fn log_line(logger: &mut Option<File>, msg: &str) {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let line = format!("[unix:{secs}] {msg}");
    eprintln!("{line}");
    if let Some(file) = logger.as_mut() {
        let _ = writeln!(file, "{line}");
        let _ = file.flush();
    }
}

/// Execute the full update helper job and return a process exit code (`0` = success).
pub fn run_job(job: &UpdateJob) -> i32 {
    let log_dir = job.log_dir.clone().unwrap_or_else(default_log_dir);
    let mut log = open_logger(&log_dir);
    log_line(
        &mut log,
        &format!(
            "starting update helper: install_dir='{}' staging_dir='{}' pid={:?}",
            job.install_dir.display(),
            job.staging_dir.display(),
            job.pid
        ),
    );

    if let Some(pid) = job.pid {
        if let Err(err) = wait_for_process_exit(pid, Duration::from_secs(30)) {
            log_line(
                &mut log,
                &format!("ERROR waiting for Seiri PID {pid}: {err}"),
            );
            return 1;
        }
        log_line(&mut log, &format!("process {pid} exited cleanly"));
    }

    if !is_dir_writable(&job.install_dir) {
        log_line(
            &mut log,
            &format!(
                "ERROR install directory '{}' is not writable; download manually from {RELEASES_PAGE_URL}",
                job.install_dir.display()
            ),
        );
        return 2;
    }

    let installed = match swap_staged_files(&job.install_dir, &job.staging_dir) {
        Ok(files) => files,
        Err(err) => {
            log_line(&mut log, &format!("ERROR swapping update files: {err}"));
            return 3;
        }
    };
    log_line(
        &mut log,
        &format!(
            "installed {} file(s) into '{}'",
            installed.len(),
            job.install_dir.display()
        ),
    );

    if !job.no_relaunch {
        let exe_path = job.install_dir.join(&job.exe_name);
        match Command::new(&exe_path).args(&job.extra_args).spawn() {
            Ok(child) => log_line(
                &mut log,
                &format!("relaunched '{}' as PID {}", exe_path.display(), child.id()),
            ),
            Err(err) => {
                log_line(
                    &mut log,
                    &format!("ERROR relaunching '{}': {err}", exe_path.display()),
                );
                return 4;
            }
        }
    }

    let _ = fs::remove_dir_all(&job.staging_dir);
    log_line(&mut log, "update helper finished cleanly");
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("seiri-helper-{label}-{nanos}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn swap_replaces_files_and_cleans_old_backups() {
        let root = temp_dir("swap-ok");
        let install = root.join("install");
        let staging = root.join("staging");
        fs::create_dir_all(&install).unwrap();
        fs::create_dir_all(&staging).unwrap();
        fs::write(install.join("seiri.exe"), b"old-bin").unwrap();
        fs::write(staging.join("seiri.exe"), b"new-bin").unwrap();
        fs::write(staging.join("seiri-update-helper.exe"), b"helper-bin").unwrap();

        let installed = swap_staged_files(&install, &staging).unwrap();
        assert_eq!(installed.len(), 2);
        assert_eq!(fs::read(install.join("seiri.exe")).unwrap(), b"new-bin");
        assert_eq!(
            fs::read(install.join("seiri-update-helper.exe")).unwrap(),
            b"helper-bin"
        );
        assert!(!install.join("seiri.exe.old").exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn parse_args_captures_flags_and_extra_args() {
        let job = parse_args([
            "seiri-update-helper.exe".to_string(),
            "--pid".to_string(),
            "4242".to_string(),
            "--install-dir".to_string(),
            "C:\\Seiri".to_string(),
            "--staging-dir".to_string(),
            "C:\\Staging".to_string(),
            "--exe-name".to_string(),
            "seiri.exe".to_string(),
            "--no-relaunch".to_string(),
        ])
        .unwrap();
        assert_eq!(job.pid, Some(4242));
        assert!(job.no_relaunch);
        assert_eq!(job.exe_name, "seiri.exe");
    }
}
