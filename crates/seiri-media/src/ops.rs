//! Delete, reveal, open, and clipboard operations.
//!
//! Recycle is the default. Permanent delete is only reachable with
//! [`ConfirmedPermanent`], which a caller builds after Shift+Delete or an
//! explicit confirm. On Windows, recycle goes through `IFileOperation` with
//! undo. Elsewhere it moves the file into a trash directory so the same rule
//! can be tested without the shell.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use crate::error::MediaError;
#[cfg(not(windows))]
use crate::timefmt::format_system_time;

/// How a delete should remove a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteMode {
    /// Move to the Recycle Bin, or to [`TrashLayout`] when the shell is unavailable.
    Recycle,
    /// Unlink the file. Requires [`ConfirmedPermanent`].
    Permanent,
}

/// Proof that the user confirmed a permanent delete.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConfirmedPermanent(());

impl ConfirmedPermanent {
    /// Build the token after an explicit confirm. There is no other constructor.
    #[must_use]
    pub fn after_explicit_confirm() -> Self {
        Self(())
    }
}

/// Flags the shell delete must use. Recycle always keeps undo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeleteFlags {
    pub allow_undo: bool,
    pub permanent: bool,
}

/// Flags for `mode`. Recycle never sets `permanent`.
#[must_use]
pub fn delete_flags(mode: DeleteMode) -> DeleteFlags {
    match mode {
        DeleteMode::Recycle => DeleteFlags {
            allow_undo: true,
            permanent: false,
        },
        DeleteMode::Permanent => DeleteFlags {
            allow_undo: false,
            permanent: true,
        },
    }
}

/// Where a non-Windows recycle stores the file and a `.trashinfo` record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrashLayout {
    pub root: PathBuf,
}

impl TrashLayout {
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    #[must_use]
    pub fn files_dir(&self) -> PathBuf {
        self.root.join("files")
    }

    #[must_use]
    pub fn info_dir(&self) -> PathBuf {
        self.root.join("info")
    }
}

/// Counts from one delete call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DeleteReport {
    pub recycled: usize,
    pub deleted: usize,
}

/// Delete `paths`.
///
/// `confirm` is required only for [`DeleteMode::Permanent`]. `trash` receives
/// recycled files on non-Windows targets. Windows recycle ignores `trash` and
/// uses the shell Recycle Bin.
///
/// # Errors
///
/// Returns [`MediaError::PermanentNotConfirmed`] when permanent delete has no
/// token. Returns an I/O or shell error when a path cannot be removed.
pub fn delete_paths(
    paths: &[PathBuf],
    mode: DeleteMode,
    confirm: Option<ConfirmedPermanent>,
    trash: &TrashLayout,
) -> Result<DeleteReport, MediaError> {
    let flags = delete_flags(mode);
    match mode {
        DeleteMode::Recycle => {
            if !flags.allow_undo || flags.permanent {
                return Err(MediaError::message("recycle flags lost undo"));
            }
            #[cfg(windows)]
            {
                let _ = trash;
                crate::win::recycle_to_bin(paths)?;
                Ok(DeleteReport {
                    recycled: paths.len(),
                    deleted: 0,
                })
            }
            #[cfg(not(windows))]
            {
                recycle_to_trash(paths, trash)
            }
        }
        DeleteMode::Permanent => {
            if confirm.is_none() || flags.allow_undo || !flags.permanent {
                return Err(MediaError::PermanentNotConfirmed);
            }
            for path in paths {
                if !path.is_file() {
                    return Err(MediaError::message(format!(
                        "{} is not a file",
                        path.display()
                    )));
                }
                fs::remove_file(path)?;
            }
            Ok(DeleteReport {
                recycled: 0,
                deleted: paths.len(),
            })
        }
    }
}

#[cfg(not(windows))]
fn recycle_to_trash(paths: &[PathBuf], trash: &TrashLayout) -> Result<DeleteReport, MediaError> {
    fs::create_dir_all(trash.files_dir())?;
    fs::create_dir_all(trash.info_dir())?;
    for path in paths {
        if !path.is_file() {
            return Err(MediaError::message(format!(
                "{} is not a file",
                path.display()
            )));
        }
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".to_string());
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let stored = format!("{stamp}-{name}");
        let dest = trash.files_dir().join(&stored);
        fs::rename(path, &dest).or_else(|_| {
            fs::copy(path, &dest)?;
            fs::remove_file(path)?;
            Ok::<(), std::io::Error>(())
        })?;
        let info = format!(
            "[Trash Info]\nPath={}\nDeletionDate={}\n",
            path.display(),
            format_system_time(std::time::SystemTime::now())
        );
        fs::write(trash.info_dir().join(format!("{stored}.trashinfo")), info)?;
    }
    Ok(DeleteReport {
        recycled: paths.len(),
        deleted: 0,
    })
}

