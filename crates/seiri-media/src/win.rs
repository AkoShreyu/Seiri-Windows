//! Windows Shell, WIC, Recycle Bin, and clipboard. Compiled only on Windows.

#![expect(
    unsafe_code,
    reason = "Win32, WIC, and shell calls have no safe wrapper; each block documents the invariant"
)]

use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::time::Duration;

use windows::Win32::Foundation::{FILETIME, GlobalFree, HANDLE};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DIBSECTION, DeleteObject, GetDC,
    GetDIBits, GetObjectW, HGDIOBJ, ReleaseDC,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FIND_FIRST_EX_LARGE_FETCH, FindClose,
    FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW, FindNextFileW, WIN32_FIND_DATAW,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_HDROP;
use windows::Win32::System::Registry::{
    HKEY_CLASSES_ROOT, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegGetValueW,
};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
};
use windows::Win32::UI::Shell::{
    FILEOPERATION_FLAGS, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
    FOFX_RECYCLEONDELETE, FileOperation, IFileOperation, ILClone, ILFindLastID, ILFree,
    ILRemoveLastID, IShellItem, IShellItemImageFactory, SEE_MASK_FLAG_NO_UI, SEE_MASK_HMONITOR,
    SEE_MASK_INVOKEIDLIST, SEE_MASK_NOASYNC, SHCreateItemFromParsingName, SHELLEXECUTEINFOW,
    SHELLEXECUTEINFOW_0, SHOpenFolderAndSelectItems, SHParseDisplayName, SIIGBF,
    SIIGBF_BIGGERSIZEOK, SIIGBF_RESIZETOFIT, SIIGBF_THUMBNAILONLY, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{Interface, PCWSTR};

use crate::error::MediaError;
use crate::ops::ClipboardPayload;
use crate::thumb::RgbaThumb;
use crate::walk::{Walked, file_record};

pub fn lower_thread_priority() {
    // SAFETY: GetCurrentThread returns a pseudo-handle that SetThreadPriority accepts
    // and that must not be closed. BELOW_NORMAL only changes this thread's priority.
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

pub fn walk_tree_with_progress(
    library_root: &Path,
    start: &Path,
    on_discovered: &mut dyn FnMut(usize),
) -> Result<Walked, MediaError> {
    let mut walked = Walked::default();
    walk_dir(library_root, start, &mut walked, true, on_discovered)?;
    on_discovered(walked.files.len());
    Ok(walked)
}

fn walk_dir(
    library_root: &Path,
    dir: &Path,
    walked: &mut Walked,
    is_root: bool,
    on_discovered: &mut dyn FnMut(usize),
) -> Result<(), MediaError> {
    let pattern = wide_pattern(dir);
    let mut data = WIN32_FIND_DATAW::default();
    // SAFETY: pattern is NUL-terminated. `data` is a valid WIN32_FIND_DATAW out-parameter.
    // The returned handle is closed before this function returns.
    let handle = unsafe {
        FindFirstFileExW(
            PCWSTR(pattern.as_ptr()),
            FindExInfoBasic,
            &mut data as *mut _ as *mut _,
            FindExSearchNameMatch,
            None,
            FIND_FIRST_EX_LARGE_FETCH,
        )
    };
    let handle = match handle {
        Ok(handle) => handle,
        Err(err) => {
            if is_root {
                return Err(MediaError::message(format!("{}: {err}", dir.display())));
            }
            walked.errors.push(format!("{}: {err}", dir.display()));
            return Ok(());
        }
    };
    let mut subdirs = Vec::new();
    loop {
        let name = wide_name(&data.cFileName);
        if name != "." && name != ".." {
            let absolute = dir.join(&name);
            let attributes = data.dwFileAttributes;
            let is_dir = attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
            let is_reparse = attributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0;
            if is_dir && !is_reparse && crate::walk::should_descend(&name, false) {
                subdirs.push(absolute);
            } else if !is_dir && !is_reparse {
                let size = (u64::from(data.nFileSizeHigh) << 32) | u64::from(data.nFileSizeLow);
                if let Some(file) = file_record(
                    library_root,
                    &absolute,
                    size,
                    filetime_to_system(data.ftLastWriteTime),
                ) {
                    walked.files.push(file);
                    if walked.files.len().is_multiple_of(64) {
                        on_discovered(walked.files.len());
                    }
                }
            }
        }
        // SAFETY: `handle` is the open find handle and `data` is still valid.
        if unsafe { FindNextFileW(handle, &mut data) }.is_err() {
            break;
        }
    }
    // SAFETY: `handle` came from FindFirstFileExW and has not been closed.
    unsafe {
        let _ = FindClose(handle);
    }
    for sub in subdirs {
        walk_dir(library_root, &sub, walked, false, on_discovered)?;
    }
    Ok(())
}

/// How long `IShellItemImageFactory::GetImage` may run before the worker moves on.
/// A video thumbnail provider that never returns must not stall the pool.
const SHELL_THUMB_LIMIT: Duration = Duration::from_secs(3);

/// Calls that were given up on and have not come back. Each one keeps a thread
/// that cannot be cancelled, so two is the stop.
const SHELL_GIVEN_UP_LIMIT: usize = 2;

const SHELL_RUNNING: u8 = 0;
const SHELL_GIVEN_UP: u8 = 1;
const SHELL_BACK: u8 = 2;

static SHELL_GIVEN_UP_OUT: AtomicUsize = AtomicUsize::new(0);

pub fn shell_thumbnail(path: &Path, edge: u32) -> Result<RgbaThumb, MediaError> {
    if SHELL_GIVEN_UP_OUT.load(Ordering::SeqCst) >= SHELL_GIVEN_UP_LIMIT {
        return Err(MediaError::message(
            "shell thumbnail skipped; earlier calls did not return",
        ));
    }
    let path = path.to_path_buf();
    let (tx, rx) = std::sync::mpsc::channel();
    let state = Arc::new(AtomicU8::new(SHELL_RUNNING));
    let thread_state = Arc::clone(&state);
    let spawned = std::thread::Builder::new()
        .name("seiri-shell-thumb".to_string())
        .spawn(move || {
            let _finish = ShellFinish(thread_state);
            let result = shell_thumbnail_sta(&path, edge);
            let _ = tx.send(result);
        });
    let handle = match spawned {
        Ok(handle) => handle,
        Err(err) => {
            return Err(MediaError::message(format!(
                "shell thumbnail thread: {err}"
            )));
        }
    };
    match rx.recv_timeout(SHELL_THUMB_LIMIT) {
        Ok(result) => {
            let _ = handle.join();
            result
        }
        Err(_) => {
            if state
                .compare_exchange(
                    SHELL_RUNNING,
                    SHELL_GIVEN_UP,
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                )
                .is_ok()
            {
                SHELL_GIVEN_UP_OUT.fetch_add(1, Ordering::SeqCst);
                // Detach. Joining would pin the thumbnail worker to a provider
                // that has already missed the limit.
                drop(handle);
                Err(MediaError::message(
                    "shell thumbnail did not finish within 3s",
                ))
            } else if let Ok(result) = rx.recv() {
                let _ = handle.join();
                result
            } else {
                drop(handle);
                Err(MediaError::message("shell thumbnail thread stopped"))
            }
        }
    }
}

/// Clears a given-up Shell call when its thread ends, including on panic.
struct ShellFinish(Arc<AtomicU8>);

impl Drop for ShellFinish {
    fn drop(&mut self) {
        if self.0.swap(SHELL_BACK, Ordering::SeqCst) == SHELL_GIVEN_UP {
            SHELL_GIVEN_UP_OUT.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

fn shell_thumbnail_sta(path: &Path, edge: u32) -> Result<RgbaThumb, MediaError> {
    let wide = wide_path(path);
    // SAFETY: this thread has not initialized COM yet. STA is required:
    // GetImage from an MTA worker marshals to an STA and can wait forever
    // when nothing pumps messages. The bitmap is converted and deleted here
    // so no GDI object crosses threads.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None)
                .map_err(|err| MediaError::message(format!("shell item: {err}")))?;
        let edge = i32::try_from(edge.max(1)).unwrap_or(i32::MAX);
        let hbmp = factory
            .GetImage(
                windows::Win32::Foundation::SIZE { cx: edge, cy: edge },
                SIIGBF(SIIGBF_THUMBNAILONLY.0 | SIIGBF_RESIZETOFIT.0 | SIIGBF_BIGGERSIZEOK.0),
            )
            .map_err(|err| MediaError::message(format!("shell thumbnail: {err}")))?;
        let thumb = hbitmap_rgba(hbmp);
        let _ = DeleteObject(HGDIOBJ(hbmp.0));
        thumb
    }
}

pub fn wic_rgba(path: &Path, edge: u32) -> Result<RgbaThumb, MediaError> {
    let (width, height, pixels) = wic_pixels(path, Some(edge))?;
    Ok(RgbaThumb {
        width,
        height,
        pixels,
    })
}

pub fn wic_size(path: &Path) -> Result<(u32, u32), MediaError> {
    ensure_mta();
    let wide = wide_path(path);
    // SAFETY: `wide` is NUL-terminated. COM pointers drop with their Rust wrappers.
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(|err| MediaError::message(format!("wic factory: {err}")))?;
        let decoder = factory
            .CreateDecoderFromFilename(
                PCWSTR(wide.as_ptr()),
                None,
                windows::Win32::Foundation::GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )
            .map_err(|err| MediaError::message(format!("wic decoder: {err}")))?;
        let frame = decoder
            .GetFrame(0)
            .map_err(|err| MediaError::message(format!("wic frame: {err}")))?;
        let mut width = 0u32;
        let mut height = 0u32;
        frame
            .GetSize(&mut width, &mut height)
            .map_err(|err| MediaError::message(format!("wic size: {err}")))?;
        Ok((width, height))
    }
}

fn wic_pixels(path: &Path, edge: Option<u32>) -> Result<(u32, u32, Vec<u8>), MediaError> {
    let (width, height, bgra) = wic_bgra_pixels(path, edge)?;
    Ok((width, height, bgra_to_rgba(bgra)))
}

fn wic_bgra_pixels(path: &Path, edge: Option<u32>) -> Result<(u32, u32, Vec<u8>), MediaError> {
    ensure_mta();
    let wide = wide_path(path);
    // SAFETY: `wide` is NUL-terminated and the buffer passed to CopyPixels is exactly stride * height.
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(|err| MediaError::message(err.to_string()))?;
        let decoder = factory
            .CreateDecoderFromFilename(
                PCWSTR(wide.as_ptr()),
                None,
                windows::Win32::Foundation::GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )
            .map_err(|err| MediaError::message(err.to_string()))?;
        let frame = decoder
            .GetFrame(0)
            .map_err(|err| MediaError::message(err.to_string()))?;
        let mut src_w = 0u32;
        let mut src_h = 0u32;
        frame
            .GetSize(&mut src_w, &mut src_h)
            .map_err(|err| MediaError::message(err.to_string()))?;
        let converter = factory
            .CreateFormatConverter()
            .map_err(|err| MediaError::message(err.to_string()))?;
        converter
            .Initialize(
                &frame,
                &GUID_WICPixelFormat32bppBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .map_err(|err| MediaError::message(err.to_string()))?;
        let (width, height) = match edge {
            Some(edge) => crate::thumb::fit_size(src_w, src_h, edge),
            None => (src_w, src_h),
        };
        let source: windows::Win32::Graphics::Imaging::IWICBitmapSource =
            if (width, height) != (src_w, src_h) {
                let scaler = factory
                    .CreateBitmapScaler()
                    .map_err(|err| MediaError::message(err.to_string()))?;
                scaler
                    .Initialize(
                        &converter,
                        width,
                        height,
                        windows::Win32::Graphics::Imaging::WICBitmapInterpolationModeFant,
                    )
                    .map_err(|err| MediaError::message(err.to_string()))?;
                scaler
                    .cast()
                    .map_err(|err| MediaError::message(err.to_string()))?
            } else {
                converter
                    .cast()
                    .map_err(|err| MediaError::message(err.to_string()))?
            };
        let stride = width.saturating_mul(4);
        let mut bgra = vec![0u8; stride as usize * height as usize];
        source
            .CopyPixels(std::ptr::null(), stride, &mut bgra)
            .map_err(|err| MediaError::message(err.to_string()))?;
        Ok((width, height, bgra))
    }
}

pub fn recycle_to_bin(paths: &[PathBuf]) -> Result<(), MediaError> {
    let flags = crate::ops::delete_flags(crate::ops::DeleteMode::Recycle);
    if !flags.allow_undo || flags.permanent {
        return Err(MediaError::message("refusing a recycle without undo"));
    }
    let paths = paths.to_vec();
    let (tx, rx) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let result = recycle_on_sta(&paths);
        let _ = tx.send(result);
    });
    match rx.recv_timeout(Duration::from_secs(8)) {
        Ok(result) => {
            let _ = worker.join();
            result
        }
        Err(_) => Err(MediaError::message(
            "recycle bin did not finish within 8s; the file was not permanently deleted",
        )),
    }
}

fn recycle_on_sta(paths: &[PathBuf]) -> Result<(), MediaError> {
    // SAFETY: CoInitializeEx is process/thread local. IFileOperation is created and used
    // on this STA thread, then released when `op` drops. Flags include ALLOWUNDO so the
    // shell moves the file to the Recycle Bin instead of unlinking it.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)
            .map_err(|err| MediaError::message(format!("file operation: {err}")))?;
        let flags = FOF_ALLOWUNDO.0
            | FOF_NOCONFIRMATION.0
            | FOF_NOERRORUI.0
            | FOF_SILENT.0
            | FOFX_RECYCLEONDELETE.0;
        op.SetOperationFlags(FILEOPERATION_FLAGS(flags))
            .map_err(|err| MediaError::message(err.to_string()))?;
        for path in paths {
            let wide = wide_path(path);
            let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None)
                .map_err(|err| MediaError::message(format!("{}: {err}", path.display())))?;
            op.DeleteItem(&item, None)
                .map_err(|err| MediaError::message(err.to_string()))?;
        }
        op.PerformOperations()
            .map_err(|err| MediaError::message(format!("recycle: {err}")))?;
    }
    Ok(())
}

