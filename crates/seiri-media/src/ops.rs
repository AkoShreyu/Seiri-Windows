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
    if paths.is_empty() {
        return Ok(DeleteReport::default());
    }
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
        if !path.is_file() && !path.is_dir() {
            return Err(MediaError::message(format!(
                "{} is neither a file nor a directory",
                path.display()
            )));
        }
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "item".to_string());
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let stored = format!("{stamp}-{name}");
        let dest = trash.files_dir().join(&stored);
        if path.is_dir() {
            fs::rename(path, &dest).or_else(|_| {
                copy_dir_all(path, &dest)?;
                fs::remove_dir_all(path)?;
                Ok::<(), std::io::Error>(())
            })?;
        } else {
            fs::rename(path, &dest).or_else(|_| {
                fs::copy(path, &dest)?;
                fs::remove_file(path)?;
                Ok::<(), std::io::Error>(())
            })?;
        }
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

#[cfg(not(windows))]
fn copy_dir_all(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        if ty.is_dir() {
            copy_dir_all(&entry.path(), &dst.join(entry.file_name()))?;
        } else {
            fs::copy(entry.path(), dst.join(entry.file_name()))?;
        }
    }
    Ok(())
}

/// Collect existing media file paths and any matching adjacent `.txt` and `.seiri.json` sidecars,
/// deduplicated and stripped of Windows `\\?\` verbatim prefixes.
#[must_use]
pub fn collect_media_and_sidecar_paths(media_paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(media_paths.len() * 3);
    for raw in media_paths {
        let clean = seiri_core::strip_verbatim_path(raw);
        if clean.is_file() && seen.insert(clean.clone()) {
            out.push(clean.clone());
        }
        let low = clean
            .file_name()
            .and_then(|n| n.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if low.ends_with(".txt") || low.ends_with(".seiri.json") {
            continue;
        }
        let txt_sidecar = crate::sidecar_path_for(&clean);
        if txt_sidecar != clean && txt_sidecar.is_file() && seen.insert(txt_sidecar.clone()) {
            out.push(txt_sidecar);
        }
        let json_sidecar = crate::seiri_sidecar_path_for(&clean);
        if json_sidecar != clean && json_sidecar.is_file() && seen.insert(json_sidecar.clone()) {
            out.push(json_sidecar);
        }
    }
    out
}

/// Move media files and any matching `.txt` sidecars to the Recycle Bin (`DeleteMode::Recycle`).
///
/// This helper never performs permanent deletion.
///
/// # Errors
///
/// Returns [`MediaError`] if recycling fails.
pub fn recycle_media_with_sidecars(
    media_paths: &[PathBuf],
    trash: &TrashLayout,
) -> Result<DeleteReport, MediaError> {
    let targets = collect_media_and_sidecar_paths(media_paths);
    let mut total = DeleteReport::default();
    for chunk in targets.chunks(100) {
        let report = delete_paths(chunk, DeleteMode::Recycle, None, trash)?;
        total.recycled += report.recycled;
        total.deleted += report.deleted;
    }
    Ok(total)
}

/// Move verified empty directories to the Recycle Bin (`DeleteMode::Recycle`).
///
/// Skips any directory that still contains files anywhere in its subtree so non-empty folders
/// are never swept accidentally. Never performs permanent deletion.
///
/// # Errors
///
/// Returns [`MediaError`] if recycling fails.
pub fn recycle_empty_directories(
    dirs: &[PathBuf],
    trash: &TrashLayout,
) -> Result<DeleteReport, MediaError> {
    let mut seen = std::collections::HashSet::new();
    let mut targets = Vec::new();
    for raw in dirs {
        let clean = seiri_core::strip_verbatim_path(raw);
        if clean.is_dir()
            && crate::cleanup::is_dir_subtree_empty(&clean)
            && seen.insert(clean.clone())
        {
            targets.push(clean);
        }
    }
    let mut total = DeleteReport::default();
    for chunk in targets.chunks(100) {
        let report = delete_paths(chunk, DeleteMode::Recycle, None, trash)?;
        total.recycled += report.recycled;
        total.deleted += report.deleted;
    }
    Ok(total)
}

/// A program invocation for reveal or open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub program: String,
    pub args: Vec<String>,
}