/// A program invocation for reveal or open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub program: String,
    pub args: Vec<String>,
}

/// Command that shows `path` in the system file manager.
#[must_use]
pub fn reveal_launch(path: &Path) -> Launch {
    #[cfg(windows)]
    {
        Launch {
            program: "explorer".to_string(),
            args: vec![format!("/select,{}", seiri_core::display_path(path))],
        }
    }
    #[cfg(not(windows))]
    {
        let dir = path.parent().unwrap_or(path);
        Launch {
            program: "xdg-open".to_string(),
            args: vec![dir.display().to_string()],
        }
    }
}

/// Command that opens `path` with the default application.
#[must_use]
pub fn open_launch(path: &Path) -> Launch {
    #[cfg(windows)]
    {
        Launch {
            program: "cmd".to_string(),
            args: vec![
                "/c".to_string(),
                "start".to_string(),
                String::new(),
                seiri_core::display_path(path),
            ],
        }
    }
    #[cfg(not(windows))]
    {
        Launch {
            program: "xdg-open".to_string(),
            args: vec![path.display().to_string()],
        }
    }
}

/// Run a [`Launch`] and require a successful status.
///
/// # Errors
///
/// Returns an I/O error when the program cannot start, or a message when it exits non-zero.
pub fn run_launch(launch: &Launch) -> Result<(), MediaError> {
    let status = Command::new(&launch.program).args(&launch.args).status()?;
    if status.success() {
        Ok(())
    } else {
        Err(MediaError::message(format!(
            "{} exited {status}",
            launch.program
        )))
    }
}

/// Reveal `path` in the file manager.
///
/// # Errors
///
/// Returns the error from [`run_launch`].
pub fn reveal_path(path: &Path) -> Result<(), MediaError> {
    #[cfg(windows)]
    {
        crate::win::reveal_in_explorer(path)
    }
    #[cfg(not(windows))]
    {
        run_launch(&reveal_launch(path))
    }
}

/// Open `path` with the default application.
///
/// # Errors
///
/// Returns the error from the platform launcher.
pub fn open_path(path: &Path) -> Result<(), MediaError> {
    #[cfg(windows)]
    {
        crate::win::open_with_default(path)
    }
    #[cfg(not(windows))]
    {
        run_launch(&open_launch(path))
    }
}

/// UTF-8 path list plus a `CF_HDROP` blob (`DROPFILES` + UTF-16 paths).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardPayload {
    pub text: String,
    pub hdrop: Vec<u8>,
}

/// Build the clipboard contents for `paths` without talking to the OS.
#[must_use]
pub fn clipboard_payload(paths: &[impl AsRef<Path>]) -> ClipboardPayload {
    let text = paths
        .iter()
        .map(|path| path.as_ref().display().to_string())
        .collect::<Vec<_>>()
        .join("\n");
    let mut hdrop = Vec::new();
    hdrop.extend_from_slice(&20u32.to_le_bytes());
    hdrop.extend_from_slice(&0i32.to_le_bytes());
    hdrop.extend_from_slice(&0i32.to_le_bytes());
    hdrop.extend_from_slice(&0i32.to_le_bytes());
    hdrop.extend_from_slice(&1i32.to_le_bytes());
    for path in paths {
        let wide: Vec<u16> = path
            .as_ref()
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        for unit in wide {
            hdrop.extend_from_slice(&unit.to_le_bytes());
        }
    }
    hdrop.extend_from_slice(&0u16.to_le_bytes());
    ClipboardPayload { text, hdrop }
}

/// Something that can receive a file clipboard payload.
pub trait ClipboardStore: Send + Sync {
    /// # Errors
    ///
    /// Returns a platform error when the clipboard cannot be opened.
    fn set_payload(&self, payload: &ClipboardPayload) -> Result<(), MediaError>;
}

/// In-memory clipboard used by tests and by non-Windows builds.
#[derive(Debug, Default)]
pub struct MemoryClipboard {
    inner: Mutex<Option<ClipboardPayload>>,
}

impl MemoryClipboard {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn current(&self) -> Option<ClipboardPayload> {
        self.inner.lock().expect("clipboard lock poisoned").clone()
    }
}

impl ClipboardStore for MemoryClipboard {
    fn set_payload(&self, payload: &ClipboardPayload) -> Result<(), MediaError> {
        *self.inner.lock().expect("clipboard lock poisoned") = Some(payload.clone());
        Ok(())
    }
}

/// Windows clipboard. The Linux build uses [`MemoryClipboard`] instead.
#[cfg(windows)]
#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsClipboard;

#[cfg(windows)]
impl ClipboardStore for WindowsClipboard {
    fn set_payload(&self, payload: &ClipboardPayload) -> Result<(), MediaError> {
        crate::win::set_clipboard(payload)
    }
}