pub fn reveal_in_explorer(path: &Path) -> Result<(), MediaError> {
    let clean = seiri_core::strip_verbatim_path(path);
    if !clean.exists() {
        return Err(MediaError::message(format!(
            "cannot reveal missing path: {}",
            clean.display()
        )));
    }
    let open = reg_default_value(r"Folder\shell\open\command");
    let explore = reg_default_value(r"Folder\shell\explore\command");
    let directory = reg_default_value(r"Directory\shell\open\command");
    match crate::ops::classify_folder_commands(
        open.as_deref(),
        explore.as_deref(),
        directory.as_deref(),
    ) {
        crate::ops::FolderHandler::RustyFiles { executable } => {
            launch_rustyfiles(Path::new(&executable), &clean)
        }
        crate::ops::FolderHandler::Other { .. } => shell_open_folder(&containing_folder(&clean)),
        crate::ops::FolderHandler::WindowsExplorer => select_with_explorer(&clean),
    }
}

fn containing_folder(path: &Path) -> PathBuf {
    if path.is_dir() {
        path.to_path_buf()
    } else {
        path.parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(path)
            .to_path_buf()
    }
}

fn reg_default_value(subkey: &str) -> Option<String> {
    let key = wide_path(Path::new(subkey));
    let mut buf = vec![0u16; 2048];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: `key` is NUL-terminated UTF-16. `buf` is writable and `len` is its byte size.
    // A null value name reads the key's default string, expanding REG_EXPAND_SZ.
    let ok = unsafe {
        RegGetValueW(
            HKEY_CLASSES_ROOT,
            PCWSTR(key.as_ptr()),
            PCWSTR::null(),
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut len),
        )
        .ok()
        .is_ok()
    };
    if !ok {
        return None;
    }
    let end = buf.iter().position(|&unit| unit == 0).unwrap_or(buf.len());
    let text = String::from_utf16_lossy(&buf[..end]);
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

