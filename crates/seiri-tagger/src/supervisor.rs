//! Supervised child-process IPC client over stdin/stdout JSON-lines (`M6-T03`).

use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::TaggerError;
use crate::catalog::TagMediaKind;
use crate::labels::{ModelScoredTag, RatingScore};
use crate::protocol::{ReadyModelInfo, WorkerRequest, WorkerResponse, encode_line};

pub const MAX_RESTARTS_PER_JOB: usize = 5;
pub const DEFAULT_READY_TIMEOUT: Duration = Duration::from_secs(180);
pub const DEFAULT_ITEM_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug)]
pub enum WorkerCallError {
    Failed { message: String, retryable: bool },
    Crashed(String),
    TimedOut(String),
    Cancelled,
}

impl std::fmt::Display for WorkerCallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Failed { message, .. } => write!(f, "{message}"),
            Self::Crashed(m) => write!(f, "worker crashed: {m}"),
            Self::TimedOut(m) => write!(f, "worker timed out: {m}"),
            Self::Cancelled => write!(f, "cancelled"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct WorkerTagOutput {
    pub file_name: String,
    pub rating: Option<RatingScore>,
    pub tags: Vec<ModelScoredTag>,
}

/// Locate `seiri-tagger-worker(.exe)` beside the running binary (or in `base_dir`).
///
/// # Errors
///
/// Returns [`TaggerError::InvalidModel`] when the worker binary cannot be found.
pub fn resolve_worker_exe_path(base_dir: Option<&Path>) -> Result<PathBuf, TaggerError> {
    let exe_name = if cfg!(windows) {
        "seiri-tagger-worker.exe"
    } else {
        "seiri-tagger-worker"
    };
    if let Some(dir) = base_dir {
        let candidate = dir.join(exe_name);
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    if let Ok(cur) = std::env::current_exe()
        && let Some(dir) = cur.parent()
    {
        let direct = dir.join(exe_name);
        if direct.is_file() {
            return Ok(direct);
        }
        // In `cargo test`, test executables sit inside `target/debug/deps/`.
        if let Some(parent) = dir.parent() {
            let sibling = parent.join(exe_name);
            if sibling.is_file() {
                return Ok(sibling);
            }
        }
    }
    Err(TaggerError::InvalidModel(format!(
        "tagger worker executable '{exe_name}' was not found beside Seiri"
    )))
}

struct RunningWorker {
    child: Child,
    pid: u32,
    stdin: BufWriter<ChildStdin>,
    lines_rx: mpsc::Receiver<Option<String>>,
    _stdout_thread: JoinHandle<()>,
    _stderr_thread: JoinHandle<()>,
    models: Vec<ReadyModelInfo>,
}

impl RunningWorker {
    fn terminate(&mut self, send_bye: bool) {
        if send_bye && let Ok(line) = encode_line(&WorkerRequest::Bye) {
            let _ = writeln!(self.stdin, "{line}");
            let _ = self.stdin.flush();
            let deadline = Instant::now() + Duration::from_millis(400);
            while Instant::now() < deadline {
                if let Ok(Some(_)) = self.child.try_wait() {
                    return;
                }
                thread::sleep(Duration::from_millis(25));
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Supervised worker client supporting crash restart, item timeout, and cancellation.
pub struct WorkerSupervisor {
    worker_exe: PathBuf,
    hello: WorkerRequest,
    item_timeout: Duration,
    ready_timeout: Duration,
    running: Option<RunningWorker>,
}

impl WorkerSupervisor {
    #[must_use]
    pub fn new(worker_exe: PathBuf, hello: WorkerRequest) -> Self {
        Self {
            worker_exe,
            hello,
            item_timeout: DEFAULT_ITEM_TIMEOUT,
            ready_timeout: DEFAULT_READY_TIMEOUT,
            running: None,
        }
    }

    #[must_use]
    pub fn with_timeouts(mut self, ready_timeout: Duration, item_timeout: Duration) -> Self {
        self.ready_timeout = ready_timeout;
        self.item_timeout = item_timeout;
        self
    }

    #[must_use]
    pub fn worker_pid(&self) -> Option<u32> {
        self.running.as_ref().map(|w| w.pid)
    }

    #[must_use]
    pub fn ready_models(&self) -> &[ReadyModelInfo] {
        self.running
            .as_ref()
            .map(|w| w.models.as_slice())
            .unwrap_or(&[])
    }

    /// Start (or restart) the worker process and await `WorkerResponse::Ready`.
    ///
    /// # Errors
    ///
    /// Returns [`WorkerCallError`] if spawning fails, times out, or returns `Fatal`.
    pub fn start(&mut self, cancel: &AtomicBool) -> Result<Vec<ReadyModelInfo>, WorkerCallError> {
        self.stop();
        if cancel.load(Ordering::Relaxed) {
            return Err(WorkerCallError::Cancelled);
        }

        let mut cmd = Command::new(&self.worker_exe);
        if let Some(dir) = self.worker_exe.parent() {
            cmd.current_dir(dir);
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| WorkerCallError::Crashed(format!("spawn worker: {e}")))?;
        let pid = child.id();
        let child_stdin = child
            .stdin
            .take()
            .ok_or_else(|| WorkerCallError::Crashed("missing child stdin".to_string()))?;
        let child_stdout = child
            .stdout
            .take()
            .ok_or_else(|| WorkerCallError::Crashed("missing child stdout".to_string()))?;
        let child_stderr = child
            .stderr
            .take()
            .ok_or_else(|| WorkerCallError::Crashed("missing child stderr".to_string()))?;

        let (tx, rx) = mpsc::channel::<Option<String>>();
        let stdout_thread = thread::spawn(move || {
            let reader = BufReader::new(child_stdout);
            for line in reader.lines() {
                match line {
                    Ok(s) => {
                        if tx.send(Some(s)).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            let _ = tx.send(None);
        });
        let stderr_thread = thread::spawn(move || {
            let reader = BufReader::new(child_stderr);
            for _ in reader.lines() {}
        });

        let mut writer = BufWriter::new(child_stdin);
        let hello_line = encode_line(&self.hello)
            .map_err(|e| WorkerCallError::Crashed(format!("serialize hello: {e}")))?;
        if let Err(err) = writeln!(writer, "{hello_line}").and_then(|()| writer.flush()) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(WorkerCallError::Crashed(format!("write hello: {err}")));
        }

        let mut running = RunningWorker {
            child,
            pid,
            stdin: writer,
            lines_rx: rx,
            _stdout_thread: stdout_thread,
            _stderr_thread: stderr_thread,
            models: Vec::new(),
        };

        let deadline = Instant::now() + self.ready_timeout;
        let models = loop {
            if cancel.load(Ordering::Relaxed) {
                running.terminate(false);
                return Err(WorkerCallError::Cancelled);
            }
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                running.terminate(false);
                return Err(WorkerCallError::TimedOut(
                    "worker timed out during model startup".to_string(),
                ));
            }
            match running
                .lines_rx
                .recv_timeout(rem.min(Duration::from_millis(100)))
            {
                Ok(Some(line)) => {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let Ok(resp) = serde_json::from_str::<WorkerResponse>(trimmed) else {
                        continue;
                    };
                    match resp {
                        WorkerResponse::Ready { models, .. } => break models,
                        WorkerResponse::Fatal { message } => {
                            running.terminate(false);
                            return Err(WorkerCallError::Failed {
                                message,
                                retryable: false,
                            });
                        }
                        _ => {}
                    }
                }
                Ok(None) => {
                    let code = running
                        .child
                        .try_wait()
                        .ok()
                        .flatten()
                        .and_then(|s| s.code());
                    return Err(WorkerCallError::Crashed(format!(
                        "worker exited before ready (code {code:?})"
                    )));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(WorkerCallError::Crashed(
                        "worker stdout closed before ready".to_string(),
                    ));
                }
            }
        };

        running.models = models.clone();
        self.running = Some(running);
        Ok(models)
    }

    /// Tag one image or video file via the running worker (auto-detecting media kind from path).
    ///
    /// # Errors
    ///
    /// Returns [`WorkerCallError`] on failure, crash, timeout, or cancellation.
    pub fn tag_item(
        &mut self,
        id: &str,
        path: &Path,
        cancel: &AtomicBool,
    ) -> Result<WorkerTagOutput, WorkerCallError> {
        self.tag_item_with_kind(id, path, TagMediaKind::from_path(path), cancel)
    }

    /// Tag one image, GIF, or video file with explicit [`TagMediaKind`] routing.
    ///
    /// # Errors
    ///
    /// Returns [`WorkerCallError`] on failure, crash, timeout, or cancellation.
    pub fn tag_item_with_kind(
        &mut self,
        id: &str,
        path: &Path,
        media_kind: TagMediaKind,
        cancel: &AtomicBool,
    ) -> Result<WorkerTagOutput, WorkerCallError> {
        self.tag_item_with_overrides(id, path, media_kind, None, None, cancel)
    }

    /// Tag one image or video file with optional low-confidence / max-tags overrides (Testing Lab).
    ///
    /// # Errors
    ///
    /// Returns [`WorkerCallError`] on failure, crash, timeout, or cancellation.
    pub fn tag_item_with_overrides(
        &mut self,
        id: &str,
        path: &Path,
        media_kind: TagMediaKind,
        min_confidence_override: Option<f32>,
        max_tags_override: Option<usize>,
        cancel: &AtomicBool,
    ) -> Result<WorkerTagOutput, WorkerCallError> {
        match self.send_and_await(
            &WorkerRequest::Tag {
                id: id.to_string(),
                path: path.to_path_buf(),
                media_kind,
                min_confidence_override,
                max_tags_override,
            },
            id,
            cancel,
        )? {
            WorkerResponse::Ok {
                file_name,
                rating,
                tags,
                ..
            } => Ok(WorkerTagOutput {
                file_name,
                rating,
                tags,
            }),
            WorkerResponse::Fail {
                message, retryable, ..
            } => Err(WorkerCallError::Failed { message, retryable }),
            WorkerResponse::Fatal { message } => Err(WorkerCallError::Crashed(message)),
            other => Err(WorkerCallError::Crashed(format!(
                "unexpected worker response: {other:?}"
            ))),
        }
    }

    /// Compute a single normalized CLIP embedding vector via the running worker.
    ///
    /// # Errors
    ///
    /// Returns [`WorkerCallError`] on failure, crash, timeout, or cancellation.
    pub fn embed_item(
        &mut self,
        id: &str,
        path: &Path,
        model_id: &str,
        cancel: &AtomicBool,
    ) -> Result<Vec<f32>, WorkerCallError> {
        match self.send_and_await(
            &WorkerRequest::Embed {
                id: id.to_string(),
                path: path.to_path_buf(),
                model_id: model_id.to_string(),
            },
            id,
            cancel,
        )? {
            WorkerResponse::EmbedOk { vector, .. } => Ok(vector),
            WorkerResponse::Fail {
                message, retryable, ..
            } => Err(WorkerCallError::Failed { message, retryable }),
            WorkerResponse::Fatal { message } => Err(WorkerCallError::Crashed(message)),
            other => Err(WorkerCallError::Crashed(format!(
                "unexpected worker embed response: {other:?}"
            ))),
        }
    }

    fn send_and_await(
        &mut self,
        req: &WorkerRequest,
        expected_id: &str,
        cancel: &AtomicBool,
    ) -> Result<WorkerResponse, WorkerCallError> {
        if cancel.load(Ordering::Relaxed) {
            return Err(WorkerCallError::Cancelled);
        }
        let Some(ref mut worker) = self.running else {
            return Err(WorkerCallError::Crashed(
                "worker is not started".to_string(),
            ));
        };
        if let Ok(Some(status)) = worker.child.try_wait() {
            self.running = None;
            return Err(WorkerCallError::Crashed(format!(
                "worker exited unexpectedly ({status})"
            )));
        }

        let line = encode_line(req)
            .map_err(|e| WorkerCallError::Crashed(format!("serialize request: {e}")))?;
        if let Err(err) = writeln!(worker.stdin, "{line}").and_then(|()| worker.stdin.flush()) {
            let mut w = self.running.take().unwrap();
            w.terminate(false);
            return Err(WorkerCallError::Crashed(format!("write request: {err}")));
        }

        let deadline = Instant::now() + self.item_timeout;
        loop {
            if cancel.load(Ordering::Relaxed) {
                self.stop();
                return Err(WorkerCallError::Cancelled);
            }
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                if let Some(mut w) = self.running.take() {
                    w.terminate(false);
                }
                return Err(WorkerCallError::TimedOut(format!(
                    "worker timed out processing '{expected_id}'"
                )));
            }

            match worker
                .lines_rx
                .recv_timeout(rem.min(Duration::from_millis(80)))
            {
                Ok(Some(raw)) => {
                    let trimmed = raw.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let Ok(resp) = serde_json::from_str::<WorkerResponse>(trimmed) else {
                        continue;
                    };
                    match &resp {
                        WorkerResponse::Decoded { .. } => {}
                        WorkerResponse::Ok { id, .. }
                        | WorkerResponse::EmbedOk { id, .. }
                        | WorkerResponse::Fail { id, .. }
                            if id == expected_id || id.is_empty() =>
                        {
                            return Ok(resp);
                        }
                        WorkerResponse::Fatal { .. } => {
                            if let Some(mut w) = self.running.take() {
                                w.terminate(false);
                            }
                            return Ok(resp);
                        }
                        _ => {}
                    }
                }
                Ok(None) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                    let status = worker.child.try_wait().ok().flatten();
                    self.running = None;
                    return Err(WorkerCallError::Crashed(format!(
                        "worker stopped answering ({status:?})"
                    )));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }

    pub fn stop(&mut self) {
        if let Some(mut w) = self.running.take() {
            w.terminate(true);
        }
    }
}

impl Drop for WorkerSupervisor {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Shared cancel/pause flags used by [`crate::queue::TagQueueManager`].
pub type SharedCancel = Arc<AtomicBool>;