/// Put `paths` on `store` as both a text list and an `HDROP`.
///
/// # Errors
///
/// Returns an error when `paths` is empty or the store rejects the payload.
pub fn copy_paths(store: &dyn ClipboardStore, paths: &[PathBuf]) -> Result<(), MediaError> {
    if paths.is_empty() {
        return Err(MediaError::message("no paths to copy"));
    }
    store.set_payload(&clipboard_payload(paths))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("seiri-ops-{name}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn recycle_is_undoable_and_permanent_requires_the_token() {
        assert_eq!(
            delete_flags(DeleteMode::Recycle),
            DeleteFlags {
                allow_undo: true,
                permanent: false,
            }
        );
        assert!(delete_flags(DeleteMode::Permanent).permanent);
        let dir = temp_dir("keep");
        let file = dir.join("a.txt");
        fs::write(&file, b"keep").unwrap();
        let trash = TrashLayout::new(dir.join("trash"));
        let err = delete_paths(
            std::slice::from_ref(&file),
            DeleteMode::Permanent,
            None,
            &trash,
        )
        .unwrap_err();
        assert!(matches!(err, MediaError::PermanentNotConfirmed));
        assert_eq!(fs::read(&file).unwrap(), b"keep");

        #[cfg(not(windows))]
        {
            let report = delete_paths(
                std::slice::from_ref(&file),
                DeleteMode::Recycle,
                None,
                &trash,
            )
            .unwrap();
            assert_eq!(report.recycled, 1);
            assert!(!file.exists());
            let saved = fs::read_dir(trash.files_dir())
                .unwrap()
                .next()
                .unwrap()
                .unwrap();
            assert_eq!(fs::read(saved.path()).unwrap(), b"keep");
            let info = fs::read_dir(trash.info_dir())
                .unwrap()
                .next()
                .unwrap()
                .unwrap();
            let text = fs::read_to_string(info.path()).unwrap();
            assert!(text.contains(&file.display().to_string()));
        }

        let gone = dir.join("b.txt");
        fs::write(&gone, b"bye").unwrap();
        delete_paths(
            std::slice::from_ref(&gone),
            DeleteMode::Permanent,
            Some(ConfirmedPermanent::after_explicit_confirm()),
            &trash,
        )
        .unwrap();
        assert!(!gone.exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn clipboard_payload_is_a_wide_hdrop_and_memory_store_keeps_it() {
        let payload = clipboard_payload(&[Path::new("C:/photos/a.jpg"), Path::new("D:/b.png")]);
        assert!(payload.text.contains("a.jpg"));
        assert_eq!(&payload.hdrop[..4], &20u32.to_le_bytes());
        assert_eq!(&payload.hdrop[16..20], &1i32.to_le_bytes());
        let store = MemoryClipboard::new();
        copy_paths(
            &store,
            &[PathBuf::from("C:/photos/a.jpg"), PathBuf::from("D:/b.png")],
        )
        .unwrap();
        assert_eq!(store.current().unwrap().text, payload.text);
        assert!(copy_paths(&store, &[]).is_err());
    }

    #[test]
    fn launch_commands_name_the_platform_tool_and_run_launch_runs() {
        let reveal = reveal_launch(Path::new("/library/a.jpg"));
        let open = open_launch(Path::new("/library/a.jpg"));
        #[cfg(windows)]
        {
            assert_eq!(reveal.program, "explorer");
            assert!(reveal.args[0].contains("a.jpg"));
            assert_eq!(open.program, "cmd");
        }
        #[cfg(not(windows))]
        {
            assert_eq!(reveal.program, "xdg-open");
            assert_eq!(reveal.args, vec!["/library".to_string()]);
            assert_eq!(open.args, vec!["/library/a.jpg".to_string()]);
        }
        let dir = temp_dir("launch");
        let marker = dir.join("ran.txt");
        #[cfg(unix)]
        {
            let script = dir.join("mark.sh");
            fs::write(
                &script,
                format!("#!/bin/sh\nprintf ran > '{}'\n", marker.display()),
            )
            .unwrap();
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
            run_launch(&Launch {
                program: script.display().to_string(),
                args: Vec::new(),
            })
            .unwrap();
        }
        #[cfg(windows)]
        {
            run_launch(&Launch {
                program: "cmd".to_string(),
                args: vec!["/c".to_string(), format!("echo ran> {}", marker.display())],
            })
            .unwrap();
        }
        assert_eq!(fs::read_to_string(&marker).unwrap().trim(), "ran");
        let missing = run_launch(&Launch {
            program: dir.join("missing-bin").display().to_string(),
            args: Vec::new(),
        });
        assert!(missing.is_err());
        let _ = fs::remove_dir_all(dir);
    }
}