fn launch_rustyfiles(executable: &Path, path: &Path) -> Result<(), MediaError> {
    std::process::Command::new(executable)
        .arg(crate::ops::reveal_select_arg(path))
        .spawn()
        .map(|_| ())
        .map_err(|err| {
            MediaError::message(format!("failed to launch {}: {err}", executable.display()))
        })
}

fn shell_open_folder(folder: &Path) -> Result<(), MediaError> {
    let folder_w = wide_path(folder);
    // SAFETY: COM is initialized for this thread. `folder_w` stays alive for the call.
    // SEE_MASK_NOASYNC waits until the handler starts, not until that process exits.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpVerb: PCWSTR::null(),
            lpFile: PCWSTR(folder_w.as_ptr()),
            lpParameters: PCWSTR::null(),
            lpDirectory: PCWSTR::null(),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        ShellExecuteExW(&mut info).map_err(|err| {
            MediaError::message(format!("failed to open folder {}: {err}", folder.display()))
        })?;
    }
    Ok(())
}

fn select_with_explorer(path: &Path) -> Result<(), MediaError> {
    if shell_select_items(path).is_ok() {
        return Ok(());
    }
    // Do not wait. explorer.exe returns exit code 1 even when the folder opened.
    std::process::Command::new("explorer")
        .arg(crate::ops::reveal_select_arg(path))
        .spawn()
        .map(|_| ())
        .map_err(|err| MediaError::message(format!("failed to launch explorer: {err}")))
}

