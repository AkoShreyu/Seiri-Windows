//! Windows packaged media launcher (Photos, Media Player, Movies & TV).
//!
//! Windows 11 Photos ignores plain `ShellExecuteExW` directory context and opens
//! a single image with no Prev/Next arrows unless given either:
//! 1. An Explorer folder view site (`BackgroundSite` implementing `IServiceProvider`,
//!    `IFolderView`, `IFolderView2`, `IPersistIDList`, `IColumnManager`) attached
//!    to the item's `IContextMenu` (`invoke_default_sorted`), OR
//! 2. A short-lived WinRT `LauncherOptions.SetNeighboringFilesQuery` helper
//!    process (`--open-with-folder`) that exits immediately after launching so
//!    Photos enumerates neighboring folder files itself.
//!
//! Adapted from `rustyfiles/crates/rf-win` (`ctxmenu.rs` & `neighbours.rs`, MIT).

#![expect(
    unsafe_code,
    reason = "COM shell context menu, folder view site, and WinRT Launcher APIs require unsafe Win32/COM FFI"
)]

use std::collections::HashSet;
use std::path::Path;
use std::sync::Mutex;

use windows::Storage::Search::{
    CommonFileQuery, FolderDepth, QueryOptions, SortEntry, StorageFileQueryResult,
};
use windows::Storage::{StorageFile, StorageFolder};
use windows::System::{Launcher, LauncherOptions};
use windows::Win32::Foundation::{
    E_INVALIDARG, E_NOINTERFACE, E_NOTIMPL, E_POINTER, ERROR_NOT_FOUND, HMODULE, HWND, POINT,
    PROPERTYKEY,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, COINIT_MULTITHREADED, CoInitializeEx,
    CoTaskMemFree, CoUninitialize, IPersist, IPersist_Impl, IServiceProvider,
    IServiceProvider_Impl,
};
use windows::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN, GetModuleHandleExW,
};
use windows::Win32::System::Ole::IObjectWithSite;
use windows::Win32::System::ProcessStatus::{EnumProcessModulesEx, LIST_MODULES_ALL};
use windows::Win32::System::Registry::{
    HKEY_CLASSES_ROOT, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegGetValueW,
};
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::PropertiesSystem::PSGetPropertyKeyFromName;
use windows::Win32::UI::Shell::{
    _SVGIO, ASSOCF_INIT_IGNOREUNKNOWN, ASSOCSTR_PROGID, AssocQueryStringW, CM_COLUMNINFO,
    CM_ENUM_FLAGS, CMF_DEFAULTONLY, CMIC_MASK_PTINVOKE, CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX,
    FOLDERVIEWMODE, FVM_DETAILS, FVTEXTTYPE, IColumnManager, IColumnManager_Impl, IContextMenu,
    IFolderView, IFolderView_Impl, IFolderView2, IFolderView2_Impl, IPersistIDList,
    IPersistIDList_Impl, IShellFolder, IShellItem, IShellItemArray, SHBindToObject, SHBindToParent,
    SHCreateItemFromIDList, SHCreateShellItemArrayFromShellItem, SHGetIDListFromObject,
    SHParseDisplayName, SORT_ASCENDING, SORT_DESCENDING, SORTCOLUMN, SORTDIRECTION,
    SVGIO_SELECTION, SVGIO_TYPE_MASK,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, DestroyMenu, GMDI_GOINTOPOPUPS, GetMenuDefaultItem, SW_SHOWNORMAL,
};
use windows::core::{BOOL, GUID, HSTRING, IUnknownImpl, Interface, PCSTR, PCWSTR, implement, w};
use windows_collections::IIterable;

use crate::error::MediaError;
use crate::win::{openable_path, wide_path};

/// Command-line switch passed to a short-lived copy of `seiri.exe` for WinRT
/// `NeighboringFilesQuery` launches: `seiri.exe --open-with-folder <file> <sort_prop> <1|0>`.
pub const OPEN_WITH_FOLDER_ARG: &str = "--open-with-folder";

const CMIC_MASK_UNICODE: u32 = 0x4000;
const NAME_COLUMN: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xb725f130_47ef_101a_a5f1_02608c9eebac),
    pid: 10,
};

