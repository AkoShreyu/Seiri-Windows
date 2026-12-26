//! Debounced `notify` watcher. It patches SQLite through [`crate::sync_paths`]
//! and emits [`LibraryChange`] values. It does not rescan unrelated folders.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use seiri_db::LibraryDb;

use crate::error::MediaError;
use crate::scan::{LibraryChange, sync_paths};

/// Default quiet period before a batch of filesystem events is applied.
/// Kept well under the 500 ms UI budget.
pub const DEFAULT_DEBOUNCE: Duration = Duration::from_millis(100);

/// Background watcher. Dropping it stops the thread.
pub struct LibraryWatcher {
    stop: std::sync::Arc<AtomicBool>,
    watcher: Option<RecommendedWatcher>,
    thread: Option<JoinHandle<()>>,
}

impl LibraryWatcher {
    /// Watch `root` and write changes into the library at `db_path`.
    ///
    /// `changes` receives one non-empty batch per debounce window.
    ///
    /// # Errors
    ///
    /// Returns an error when the watcher cannot be started.
    pub fn spawn(
        db_path: impl Into<PathBuf>,
        root: impl Into<PathBuf>,
        folder_id: i64,
        debounce: Duration,
        changes: Sender<Vec<LibraryChange>>,
    ) -> Result<Self, MediaError> {
        let db_path = db_path.into();
        let root = root.into();
        let root = root.canonicalize().unwrap_or(root);
        let (tx, rx) = mpsc::channel();
        let mut watcher =
            RecommendedWatcher::new(tx, notify::Config::default()).map_err(|err| {
                MediaError::Watch {
                    path: root.clone(),
                    message: err.to_string(),
                }
            })?;
        watcher
            .watch(&root, RecursiveMode::Recursive)
            .map_err(|err| MediaError::Watch {
                path: root.clone(),
                message: err.to_string(),
            })?;
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let stop_thread = stop.clone();
        let thread = thread::Builder::new()
            .name("seiri-watch".to_string())
            .spawn(move || watch_loop(db_path, root, folder_id, debounce, rx, stop_thread, changes))
            .map_err(MediaError::from)?;
        Ok(Self {
            stop,
            watcher: Some(watcher),
            thread: Some(thread),
        })
    }
}

impl Drop for LibraryWatcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.watcher.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn watch_loop(
    db_path: PathBuf,
    root: PathBuf,
    folder_id: i64,
    debounce: Duration,
    rx: Receiver<Result<Event, notify::Error>>,
    stop: std::sync::Arc<AtomicBool>,
    changes: Sender<Vec<LibraryChange>>,
) {
    let Ok(db) = LibraryDb::open(&db_path) else {
        return;
    };
    while !stop.load(Ordering::SeqCst) {
        let first = match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(event) => event,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let mut batch = vec![first];
        let deadline = std::time::Instant::now() + debounce;
        while let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now()) {
            if remaining.is_zero() {
                break;
            }
            match rx.recv_timeout(remaining) {
                Ok(event) => batch.push(event),
                Err(mpsc::RecvTimeoutError::Timeout) => break,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        let paths = paths_from(&batch);
        if paths.is_empty() {
            continue;
        }
        if let Ok(events) = sync_paths(&db, &root, folder_id, &paths)
            && !events.is_empty()
        {
            let _ = changes.send(events);
        }
    }
}

fn paths_from(batch: &[Result<Event, notify::Error>]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for event in batch {
        let Ok(event) = event else {
            continue;
        };
        if matches!(event.kind, EventKind::Access(_)) {
            continue;
        }
        for path in &event.paths {
            if !out.iter().any(|seen| seen == path) {
                out.push(path.clone());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debounce_budget_is_inside_the_ui_window() {
        assert!(DEFAULT_DEBOUNCE <= Duration::from_millis(200));
    }
}