fn shell_select_items(path: &Path) -> Result<(), MediaError> {
    // SAFETY: PIDLs from SHParseDisplayName and ILClone are freed with ILFree on every path.
    // ILFindLastID borrows the full PIDL and is not freed on its own.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let wide = wide_path(path);
        let mut full = std::ptr::null_mut();
        SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut full, 0, None)
            .map_err(|err| MediaError::message(format!("shell path: {err}")))?;
        if full.is_null() {
            return Err(MediaError::message("shell did not return an item id"));
        }
        let folder = ILClone(full);
        if folder.is_null() {
            ILFree(Some(full));
            return Err(MediaError::message("shell could not clone the item id"));
        }
        let result = if ILRemoveLastID(Some(folder)).as_bool() {
            let child = ILFindLastID(full);
            if child.is_null() {
                Err(MediaError::message("shell item has no name"))
            } else {
                SHOpenFolderAndSelectItems(folder, Some(&[child as *const _]), 0)
                    .map_err(|err| MediaError::message(format!("select in explorer: {err}")))
            }
        } else {
            SHOpenFolderAndSelectItems(full, None, 0)
                .map_err(|err| MediaError::message(format!("open in explorer: {err}")))
        };
        ILFree(Some(folder));
        ILFree(Some(full));
        result
    }
}

/// Normalize a path so Win32 shell handlers (such as Windows Photos) receive a
/// clean non-verbatim path (`\\?\` stripped, `\\?\UNC\` -> `\\`), enabling Prev/Next
/// folder enumeration.
#[must_use]
pub fn openable_path(path: &Path) -> PathBuf {
    let clean = seiri_core::strip_verbatim_path(path);
    let has_trailing_dot_or_space = clean.components().any(|c| {
        matches!(c, std::path::Component::Normal(name) if {
            let s = name.to_string_lossy();
            s != "." && s != ".." && (s.ends_with('.') || s.ends_with(' '))
        })
    });
    if !has_trailing_dot_or_space {
        return clean;
    }
    use windows::Win32::Storage::FileSystem::GetShortPathNameW;
    let verbatim = if clean.to_string_lossy().starts_with(r"\\") {
        format!(
            r"\\?\UNC\{}",
            clean.to_string_lossy().trim_start_matches(r"\\")
        )
    } else {
        format!(r"\\?\{}", clean.display())
    };
    let verbatim_w: Vec<u16> = verbatim.encode_utf16().chain(std::iter::once(0)).collect();
    let mut buf = vec![0u16; verbatim_w.len().max(260)];
    // SAFETY: `verbatim_w` is NUL-terminated UTF-16 and `buf` is a writable UTF-16 slice.
    let len = unsafe { GetShortPathNameW(PCWSTR(verbatim_w.as_ptr()), Some(&mut buf)) } as usize;
    if len > 0 && len < buf.len() {
        let short = String::from_utf16_lossy(&buf[..len]);
        return PathBuf::from(seiri_core::strip_verbatim_str(&short));
    }
    clean
}

fn launch_monitor() -> (u32, SHELLEXECUTEINFOW_0) {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromPoint};
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut pt = POINT::default();
    // SAFETY: plain pointer/monitor query.
    let mon = unsafe {
        if GetCursorPos(&mut pt).is_err() {
            return (0, SHELLEXECUTEINFOW_0::default());
        }
        MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST)
    };
    if mon.is_invalid() {
        return (0, SHELLEXECUTEINFOW_0::default());
    }
    (
        SEE_MASK_HMONITOR,
        SHELLEXECUTEINFOW_0 {
            hMonitor: HANDLE(mon.0),
        },
    )
}