/// Which program should reveal a filesystem folder.
///
/// Used by the Windows reveal path. Linux tests cover the decision logic.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderHandler {
    /// Stock Windows Explorer. Select the file with the shell, not `explorer.exe /select`.
    WindowsExplorer,
    /// RustyFiles (installed app or the Store `rustyfiles-open.exe` launcher).
    RustyFiles { executable: String },
    /// Some other default folder handler. Open the folder through the shell.
    Other { executable: String },
}

/// First executable token of a registry shell command.
///
/// Quoted paths keep their spaces. The rest of the command (`"%1"`, `/idlist`) is ignored.
#[cfg_attr(not(windows), allow(dead_code))]
#[must_use]
pub fn command_executable(command: &str) -> Option<String> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return None;
    }
    let token = if let Some(rest) = trimmed.strip_prefix('"') {
        let end = rest.find('"').unwrap_or(rest.len());
        &rest[..end]
    } else {
        trimmed.split_whitespace().next().unwrap_or("")
    };
    let token = token.trim();
    (!token.is_empty()).then(|| token.to_string())
}

fn program_file_name(path: &str) -> &str {
    // Registry commands are Windows paths. `Path::file_name` only splits on `\`
    // when this code runs on Windows, so tests and any non-Windows caller would
    // treat `C:\Windows\explorer.exe` as a third-party program.
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

#[cfg_attr(not(windows), allow(dead_code))]
fn is_rustyfiles_executable(path: &str) -> bool {
    let name = program_file_name(path);
    name.eq_ignore_ascii_case("rustyfiles.exe") || name.eq_ignore_ascii_case("rustyfiles-open.exe")
}

fn is_explorer_program(program: &str) -> bool {
    let name = program_file_name(program);
    name.eq_ignore_ascii_case("explorer") || name.eq_ignore_ascii_case("explorer.exe")
}

/// Pick a reveal target from the effective `Folder` / `Directory` shell commands.
///
/// `directory` is preferred for filesystem folders. RustyFiles wins if any of the
/// three commands names it, so reveal never starts `explorer.exe` first.
#[cfg_attr(not(windows), allow(dead_code))]
#[must_use]
pub fn classify_folder_commands(
    open: Option<&str>,
    explore: Option<&str>,
    directory: Option<&str>,
) -> FolderHandler {
    for command in [directory, open, explore].into_iter().flatten() {
        if let Some(executable) = command_executable(command)
            && is_rustyfiles_executable(&executable)
        {
            return FolderHandler::RustyFiles { executable };
        }
    }
    match directory.or(open).or(explore).and_then(command_executable) {
        Some(executable) if is_explorer_program(&executable) => FolderHandler::WindowsExplorer,
        Some(executable) => FolderHandler::Other { executable },
        None => FolderHandler::WindowsExplorer,
    }
}

/// One argv element RustyFiles understands (`/select,<path>`).
///
/// The path is not passed through `cmd.exe`. Verbatim `\\?\` prefixes are removed
/// so both the app and the Store launcher receive a normal path.
#[cfg_attr(not(windows), allow(dead_code))]
#[must_use]
pub fn reveal_select_arg(path: &Path) -> String {
    format!("/select,{}", seiri_core::display_path(path))
}

/// Whether a finished process should be reported as a reveal failure.
///
/// `explorer.exe` returns exit code 1 after a successful `/select` launch.
#[must_use]
pub fn command_exit_is_error(program: &str, code: Option<i32>) -> bool {
    match code {
        Some(0) => false,
        Some(1) if is_explorer_program(program) => false,
        _ => true,
    }
}

/// Command that shows `path` in the system file manager.
///
/// On Windows, [`reveal_path`] does not run this. It picks RustyFiles, another
/// folder handler, or Explorer itself. This helper remains for callers that
/// want the raw `explorer /select` invocation.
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
    if command_exit_is_error(&launch.program, status.code()) {
        Err(MediaError::message(format!(
            "{} exited {status}",
            launch.program
        )))
    } else {
        Ok(())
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

/// Build a 40-byte `BITMAPINFOHEADER` + bottom-up 32bpp BGRA `CF_DIB` payload.
///
/// # Errors
///
/// Returns an error if dimensions are zero or `top_down_bgra.len() != width * height * 4`.
pub fn build_dib_v3_bgra(
    width: u32,
    height: u32,
    top_down_bgra: &[u8],
) -> Result<Vec<u8>, MediaError> {
    let w = i32::try_from(width).map_err(|_| MediaError::message("image width exceeds i32"))?;
    let h = i32::try_from(height).map_err(|_| MediaError::message("image height exceeds i32"))?;
    if w <= 0 || h <= 0 {
        return Err(MediaError::message("cannot copy an empty image"));
    }
    let stride = (width as usize)
        .checked_mul(4)
        .ok_or_else(|| MediaError::message("image stride overflow"))?;
    let pixel_bytes = stride
        .checked_mul(height as usize)
        .ok_or_else(|| MediaError::message("image byte size overflow"))?;
    if top_down_bgra.len() != pixel_bytes {
        return Err(MediaError::message(format!(
            "unexpected pixel buffer size {} for {width}x{height}",
            top_down_bgra.len()
        )));
    }
    let image_size = u32::try_from(pixel_bytes)
        .map_err(|_| MediaError::message("image too large for CF_DIB"))?;
    let mut dib = Vec::with_capacity(40 + pixel_bytes);
    dib.extend_from_slice(&40u32.to_le_bytes()); // biSize
    dib.extend_from_slice(&w.to_le_bytes()); // biWidth
    dib.extend_from_slice(&h.to_le_bytes()); // biHeight (>0 = bottom-up)
    dib.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    dib.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
    dib.extend_from_slice(&0u32.to_le_bytes()); // biCompression = BI_RGB
    dib.extend_from_slice(&image_size.to_le_bytes()); // biSizeImage
    dib.extend_from_slice(&0i32.to_le_bytes()); // biXPelsPerMeter
    dib.extend_from_slice(&0i32.to_le_bytes()); // biYPelsPerMeter
    dib.extend_from_slice(&0u32.to_le_bytes()); // biClrUsed
    dib.extend_from_slice(&0u32.to_le_bytes()); // biClrImportant
    for y in (0..height as usize).rev() {
        let start = y * stride;
        dib.extend_from_slice(&top_down_bgra[start..start + stride]);
    }
    Ok(dib)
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

/// Copy a single image (as `CF_DIB` bitmap + `CF_HDROP`) or files (`CF_HDROP`) to
/// the system clipboard. Returns `Ok(true)` when an image bitmap was placed on the clipboard.
///
/// # Errors
///
/// Returns an error when `paths` is empty or decoding/clipboard fails.
pub fn copy_media_items(paths: &[PathBuf]) -> Result<bool, MediaError> {
    if paths.is_empty() {
        return Err(MediaError::message("no paths to copy"));
    }
    #[cfg(windows)]
    {
        crate::win::copy_media_clipboard(paths)
    }
    #[cfg(not(windows))]
    {
        let store = MemoryClipboard::new();
        copy_paths(&store, paths)?;
        Ok(false)
    }
}

/// Copy plain text (e.g. a file path) to the system clipboard.
///
/// # Errors
///
/// Returns an error when the clipboard cannot be updated.
pub fn copy_text_to_clipboard(text: &str) -> Result<(), MediaError> {
    #[cfg(windows)]
    {
        crate::win::set_clipboard_text(text)
    }
    #[cfg(not(windows))]
    {
        let _ = text;
        Ok(())
    }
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
    fn dib_v3_header_and_bottom_up_scanlines_match_win32_spec() {
        // 2x2 top-down BGRA: row 0 = blue/green, row 1 = red/white
        let top_down = vec![
            255, 0, 0, 255, 0, 255, 0, 255, // row 0 (top)
            0, 0, 255, 255, 255, 255, 255, 255, // row 1 (bottom)
        ];
        let dib = build_dib_v3_bgra(2, 2, &top_down).unwrap();
        assert_eq!(dib.len(), 40 + 16);
        assert_eq!(&dib[..4], &40u32.to_le_bytes()); // biSize
        assert_eq!(&dib[4..8], &2i32.to_le_bytes()); // biWidth
        assert_eq!(&dib[8..12], &2i32.to_le_bytes()); // biHeight positive = bottom-up
        assert_eq!(&dib[12..14], &1u16.to_le_bytes()); // biPlanes
        assert_eq!(&dib[14..16], &32u16.to_le_bytes()); // biBitCount
        assert_eq!(&dib[16..20], &0u32.to_le_bytes()); // BI_RGB
        assert_eq!(&dib[20..24], &16u32.to_le_bytes()); // biSizeImage
        // Bottom row must appear first in DIB pixel data
        assert_eq!(&dib[40..48], &top_down[8..16]);
        assert_eq!(&dib[48..56], &top_down[0..8]);
        assert!(build_dib_v3_bgra(0, 2, &[]).is_err());
        assert!(build_dib_v3_bgra(2, 2, &[0; 4]).is_err());
    }

    #[test]
    fn folder_handler_detects_rustyfiles_explorer_and_other_managers() {
        assert_eq!(
            classify_folder_commands(None, None, None),
            FolderHandler::WindowsExplorer
        );
        assert_eq!(
            classify_folder_commands(Some(r"C:\Windows\explorer.exe"), None, None),
            FolderHandler::WindowsExplorer
        );
        assert_eq!(
            classify_folder_commands(
                Some(r#"C:\Windows\explorer.exe /idlist,%I,%L"#),
                None,
                Some(r#"%SystemRoot%\explorer.exe"#),
            ),
            FolderHandler::WindowsExplorer
        );
        let rusty = r#""C:\Program Files\RustyFiles\rustyfiles.exe" "%1""#;
        assert_eq!(
            classify_folder_commands(Some(rusty), Some(rusty), Some(rusty)),
            FolderHandler::RustyFiles {
                executable: r"C:\Program Files\RustyFiles\rustyfiles.exe".to_string(),
            }
        );
        let store = r#""C:\Users\A\AppData\Local\rustyfiles\store\rustyfiles-open.exe" "%1""#;
        assert_eq!(
            classify_folder_commands(Some(r"C:\Windows\explorer.exe"), None, Some(store)),
            FolderHandler::RustyFiles {
                executable: r"C:\Users\A\AppData\Local\rustyfiles\store\rustyfiles-open.exe"
                    .to_string(),
            }
        );
        assert_eq!(
            classify_folder_commands(
                Some(r"C:\Windows\explorer.exe"),
                None,
                Some(r#""D:\Tools\Total Commander\TOTALCMD64.EXE" "%1""#),
            ),
            FolderHandler::Other {
                executable: r"D:\Tools\Total Commander\TOTALCMD64.EXE".to_string(),
            }
        );
        assert_eq!(command_executable(""), None);
        assert_eq!(command_executable("   "), None);
    }

    #[test]
    fn reveal_select_arg_keeps_spaces_unicode_unc_and_strips_verbatim() {
        assert_eq!(
            reveal_select_arg(Path::new(r"C:\Users\A B\clip.mp4")),
            r"/select,C:\Users\A B\clip.mp4"
        );
        assert_eq!(
            reveal_select_arg(Path::new(r"\\?\C:\Users\A B\動画.mp4")),
            r"/select,C:\Users\A B\動画.mp4"
        );
        assert_eq!(
            reveal_select_arg(Path::new(r"\\?\UNC\nas\media\a b.mp4")),
            r"/select,\\nas\media\a b.mp4"
        );
        assert!(!command_exit_is_error("explorer", Some(0)));
        assert!(!command_exit_is_error("explorer.exe", Some(1)));
        assert!(!command_exit_is_error(r"C:\Windows\explorer.exe", Some(1)));
        assert!(command_exit_is_error("explorer", Some(2)));
        assert!(command_exit_is_error("xdg-open", Some(1)));
        assert!(command_exit_is_error("explorer", None));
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

    #[test]
    fn collect_media_and_sidecar_paths_pairs_existing_txt_and_seiri_json_sidecars() {
        let dir = temp_dir("sidecar-pair");
        let img1 = dir.join("a.png");
        let txt1 = dir.join("a.txt");
        let json1 = dir.join("a.seiri.json");
        let img2 = dir.join("b.jpg");
        fs::write(&img1, b"png").unwrap();
        fs::write(&txt1, b"1girl, solo").unwrap();
        fs::write(&json1, b"{\"version\":1}").unwrap();
        fs::write(&img2, b"jpg").unwrap();

        let collected = collect_media_and_sidecar_paths(&[img1.clone(), img2.clone()]);
        assert_eq!(collected.len(), 4);
        assert!(collected.contains(&img1));
        assert!(collected.contains(&txt1));
        assert!(collected.contains(&json1));
        assert!(collected.contains(&img2));

        let trash = TrashLayout::new(dir.join("trash"));
        let report = recycle_media_with_sidecars(&[img1.clone(), img2.clone()], &trash).unwrap();
        assert_eq!(report.recycled, 4);
        assert_eq!(report.deleted, 0);
        assert!(!img1.exists());
        assert!(!txt1.exists());
        assert!(!json1.exists());
        assert!(!img2.exists());

        let _ = fs::remove_dir_all(dir);
    }
}