fn from_wide(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

fn reg_string(key: &str, value: &str) -> Option<String> {
    let k = wide_path(Path::new(key));
    let v = wide_path(Path::new(value));
    let mut buf = vec![0u16; 1024];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: `k` and `v` are NUL-terminated UTF-16 and `buf` is a writable byte buffer sized by `len`.
    unsafe {
        RegGetValueW(
            HKEY_CLASSES_ROOT,
            PCWSTR(k.as_ptr()),
            PCWSTR(v.as_ptr()),
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut len),
        )
        .ok()
        .ok()?;
    }
    let s = from_wide(&buf);
    (!s.is_empty()).then_some(s)
}

#[must_use]
pub fn is_packaged_progid(progid: &str) -> bool {
    let b = progid.as_bytes();
    b.len() > 4 && b[..4].eq_ignore_ascii_case(b"appx")
}

fn default_packaged_aumid(path: &Path) -> Option<String> {
    let ext = path.extension()?;
    let ext_w = wide_path(Path::new(&format!(".{}", ext.to_string_lossy())));
    let mut buf = [0u16; 260];
    let mut len = buf.len() as u32;
    // SAFETY: `ext_w` is NUL-terminated UTF-16 and `buf` receives the ProgID string.
    let ok = unsafe {
        AssocQueryStringW(
            ASSOCF_INIT_IGNOREUNKNOWN,
            ASSOCSTR_PROGID,
            PCWSTR(ext_w.as_ptr()),
            w!("open"),
            Some(windows::core::PWSTR(buf.as_mut_ptr())),
            &mut len,
        )
    };
    let progid = from_wide(&buf);
    if ok.is_err() || !is_packaged_progid(&progid) {
        return None;
    }
    reg_string(&format!("{progid}\\Application"), "AppUserModelID")
}

#[must_use]
pub fn walks_its_neighbours(aumid: &str) -> bool {
    let family = aumid.split('!').next().unwrap_or("").to_ascii_lowercase();
    [
        "microsoft.windows.photos_",
        "microsoft.photoslegacy_",
        "microsoft.zunemusic_",
        "microsoft.zunevideo_",
    ]
    .iter()
    .any(|prefix| family.starts_with(prefix))
}

#[must_use]
pub fn follows_the_view(aumid: &str) -> bool {
    let family = aumid.split('!').next().unwrap_or("").to_ascii_lowercase();
    ["microsoft.windows.photos_", "microsoft.photoslegacy_"]
        .iter()
        .any(|prefix| family.starts_with(prefix))
}

#[must_use]
pub fn opens_in_packaged_app(path: &Path) -> bool {
    default_packaged_aumid(path).is_some_and(|id| walks_its_neighbours(&id))
}

#[must_use]
pub fn opens_in_photos(path: &Path) -> bool {
    default_packaged_aumid(path).is_some_and(|id| follows_the_view(&id))
}

static PINNED_MODULES: Mutex<Option<HashSet<usize>>> = Mutex::new(None);

fn pin_loaded_modules() {
    let size = std::mem::size_of::<HMODULE>();
    let mut mods = vec![HMODULE::default(); 512];
    // SAFETY: `GetCurrentProcess` returns a pseudo-handle; `EnumProcessModulesEx` writes into `mods`.
    let mods = unsafe {
        let proc = GetCurrentProcess();
        loop {
            let mut need = 0u32;
            if EnumProcessModulesEx(
                proc,
                mods.as_mut_ptr(),
                (mods.len() * size) as u32,
                &mut need,
                LIST_MODULES_ALL,
            )
            .is_err()
            {
                return;
            }
            let n = need as usize / size;
            if n <= mods.len() {
                mods.truncate(n);
                break mods;
            }
            mods = vec![HMODULE::default(); n + 64];
        }
    };

    let mut guard = PINNED_MODULES.lock().unwrap_or_else(|e| e.into_inner());
    let pinned = guard.get_or_insert_with(HashSet::new);
    for m in mods {
        let base = m.0 as usize;
        if base == 0 || !pinned.insert(base) {
            continue;
        }
        let mut out = HMODULE::default();
        // SAFETY: `base` is an in-process module handle address; `GET_MODULE_HANDLE_EX_FLAG_PIN` prevents premature unload.
        let ok = unsafe {
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_PIN | GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
                PCWSTR(base as *const u16),
                &mut out,
            )
        }
        .is_ok();
        if !ok {
            pinned.remove(&base);
        }
    }
}