pub fn open_with_default(path: &Path) -> Result<(), MediaError> {
    let clean = openable_path(path);
    if clean.exists() {
        if crate::win_open::opens_in_photos(&clean) {
            if crate::win_open::invoke_default_sorted(&clean, "System.ItemNameDisplay", true)
                .is_ok()
            {
                return Ok(());
            }
            if crate::win_open::launch_with_neighbours_helper(
                &clean,
                "System.ItemNameDisplay",
                true,
            )
            .is_ok()
            {
                return Ok(());
            }
        } else if crate::win_open::opens_in_packaged_app(&clean)
            && crate::win_open::launch_with_neighbours_helper(
                &clean,
                "System.ItemNameDisplay",
                true,
            )
            .is_ok()
        {
            return Ok(());
        }
    }
    let file_w = wide_path(&clean);
    let dir_w = clean
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(wide_path);
    let (mon_mask, monitor) = launch_monitor();
    // SAFETY: STA COM + `ShellExecuteExW` with NUL-terminated UTF-16 buffers (`file_w`,
    // `dir_w`) kept alive across the call. `SEE_MASK_INVOKEIDLIST` with a non-verbatim
    // path and parent `lpDirectory` lets Windows Photos enumerate sibling folder items
    // for Prev/Next navigation.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: mon_mask | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI | SEE_MASK_INVOKEIDLIST,
            lpVerb: PCWSTR::null(),
            lpFile: PCWSTR(file_w.as_ptr()),
            lpParameters: PCWSTR::null(),
            lpDirectory: dir_w
                .as_ref()
                .map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr())),
            nShow: SW_SHOWNORMAL.0,
            Anonymous: monitor,
            ..Default::default()
        };
        ShellExecuteExW(&mut info).map_err(|err| {
            MediaError::message(format!(
                "ShellExecuteExW failed for {}: {err}",
                clean.display()
            ))
        })?;
    }
    Ok(())
}

fn decode_image_bgra_full(path: &Path) -> Result<(u32, u32, Vec<u8>), MediaError> {
    if let Ok(decoded) = wic_bgra_pixels(path, None) {
        return Ok(decoded);
    }
    let dyn_img = if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("qoi"))
    {
        let bytes = std::fs::read(path)?;
        let (header, rgba) = qoi::decode_to_vec(&bytes)
            .map_err(|err| MediaError::message(format!("qoi decode: {err}")))?;
        return Ok((header.width, header.height, rgba_to_bgra(rgba)));
    } else {
        image::ImageReader::open(path)?
            .with_guessed_format()?
            .decode()
            .map_err(|err| MediaError::message(format!("image decode: {err}")))?
    };
    let rgba = dyn_img.to_rgba8();
    let (w, h) = rgba.dimensions();
    Ok((w, h, rgba_to_bgra(rgba.into_raw())))
}

fn rgba_to_bgra(mut pixels: Vec<u8>) -> Vec<u8> {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    pixels
}

pub fn set_clipboard(payload: &ClipboardPayload) -> Result<(), MediaError> {
    set_clipboard_formats(&payload.hdrop, None)
}

/// Copy a single image (as `CF_DIB` bitmap + `CF_HDROP`, without path text) or
/// multiple files / videos (`CF_HDROP` only) to the Windows clipboard.
pub fn copy_media_clipboard(paths: &[PathBuf]) -> Result<bool, MediaError> {
    if paths.is_empty() {
        return Err(MediaError::message("no paths to copy"));
    }
    let clean: Vec<PathBuf> = paths.iter().map(|p| openable_path(p)).collect();
    let payload = crate::ops::clipboard_payload(&clean);
    let is_single_image = clean.len() == 1
        && clean[0]
            .extension()
            .and_then(|e| e.to_str())
            .and_then(crate::classify_ext)
            == Some(seiri_core::MediaKind::Image);
    let dib = if is_single_image {
        let (w, h, bgra) = decode_image_bgra_full(&clean[0])?;
        Some(crate::ops::build_dib_v3_bgra(w, h, &bgra)?)
    } else {
        None
    };
    let copied_image = dib.is_some();
    set_clipboard_formats(&payload.hdrop, dib.as_deref())?;
    Ok(copied_image)
}

/// Copy plain UTF-16 text (`CF_UNICODETEXT`) to the Windows clipboard.
pub fn set_clipboard_text(text: &str) -> Result<(), MediaError> {
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard};
    use windows::Win32::System::Ole::CF_UNICODETEXT;
    let mut wide_bytes: Vec<u8> = text
        .encode_utf16()
        .flat_map(|unit| unit.to_le_bytes())
        .collect();
    wide_bytes.extend_from_slice(&0u16.to_le_bytes());
    // SAFETY: clipboard is opened, cleared, written, and closed synchronously on this thread.
    unsafe {
        OpenClipboard(None).map_err(|err| MediaError::message(format!("clipboard: {err}")))?;
        if EmptyClipboard().is_err() {
            let _ = CloseClipboard();
            return Err(MediaError::message("EmptyClipboard failed"));
        }
        let res = set_global(CF_UNICODETEXT.0 as u32, &wide_bytes);
        let _ = CloseClipboard();
        res
    }
}

