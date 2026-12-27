//! Embeds the Seiri app icon and `VS_VERSION_INFO` into `seiri.exe` on Windows.
//!
//! `gpui_platform_windows` (`windows-manifest` feature, enabled by default)
//! already embeds the `PerMonitorV2` DPI-aware, `SegmentHeap`, Common-Controls v6
//! application manifest (`1 RT_MANIFEST`), so we do not emit a duplicate manifest
//! resource here.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=resources/seiri.ico");
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION");

    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_windows_resources();
    }
}

#[cfg(windows)]
fn embed_windows_resources() {
    use std::fs;
    use std::path::PathBuf;

    let manifest_dir = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set by Cargo"),
    );
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR is set by Cargo"));
    let icon_path = manifest_dir.join("resources").join("seiri.ico");
    let pkg_version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".to_string());
    let (major, minor, patch, build) = parse_numeric_version(&pkg_version);
    let escaped_icon = icon_path.display().to_string().replace('\\', "\\\\");

    let rc = format!(
        r#"1 ICON "{escaped_icon}"

1 VERSIONINFO
FILEVERSION {major},{minor},{patch},{build}
PRODUCTVERSION {major},{minor},{patch},{build}
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904B0"
        BEGIN
            VALUE "CompanyName", "AkoShreyu\0"
            VALUE "FileDescription", "Seiri for Windows\0"
            VALUE "FileVersion", "{pkg_version}\0"
            VALUE "InternalName", "seiri\0"
            VALUE "LegalCopyright", "Copyright (c) 2026 AkoShreyu\0"
            VALUE "OriginalFilename", "seiri.exe\0"
            VALUE "ProductName", "Seiri\0"
            VALUE "ProductVersion", "{pkg_version}\0"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x0409, 1200
    END
END
"#
    );

    let rc_path = out_dir.join("seiri.rc");
    fs::write(&rc_path, rc).expect("write generated seiri.rc");
    embed_resource::compile(&rc_path, embed_resource::NONE)
        .manifest_required()
        .expect("compile Windows icon and version resources");
}

#[cfg(windows)]
fn parse_numeric_version(version: &str) -> (u16, u16, u16, u16) {
    let core = version.split('-').next().unwrap_or("0.0.0");
    let mut parts = core.split('.').map(|s| s.parse::<u16>().unwrap_or(0));
    let major = parts.next().unwrap_or(0);
    let minor = parts.next().unwrap_or(0);
    let patch = parts.next().unwrap_or(0);
    let build = version
        .split('-')
        .nth(1)
        .and_then(|pre| pre.split('.').next_back())
        .and_then(|n| n.parse::<u16>().ok())
        .unwrap_or(0);
    (major, minor, patch, build)
}