struct Pidl(*mut ITEMIDLIST);

impl Drop for Pidl {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was allocated by `SHParseDisplayName` using COM task memory.
            unsafe { CoTaskMemFree(Some(self.0.cast())) };
        }
    }
}

fn parse_pidl(path: &Path) -> Result<Pidl, MediaError> {
    let w = wide_path(path);
    let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
    // SAFETY: `w` is NUL-terminated UTF-16 and `pidl` is initialized by `SHParseDisplayName`.
    unsafe { SHParseDisplayName(PCWSTR(w.as_ptr()), None, &mut pidl, 0, None) }.map_err(|err| {
        MediaError::message(format!(
            "SHParseDisplayName failed for {}: {err}",
            path.display()
        ))
    })?;
    Ok(Pidl(pidl))
}

fn sort_direction(ascending: bool) -> SORTDIRECTION {
    if ascending {
        SORT_ASCENDING
    } else {
        SORT_DESCENDING
    }
}

fn selected_from(istart: i32) -> Result<i32, windows::core::HRESULT> {
    match istart {
        0 => Ok(0),
        i if i < 0 => Err(E_INVALIDARG),
        _ => Err(ERROR_NOT_FOUND.to_hresult()),
    }
}

fn site_columns(sort: Option<(PROPERTYKEY, bool)>) -> Vec<PROPERTYKEY> {
    let mut columns = Vec::new();
    if let Some((key, _)) = sort {
        columns.push(key);
    }
    if !columns.contains(&NAME_COLUMN) {
        columns.push(NAME_COLUMN);
    }
    columns
}

#[implement(
    IServiceProvider,
    IFolderView,
    IFolderView2,
    IPersistIDList,
    IColumnManager,
    Agile = false
)]
struct BackgroundSite {
    folder: IShellFolder,
    folder_item: IShellItem,
    selection_item: IShellItem,
    sort: Option<(PROPERTYKEY, bool)>,
}

impl IServiceProvider_Impl for BackgroundSite_Impl {
    fn QueryService(
        &self,
        guidservice: *const GUID,
        riid: *const GUID,
        ppvobject: *mut *mut core::ffi::c_void,
    ) -> windows::core::Result<()> {
        if guidservice.is_null() || riid.is_null() || ppvobject.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: Caller passed valid pointers checked for null above.
        unsafe {
            *ppvobject = std::ptr::null_mut();
            if *guidservice == IFolderView::IID || *guidservice == IFolderView2::IID {
                let fv: IFolderView2 = self.to_interface();
                return fv.query(riid, ppvobject).ok();
            }
        }
        Err(E_NOINTERFACE.into())
    }
}

impl IFolderView_Impl for BackgroundSite_Impl {
    fn GetCurrentViewMode(&self) -> windows::core::Result<u32> {
        Ok(FVM_DETAILS.0 as u32)
    }

    fn SetCurrentViewMode(&self, _: u32) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn GetFolder(
        &self,
        riid: *const GUID,
        ppv: *mut *mut core::ffi::c_void,
    ) -> windows::core::Result<()> {
        if riid.is_null() || ppv.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: Caller passed valid pointers checked for null above.
        unsafe {
            *ppv = std::ptr::null_mut();
            if *riid == IShellItem::IID {
                return self.folder_item.query(riid, ppv).ok();
            }
            self.folder.query(riid, ppv).ok()
        }
    }

    fn Item(&self, _: i32) -> windows::core::Result<*mut ITEMIDLIST> {
        Err(E_NOTIMPL.into())
    }

    fn ItemCount(&self, _: &_SVGIO) -> windows::core::Result<i32> {
        Err(E_NOTIMPL.into())
    }