fn set_clipboard_formats(hdrop: &[u8], dib: Option<&[u8]>) -> Result<(), MediaError> {
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard};
    use windows::Win32::System::Ole::CF_DIB;
    // SAFETY: the clipboard is opened and closed on this thread. On success the system
    // owns every allocated HGLOBAL. On failure any unhanded handle is freed inside `set_global`.
    unsafe {
        OpenClipboard(None).map_err(|err| MediaError::message(format!("clipboard: {err}")))?;
        if EmptyClipboard().is_err() {
            let _ = CloseClipboard();
            return Err(MediaError::message("EmptyClipboard failed"));
        }
        if let Some(dib_bytes) = dib
            && let Err(err) = set_global(CF_DIB.0 as u32, dib_bytes)
        {
            let _ = CloseClipboard();
            return Err(err);
        }
        if let Err(err) = set_global(CF_HDROP.0 as u32, hdrop) {
            let _ = CloseClipboard();
            return Err(err);
        }
        let _ = CloseClipboard();
    }
    Ok(())
}

fn set_global(format: u32, bytes: &[u8]) -> Result<(), MediaError> {
    use windows::Win32::System::DataExchange::SetClipboardData;
    // SAFETY: the HGLOBAL is allocated for this call. On success the clipboard owns it.
    // On failure it is freed before return. `locked` is the buffer from GlobalLock.
    unsafe {
        let handle = GlobalAlloc(GMEM_MOVEABLE, bytes.len())
            .map_err(|err| MediaError::message(format!("GlobalAlloc: {err}")))?;
        let locked = GlobalLock(handle);
        if locked.is_null() {
            let _ = GlobalFree(Some(handle));
            return Err(MediaError::message("GlobalLock failed"));
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), locked.cast(), bytes.len());
        let _ = GlobalUnlock(handle);
        if SetClipboardData(format, Some(HANDLE(handle.0))).is_err() {
            let _ = GlobalFree(Some(handle));
            return Err(MediaError::message("SetClipboardData failed"));
        }
    }
    Ok(())
}

