//! Native Win32 folder picker (`IFileOpenDialog` with `FOS_PICKFOLDERS`).

use std::path::PathBuf;

use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
    CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::{
    FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog,
    IFileOpenDialog, SIGDN_FILESYSPATH,
};

struct ComApartment;

impl Drop for ComApartment {
    fn drop(&mut self) {
        // SAFETY: Matches a successful `CoInitializeEx` on this thread.
        #[expect(unsafe_code, reason = "Uninitialize COM STA apartment on drop")]
        unsafe {
            CoUninitialize();
        }
    }
}

/// Open the native Windows folder picker dialog on a clean STA thread and return
/// the selected folder path, or `None` if the user cancelled.
#[must_use]
pub fn pick_folder() -> Option<PathBuf> {
    // SAFETY: Initializes an STA COM apartment for `IFileOpenDialog`, reads the
    // selected `SIGDN_FILESYSPATH` string, and frees it with `CoTaskMemFree`.
    #[expect(unsafe_code, reason = "Invoke Windows IFileOpenDialog folder picker")]
    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let _guard = hr.is_ok().then_some(ComApartment);

        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().ok()?;
        dialog
            .SetOptions(
                opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_NOCHANGEDIR,
            )
            .ok()?;

        if dialog.Show(None).is_err() {
            return None;
        }
        let item = dialog.GetResult().ok()?;
        let raw = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let text = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0.cast()));
        text.map(PathBuf::from)
    }
}