    fn Items(
        &self,
        uflags: &_SVGIO,
        riid: *const GUID,
        ppv: *mut *mut core::ffi::c_void,
    ) -> windows::core::Result<()> {
        if riid.is_null() || ppv.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: Caller passed valid pointers checked for null above.
        unsafe {
            *ppv = std::ptr::null_mut();
            if (uflags.0 & SVGIO_TYPE_MASK.0) == SVGIO_SELECTION.0 && *riid == IShellItemArray::IID
            {
                let arr: IShellItemArray =
                    SHCreateShellItemArrayFromShellItem(&self.selection_item)?;
                return arr.query(riid, ppv).ok();
            }
        }
        Err(E_NOTIMPL.into())
    }

    fn GetSelectionMarkedItem(&self) -> windows::core::Result<i32> {
        Err(E_NOTIMPL.into())
    }

    fn GetFocusedItem(&self) -> windows::core::Result<i32> {
        Err(E_NOTIMPL.into())
    }

    fn GetItemPosition(&self, _: *const ITEMIDLIST) -> windows::core::Result<POINT> {
        Err(E_NOTIMPL.into())
    }

    fn GetSpacing(&self, _: *mut POINT) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn GetDefaultSpacing(&self) -> windows::core::Result<POINT> {
        Err(E_NOTIMPL.into())
    }

    fn GetAutoArrange(&self) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn SelectItem(&self, _: i32, _: u32) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn SelectAndPositionItems(
        &self,
        _: u32,
        _: *const *const ITEMIDLIST,
        _: *const POINT,
        _: u32,
    ) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }
}

impl IFolderView2_Impl for BackgroundSite_Impl {
    fn SetGroupBy(&self, _: *const PROPERTYKEY, _: BOOL) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn GetGroupBy(
        &self,
        pkey: *mut PROPERTYKEY,
        pfascending: *mut BOOL,
    ) -> windows::core::Result<()> {
        if pkey.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: `pkey` is non-null; `pfascending` is optional per shell contract.
        unsafe {
            *pkey = PROPERTYKEY::default();
            if !pfascending.is_null() {
                *pfascending = BOOL(1);
            }
        }
        Ok(())
    }

    fn SetViewProperty(
        &self,
        _: *const ITEMIDLIST,
        _: *const PROPERTYKEY,
        _: *const PROPVARIANT,
    ) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn GetViewProperty(
        &self,
        _: *const ITEMIDLIST,
        _: *const PROPERTYKEY,
    ) -> windows::core::Result<PROPVARIANT> {
        Err(E_NOTIMPL.into())
    }