fn hbitmap_rgba(hbmp: windows::Win32::Graphics::Gdi::HBITMAP) -> Result<RgbaThumb, MediaError> {
    // SAFETY: `hbmp` is a live shell bitmap. GetDIBits writes into `data`, which is
    // sized to width * height * 4. The DC from GetDC(None) is released before return.
    unsafe {
        let mut section = DIBSECTION::default();
        let wrote = GetObjectW(
            HGDIOBJ(hbmp.0),
            i32::try_from(std::mem::size_of::<DIBSECTION>()).unwrap_or(i32::MAX),
            Some((&mut section as *mut DIBSECTION).cast()),
        );
        if wrote <= 0 {
            return Err(MediaError::message("GetObjectW failed"));
        }
        let width = u32::try_from(section.dsBm.bmWidth).unwrap_or(0);
        let height = section.dsBm.bmHeight.unsigned_abs();
        if width == 0 || height == 0 {
            return Err(MediaError::message("shell thumbnail was empty"));
        }
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: u32::try_from(std::mem::size_of::<BITMAPINFOHEADER>()).unwrap_or(0),
                biWidth: i32::try_from(width).unwrap_or(i32::MAX),
                biHeight: -i32::try_from(height).unwrap_or(i32::MAX),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut data = vec![0u8; width as usize * height as usize * 4];
        let dc = GetDC(None);
        let lines = GetDIBits(
            dc,
            hbmp,
            0,
            height,
            Some(data.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        let _ = ReleaseDC(None, dc);
        if lines != i32::try_from(height).unwrap_or(i32::MAX) {
            return Err(MediaError::message("GetDIBits failed"));
        }
        for pixel in data.as_chunks_mut::<4>().0 {
            if pixel[3] == 0 {
                pixel[3] = 255;
            }
        }
        Ok(RgbaThumb {
            width,
            height,
            pixels: bgra_to_rgba(data),
        })
    }
}

fn bgra_to_rgba(mut pixels: Vec<u8>) -> Vec<u8> {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    pixels
}

fn ensure_mta() {
    // SAFETY: initializing COM as MTA on this thread is idempotent enough for WIC.
    // A second call that returns RPC_E_CHANGED_MODE is ignored.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

/// Extract up to `count` evenly spaced RGB32 keyframes from a video file using Media Foundation
/// (`M6-T03`). Falls back cleanly via `Err` so callers can fall back to `decode_thumbnail`.
pub fn extract_video_keyframes_mf(
    path: &Path,
    count: u32,
    max_edge: u32,
) -> Result<Vec<RgbaThumb>, MediaError> {
    use windows::Win32::Media::MediaFoundation::{
        IMFMediaType, IMFSourceReader, MF_API_VERSION, MF_E_END_OF_STREAM, MF_MT_FRAME_SIZE,
        MF_MT_SUBTYPE, MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING,
        MF_SOURCE_READER_FIRST_VIDEO_STREAM, MFCreateAttributes, MFCreateMediaType,
        MFCreateSourceReaderFromURL, MFMediaType_Video, MFSTARTUP_NOSOCKET, MFShutdown, MFStartup,
        MFVideoFormat_RGB32,
    };
    use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
    use windows::core::GUID;

    const MF_PD_DURATION: GUID = GUID::from_u128(0x6c990d33_bb8e_477a_8598_0d5d96fcd88a);
    const GUID_NULL: GUID = GUID::zeroed();

    ensure_mta();
    let count = count.clamp(1, 16);

    // SAFETY: balanced MFStartup/MFShutdown pairing for this synchronous worker call.
    unsafe { MFStartup(MF_API_VERSION, MFSTARTUP_NOSOCKET) }
        .map_err(|e| MediaError::message(format!("MFStartup: {e}")))?;

    struct MfGuard;
    impl Drop for MfGuard {
        fn drop(&mut self) {
            // SAFETY: pairs the MFStartup call directly above.
            unsafe {
                let _ = MFShutdown();
            }
        }
    }
    let _mf_guard = MfGuard;

    let attrs = unsafe {
        let mut attrs = None;
        MFCreateAttributes(&mut attrs, 1)
            .map_err(|e| MediaError::message(format!("MFCreateAttributes: {e}")))?;
        let attrs = attrs.ok_or_else(|| MediaError::message("null IMFAttributes"))?;
        let _ = attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1);
        attrs
    };

    let clean = seiri_core::strip_verbatim_path(path);
    let wide = wide_path(&clean);
    // SAFETY: `wide` is NUL-terminated.
    let reader: IMFSourceReader =
        unsafe { MFCreateSourceReaderFromURL(PCWSTR(wide.as_ptr()), &attrs) }
            .map_err(|e| MediaError::message(format!("MFCreateSourceReaderFromURL: {e}")))?;

    // Request RGB32 (BGRA) from the first video stream.
    let mt: IMFMediaType = unsafe { MFCreateMediaType() }
        .map_err(|e| MediaError::message(format!("MFCreateMediaType: {e}")))?;
    unsafe {
        mt.SetGUID(
            &windows::Win32::Media::MediaFoundation::MF_MT_MAJOR_TYPE,
            &MFMediaType_Video,
        )
        .map_err(|e| MediaError::message(format!("SetGUID major: {e}")))?;
        mt.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)
            .map_err(|e| MediaError::message(format!("SetGUID rgb32: {e}")))?;
        reader
            .SetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, None, &mt)
            .map_err(|e| MediaError::message(format!("SetCurrentMediaType RGB32: {e}")))?;
    }

    let current_mt = unsafe {
        reader
            .GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32)
            .map_err(|e| MediaError::message(format!("GetCurrentMediaType: {e}")))?
    };
    let packed_size = unsafe {
        current_mt
            .GetUINT64(&MF_MT_FRAME_SIZE)
            .map_err(|e| MediaError::message(format!("GetUINT64 frame size: {e}")))?
    };
    let frame_w = (packed_size >> 32) as u32;
    let frame_h = (packed_size & 0xFFFF_FFFF) as u32;
    if frame_w == 0 || frame_h == 0 {
        return Err(MediaError::message("video stream reports 0x0 frame size"));
    }

    // Query duration in 100ns ticks; fall back to 0 when stream duration is unavailable.
    let duration_100ns: i64 = unsafe {
        reader
            .GetPresentationAttribute(0xFFFF_FFFFu32, &MF_PD_DURATION)
            .ok()
            .and_then(|pv| i64::try_from(&pv).ok())
            .unwrap_or(0)
    };

    let fractions: Vec<f64> = if count == 1 || duration_100ns <= 0 {
        vec![0.0]
    } else {
        (0..count)
            .map(|i| 0.15 + (i as f64 / (count - 1) as f64) * 0.70)
            .collect()
    };

    let mut frames = Vec::with_capacity(fractions.len());
    for frac in fractions {
        if duration_100ns > 0 && frac > 0.0 {
            let pos = ((duration_100ns as f64) * frac) as i64;
            let pv = PROPVARIANT::from(pos);
            unsafe {
                let _ = reader.SetCurrentPosition(&GUID_NULL, &pv);
            }
        }
        // Pull up to 3 samples in case the first read after SetCurrentPosition is a stream-gap sample.
        for _ in 0..3 {
            let mut flags = 0u32;
            let mut sample = None;
            let hr = unsafe {
                reader.ReadSample(
                    MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                    0,
                    None,
                    Some(&mut flags),
                    None,
                    Some(&mut sample),
                )
            };
            if let Err(err) = hr {
                if err.code() == MF_E_END_OF_STREAM {
                    break;
                }
                break;
            }
            let Some(sample) = sample else {
                continue;
            };
            let Ok(buf) = (unsafe { sample.ConvertToContiguousBuffer() }) else {
                continue;
            };
            let mut data_ptr = std::ptr::null_mut();
            let mut cur_len = 0u32;
            if unsafe { buf.Lock(&mut data_ptr, None, Some(&mut cur_len)) }.is_err() {
                continue;
            }
            let expected = (frame_w as usize) * (frame_h as usize) * 4;
            let copied = if !data_ptr.is_null() && (cur_len as usize) >= expected {
                // SAFETY: `Lock` succeeded and returned `cur_len >= expected` readable bytes.
                let bgra = unsafe { std::slice::from_raw_parts(data_ptr, expected) };
                let mut rgba = Vec::with_capacity(expected);
                for px in bgra.as_chunks::<4>().0 {
                    rgba.extend_from_slice(&[px[2], px[1], px[0], 255]);
                }
                Some(rgba)
            } else {
                None
            };
            unsafe {
                let _ = buf.Unlock();
            }
            if let Some(rgba) = copied {
                if let Some(img) = image::RgbaImage::from_raw(frame_w, frame_h, rgba) {
                    let dyn_img = image::DynamicImage::ImageRgba8(img);
                    let (dw, dh) = crate::thumb::fit_size(frame_w, frame_h, max_edge);
                    let resized = if (dw, dh) == (frame_w, frame_h) {
                        dyn_img.to_rgba8()
                    } else {
                        dyn_img
                            .resize_exact(dw, dh, image::imageops::FilterType::Triangle)
                            .to_rgba8()
                    };
                    frames.push(RgbaThumb::from_rgba(&resized));
                }
                break;
            }
        }
    }

    if frames.is_empty() {
        return Err(MediaError::message(
            "Media Foundation produced no decoded video frames",
        ));
    }
    Ok(frames)
}

/// Probe total media duration in milliseconds using Media Foundation `MF_PD_DURATION`
/// without decoding video frames (`Phase D` fragmented-MP4 fallback).
pub(crate) fn probe_video_duration_mf(path: &Path) -> Option<i64> {
    use windows::Win32::Media::MediaFoundation::{
        IMFSourceReader, MF_API_VERSION, MFCreateSourceReaderFromURL, MFSTARTUP_NOSOCKET,
        MFShutdown, MFStartup,
    };
    use windows::core::GUID;

    const MF_PD_DURATION: GUID = GUID::from_u128(0x6c990d33_bb8e_477a_8598_0d5d96fcd88a);

    ensure_mta();
    // SAFETY: balanced MFStartup/MFShutdown pairing for this synchronous metadata query.
    unsafe { MFStartup(MF_API_VERSION, MFSTARTUP_NOSOCKET) }.ok()?;
    struct MfGuard;
    impl Drop for MfGuard {
        fn drop(&mut self) {
            // SAFETY: pairs the MFStartup call directly above.
            unsafe {
                let _ = MFShutdown();
            }
        }
    }
    let _guard = MfGuard;

    let wide = wide_path(path);
    // SAFETY: `wide` is a non-verbatim NUL-terminated UTF-16 path.
    let reader: IMFSourceReader =
        unsafe { MFCreateSourceReaderFromURL(PCWSTR(wide.as_ptr()), None) }.ok()?;
    // SAFETY: queries presentation duration in 100ns ticks.
    let duration_100ns: i64 = unsafe {
        reader
            .GetPresentationAttribute(0xFFFF_FFFFu32, &MF_PD_DURATION)
            .ok()
            .and_then(|pv| i64::try_from(&pv).ok())
    }?;
    (duration_100ns > 0).then_some(duration_100ns / 10_000)
}

pub(crate) fn wide_path(path: &Path) -> Vec<u16> {
    let clean = seiri_core::strip_verbatim_path(path);
    clean
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn wide_pattern(dir: &Path) -> Vec<u16> {
    let mut text = dir.display().to_string();
    if let Some(stripped) = text.strip_prefix(r"\\?\") {
        text = stripped.to_string();
    }
    let pattern = format!(r"\\?\{text}\*");
    pattern.encode_utf16().chain(std::iter::once(0)).collect()
}

fn wide_name(units: &[u16]) -> String {
    let end = units
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

fn filetime_to_system(time: FILETIME) -> std::time::SystemTime {
    let ticks = (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    const EPOCH_DIFF: u64 = 11_644_473_600 * 10_000_000;
    if ticks < EPOCH_DIFF {
        return std::time::UNIX_EPOCH;
    }
    let units = ticks - EPOCH_DIFF;
    let secs = units / 10_000_000;
    let nanos = (units % 10_000_000) * 100;
    std::time::UNIX_EPOCH + Duration::new(secs, u32::try_from(nanos).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wic_reads_a_png_and_shell_returns_pixels_or_a_structured_error() {
        let dir = std::env::temp_dir().join(format!(
            "seiri-win-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pixel.png");
        let image: image::ImageBuffer<image::Rgb<u8>, Vec<u8>> =
            image::ImageBuffer::from_fn(12, 8, |_, _| image::Rgb([0, 180, 0]));
        image.save(&path).unwrap();
        let (width, height) = wic_size(&path).unwrap();
        assert_eq!((width, height), (12, 8));
        let thumb = wic_rgba(&path, 8).unwrap();
        assert!(thumb.width > 0 && thumb.height > 0);
        match shell_thumbnail(&path, 32) {
            Ok(thumb) => assert!(thumb.width > 0 && thumb.height > 0),
            Err(err) => assert!(!err.to_string().is_empty()),
        }
        let missing = dir.join("no-such-seiri-file.txt");
        let err = open_with_default(&missing).unwrap_err();
        assert!(err.to_string().contains("ShellExecuteExW"), "{err}");
        assert_eq!(
            openable_path(Path::new(r"\\?\C:\Photos\img.png")),
            PathBuf::from(r"C:\Photos\img.png")
        );
        assert_eq!(
            openable_path(Path::new(r"\\?\UNC\server\share\img.png")),
            PathBuf::from(r"\\server\share\img.png")
        );
        let decode_wide = |units: Vec<u16>| -> String {
            assert_eq!(units.last().copied(), Some(0));
            String::from_utf16_lossy(&units[..units.len() - 1])
        };
        assert_eq!(
            decode_wide(wide_path(Path::new(r"\\?\C:\Videos\clip.mp4"))),
            r"C:\Videos\clip.mp4"
        );
        assert_eq!(
            decode_wide(wide_path(Path::new(r"\\?\UNC\server\share\clip.mp4"))),
            r"\\server\share\clip.mp4"
        );
        lower_thread_priority();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn recycle_moves_a_temp_file_out_of_its_folder() {
        let dir = std::env::temp_dir().join(format!(
            "seiri-recycle-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("gone.txt");
        std::fs::write(&path, b"recycle-me").unwrap();
        recycle_to_bin(std::slice::from_ref(&path)).unwrap();
        assert!(!path.exists(), "recycle must remove the original path");
        let _ = std::fs::remove_dir_all(dir);
    }
}