    fn SetTileViewProperties(&self, _: *const ITEMIDLIST, _: &PCWSTR) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn SetExtendedTileViewProperties(
        &self,
        _: *const ITEMIDLIST,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn SetText(&self, _: FVTEXTTYPE, _: &PCWSTR) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn SetCurrentFolderFlags(&self, _: u32, _: u32) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn GetCurrentFolderFlags(&self) -> windows::core::Result<u32> {
        Ok(0)
    }

    fn GetSortColumnCount(&self) -> windows::core::Result<i32> {
        Ok(i32::from(self.sort.is_some()))
    }

    fn SetSortColumns(&self, _: *const SORTCOLUMN, _: i32) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn GetSortColumns(
        &self,
        rgsortcolumns: *mut SORTCOLUMN,
        ccolumns: i32,
    ) -> windows::core::Result<()> {
        let Some((propkey, ascending)) = self.sort else {
            return Err(E_NOTIMPL.into());
        };
        if rgsortcolumns.is_null() {
            return Err(E_POINTER.into());
        }
        if ccolumns < 1 {
            return Err(E_INVALIDARG.into());
        }
        // SAFETY: `rgsortcolumns` is non-null and `ccolumns >= 1`.
        unsafe {
            *rgsortcolumns = SORTCOLUMN {
                propkey,
                direction: sort_direction(ascending),
            };
        }
        Ok(())
    }

    fn GetItem(
        &self,
        _: i32,
        _: *const GUID,
        _: *mut *mut core::ffi::c_void,
    ) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn GetVisibleItem(&self, _: i32, _: BOOL) -> windows::core::Result<i32> {
        Err(E_NOTIMPL.into())
    }

    fn GetSelectedItem(&self, istart: i32) -> windows::core::Result<i32> {
        selected_from(istart).map_err(windows::core::Error::from)
    }

    fn GetSelection(&self, _: BOOL) -> windows::core::Result<IShellItemArray> {
        // SAFETY: `selection_item` is a valid `IShellItem` owned by `self`.
        unsafe { SHCreateShellItemArrayFromShellItem(&self.selection_item) }
    }

    fn GetSelectionState(&self, _: *const ITEMIDLIST) -> windows::core::Result<u32> {
        Err(E_NOTIMPL.into())
    }

    fn InvokeVerbOnSelection(&self, _: &PCSTR) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn SetViewModeAndIconSize(&self, _: FOLDERVIEWMODE, _: i32) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn GetViewModeAndIconSize(
        &self,
        pviewmode: *mut FOLDERVIEWMODE,
        piimagesize: *mut i32,
    ) -> windows::core::Result<()> {
        if pviewmode.is_null() || piimagesize.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: Both output pointers were checked for null above.
        unsafe {
            *pviewmode = FVM_DETAILS;
            *piimagesize = 16;
        }
        Ok(())
    }

    fn SetGroupSubsetCount(&self, _: u32) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn GetGroupSubsetCount(&self) -> windows::core::Result<u32> {
        Ok(0)
    }

    fn SetRedraw(&self, _: BOOL) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn IsMoveInSameFolder(&self) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn DoRename(&self) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }
}

impl IPersist_Impl for BackgroundSite_Impl {
    fn GetClassID(&self) -> windows::core::Result<GUID> {
        // SAFETY: `self.folder` is a valid `IShellFolder`.
        unsafe { self.folder.cast::<IPersist>()?.GetClassID() }
    }
}

impl IPersistIDList_Impl for BackgroundSite_Impl {
    fn SetIDList(&self, _: *const ITEMIDLIST) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn GetIDList(&self) -> windows::core::Result<*mut ITEMIDLIST> {
        // SAFETY: `self.folder_item` is a valid `IShellItem`.
        unsafe { SHGetIDListFromObject(&self.folder_item) }
    }
}

impl IColumnManager_Impl for BackgroundSite_Impl {
    fn SetColumnInfo(
        &self,
        _: *const PROPERTYKEY,
        _: *const CM_COLUMNINFO,
    ) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn GetColumnInfo(
        &self,
        _: *const PROPERTYKEY,
        _: *mut CM_COLUMNINFO,
    ) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn GetColumnCount(&self, _: CM_ENUM_FLAGS) -> windows::core::Result<u32> {
        Ok(site_columns(self.sort).len() as u32)
    }

    fn GetColumns(
        &self,
        _: CM_ENUM_FLAGS,
        rgkeyorder: *mut PROPERTYKEY,
        ccolumns: u32,
    ) -> windows::core::Result<()> {
        if rgkeyorder.is_null() {
            return Err(E_POINTER.into());
        }
        for (i, key) in site_columns(self.sort)
            .into_iter()
            .take(ccolumns as usize)
            .enumerate()
        {
            // SAFETY: Caller guarantees `rgkeyorder` has room for `ccolumns` items.
            unsafe { *rgkeyorder.add(i) = key };
        }
        Ok(())
    }

    fn SetColumns(&self, _: *const PROPERTYKEY, _: u32) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }
}

struct AttachedSite(IObjectWithSite);

impl Drop for AttachedSite {
    fn drop(&mut self) {
        // SAFETY: Detaches our site from `IObjectWithSite` before the site goes out of scope.
        let _ = unsafe { self.0.SetSite(None) };
    }
}

/// Runs the shell default verb on `item` with an Explorer-compatible folder view site
/// so packaged apps like Windows Photos build their neighboring files list for Prev/Next.
pub fn invoke_default_sorted(
    item: &Path,
    property: &str,
    ascending: bool,
) -> Result<(), MediaError> {
    let item = openable_path(item);
    let property = property.to_string();
    std::thread::spawn(move || -> Result<(), MediaError> {
        // SAFETY: Fresh STA thread for COM shell menu invocation, balanced by `CoUninitialize`.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        }
        let res = invoke_default_sorted_sta(&item, &property, ascending);
        pin_loaded_modules();
        // SAFETY: Matches `CoInitializeEx` on this thread.
        unsafe { CoUninitialize() };
        res
    })
    .join()
    .map_err(|_| MediaError::message("shell open thread panicked"))?
}

fn invoke_default_sorted_sta(
    item: &Path,
    property: &str,
    ascending: bool,
) -> Result<(), MediaError> {
    let parent = item
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| MediaError::message(format!("no parent folder for {}", item.display())))?;
    let folder_pidl = parse_pidl(parent)?;
    // SAFETY: `folder_pidl.0` is a valid PIDL freed when `folder_pidl` drops.
    let folder: IShellFolder = unsafe { SHBindToObject(None, folder_pidl.0, None) }
        .map_err(|err| MediaError::message(format!("SHBindToObject: {err}")))?;
    // SAFETY: `folder_pidl.0` is valid.
    let folder_item: IShellItem = unsafe { SHCreateItemFromIDList(folder_pidl.0) }
        .map_err(|err| MediaError::message(format!("SHCreateItemFromIDList(dir): {err}")))?;

    let item_pidl = parse_pidl(item)?;
    // SAFETY: `item_pidl.0` is valid.
    let selection_item: IShellItem = unsafe { SHCreateItemFromIDList(item_pidl.0) }
        .map_err(|err| MediaError::message(format!("SHCreateItemFromIDList(item): {err}")))?;

    let prop_w = wide_path(Path::new(property));
    let mut propkey = PROPERTYKEY::default();
    // SAFETY: `prop_w` is NUL-terminated UTF-16.
    unsafe { PSGetPropertyKeyFromName(PCWSTR(prop_w.as_ptr()), &mut propkey) }
        .map_err(|err| MediaError::message(format!("PSGetPropertyKeyFromName: {err}")))?;

    let mut last: *mut ITEMIDLIST = std::ptr::null_mut();
    // SAFETY: `item_pidl.0` stays alive while `last` is used as a child relative PIDL.
    let parent_sf: IShellFolder = unsafe { SHBindToParent(item_pidl.0, Some(&mut last)) }
        .map_err(|err| MediaError::message(format!("SHBindToParent: {err}")))?;
    let children = [last.cast_const()];
    // SAFETY: `children` contains valid relative PIDLs owned by `item_pidl`.
    let cm: IContextMenu = unsafe { parent_sf.GetUIObjectOf(HWND::default(), &children, None) }
        .map_err(|err| MediaError::message(format!("GetUIObjectOf(IContextMenu): {err}")))?;

    let ows: IObjectWithSite = cm
        .cast()
        .map_err(|err| MediaError::message(format!("IObjectWithSite cast: {err}")))?;
    let site: IServiceProvider = BackgroundSite {
        folder,
        folder_item,
        selection_item,
        sort: Some((propkey, ascending)),
    }
    .into();
    // SAFETY: `site` is a valid COM object implementing `IServiceProvider` and view interfaces.
    unsafe { ows.SetSite(&site) }.map_err(|err| MediaError::message(format!("SetSite: {err}")))?;
    let _attached = AttachedSite(ows);

    // SAFETY: Creates a temporary popup menu to query the default verb and destroys it on exit.
    unsafe {
        let hmenu = CreatePopupMenu()
            .map_err(|err| MediaError::message(format!("CreatePopupMenu: {err}")))?;
        let _ = cm.QueryContextMenu(hmenu, 0, 1, 0x7FFF, CMF_DEFAULTONLY);
        let id = GetMenuDefaultItem(hmenu, 0, GMDI_GOINTOPOPUPS);
        let r = if id == u32::MAX || id == 0 {
            Err(MediaError::message("shell menu has no default command"))
        } else {
            let offset = (id - 1) as usize;
            let dir_a = parent
                .to_str()
                .filter(|s| s.is_ascii())
                .and_then(|s| std::ffi::CString::new(s).ok());
            let dir_w = wide_path(parent);
            let info = CMINVOKECOMMANDINFOEX {
                cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                fMask: CMIC_MASK_UNICODE | CMIC_MASK_PTINVOKE,
                hwnd: HWND::default(),
                lpDirectory: dir_a
                    .as_ref()
                    .map_or(PCSTR::null(), |d| PCSTR(d.as_ptr().cast())),
                lpDirectoryW: PCWSTR(dir_w.as_ptr()),
                lpVerb: PCSTR(offset as *const u8),
                lpVerbW: PCWSTR(offset as *const u16),
                nShow: SW_SHOWNORMAL.0,
                ptInvoke: POINT::default(),
                ..Default::default()
            };
            cm.InvokeCommand((&raw const info).cast::<CMINVOKECOMMANDINFO>())
                .map_err(|err| MediaError::message(format!("InvokeCommand: {err}")))
        };
        let _ = DestroyMenu(hmenu);
        r
    }
}

fn order_instead_of(property: &str) -> Option<&'static str> {
    match property {
        "System.DateCreated" => Some("System.DateModified"),
        "System.ItemTypeText" => Some("System.ItemNameDisplay"),
        _ => None,
    }
}

fn query_sorted(
    dir: &Path,
    property: &str,
    ascending: bool,
) -> Result<StorageFileQueryResult, MediaError> {
    let folder = StorageFolder::GetFolderFromPathAsync(&HSTRING::from(dir.as_os_str()))
        .map_err(|err| MediaError::message(format!("GetFolderFromPathAsync: {err}")))?
        .join()
        .map_err(|err| MediaError::message(format!("GetFolderFromPathAsync.join: {err}")))?;
    let no_filter: IIterable<HSTRING> = Vec::<HSTRING>::new().into();
    let options = QueryOptions::CreateCommonFileQuery(CommonFileQuery::DefaultQuery, &no_filter)
        .map_err(|err| MediaError::message(format!("CreateCommonFileQuery: {err}")))?;
    options
        .SetFolderDepth(FolderDepth::Shallow)
        .map_err(|err| MediaError::message(format!("SetFolderDepth: {err}")))?;
    let order = options
        .SortOrder()
        .map_err(|err| MediaError::message(format!("SortOrder: {err}")))?;
    order
        .Clear()
        .map_err(|err| MediaError::message(format!("SortOrder.Clear: {err}")))?;
    order
        .Append(&SortEntry {
            PropertyName: HSTRING::from(property),
            AscendingOrder: ascending,
        })
        .map_err(|err| MediaError::message(format!("SortOrder.Append: {err}")))?;
    folder
        .CreateFileQueryWithOptions(&options)
        .map_err(|err| MediaError::message(format!("CreateFileQueryWithOptions: {err}")))
}

fn folder_query(
    dir: &Path,
    property: &str,
    ascending: bool,
) -> Result<StorageFileQueryResult, MediaError> {
    let query = query_sorted(dir, property, ascending)?;
    let Some(instead) = order_instead_of(property) else {
        return Ok(query);
    };
    if query.GetFilesAsync(0, 1).is_ok_and(|op| op.join().is_ok()) {
        return Ok(query);
    }
    query_sorted(dir, instead, ascending)
}

fn launch_winrt_here(path: &Path, property: &str, ascending: bool) -> Result<(), MediaError> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| MediaError::message("no parent folder"))?;
    let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str()))
        .map_err(|err| MediaError::message(format!("GetFileFromPathAsync: {err}")))?
        .join()
        .map_err(|err| MediaError::message(format!("GetFileFromPathAsync.join: {err}")))?;
    let query = folder_query(dir, property, ascending)?;
    let launch = LauncherOptions::new()
        .map_err(|err| MediaError::message(format!("LauncherOptions: {err}")))?;
    launch
        .SetNeighboringFilesQuery(&query)
        .map_err(|err| MediaError::message(format!("SetNeighboringFilesQuery: {err}")))?;
    let launched = Launcher::LaunchFileWithOptionsAsync(&file, &launch)
        .map_err(|err| MediaError::message(format!("LaunchFileWithOptionsAsync: {err}")))?
        .join()
        .map_err(|err| MediaError::message(format!("LaunchFileWithOptionsAsync.join: {err}")))?;
    if launched {
        Ok(())
    } else {
        Err(MediaError::message("WinRT Launcher returned false"))
    }
}

/// Launches `path` via a short-lived copy of the current executable with
/// [`OPEN_WITH_FOLDER_ARG`] so WinRT's `NeighboringFilesQuery` releases when
/// the helper exits and Photos enumerates the folder on its own.
pub fn launch_with_neighbours_helper(
    path: &Path,
    property: &str,
    ascending: bool,
) -> Result<(), MediaError> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let clean = openable_path(path);
    let exe = std::env::current_exe()
        .map_err(|err| MediaError::message(format!("current_exe: {err}")))?;
    if !exe
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("seiri.exe"))
    {
        return Err(MediaError::message("not running inside seiri.exe"));
    }
    let mut child = std::process::Command::new(exe)
        .arg(OPEN_WITH_FOLDER_ARG)
        .arg(&clean)
        .arg(property)
        .arg(if ascending { "1" } else { "0" })
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|err| MediaError::message(format!("spawn helper: {err}")))?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return if status.success() {
                    Ok(())
                } else {
                    Err(MediaError::message(format!("helper exited with {status}")))
                };
            }
            Ok(None) => {
                if std::time::Instant::now() > deadline {
                    let _ = child.kill();
                    return Err(MediaError::message("helper timed out"));
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(err) => {
                return Err(MediaError::message(format!("wait helper: {err}")));
            }
        }
    }
}

/// Entrypoint for `--open-with-folder <file> <sort_prop> <1|0>` child helper.
#[must_use]
pub fn helper_main() -> i32 {
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    let (Some(path), Some(property), Some(asc)) = (args.get(2), args.get(3), args.get(4)) else {
        return 2;
    };
    let clean = openable_path(Path::new(path));
    let property = property.to_string_lossy().to_string();
    let ascending = asc.to_string_lossy() == "1";
    let res = std::thread::spawn(move || {
        // SAFETY: Fresh MTA thread for WinRT launcher; `CoUninitialize` balances it below.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let r = launch_winrt_here(&clean, &property, ascending);
        // SAFETY: Matches `CoInitializeEx` on this thread.
        unsafe { CoUninitialize() };
        r
    })
    .join();
    match res {
        Ok(Ok(())) => 0,
        Ok(Err(err)) => {
            eprintln!("open-with-folder helper failed: {err}");
            1
        }
        Err(_) => {
            eprintln!("open-with-folder helper thread panicked");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packaged_progid_and_aumid_match_rules() {
        assert!(is_packaged_progid("AppX43hnxtbyyps62jhe9sqpdzxn1790zetc"));
        assert!(!is_packaged_progid("jpegfile"));
        assert!(!is_packaged_progid("AppX"));
        assert!(!is_packaged_progid(""));
        assert!(walks_its_neighbours(
            "Microsoft.Windows.Photos_8wekyb3d8bbwe!App"
        ));
        assert!(walks_its_neighbours(
            "Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"
        ));
        assert!(!walks_its_neighbours(
            "57469Pictureflect.PictureflectPhotoViewer_xxxx!App"
        ));
        assert!(follows_the_view(
            "Microsoft.Windows.Photos_8wekyb3d8bbwe!App"
        ));
        assert!(follows_the_view("microsoft.photoslegacy_8wekyb3d8bbwe!App"));
        assert!(!follows_the_view(
            "Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"
        ));
    }

    #[test]
    fn site_helpers_match_expected_columns_and_selection() {
        assert_eq!(selected_from(0), Ok(0));
        assert!(selected_from(-1).is_err());
        assert!(selected_from(1).is_err());
        assert_eq!(site_columns(None), vec![NAME_COLUMN]);
        assert_eq!(site_columns(Some((NAME_COLUMN, true))), vec![NAME_COLUMN]);
    }
}
