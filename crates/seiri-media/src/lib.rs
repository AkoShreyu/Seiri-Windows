//! Media scanning, watching, thumbnails, and safe file operations for Seiri.
//!
//! Windows Shell, WIC, and Recycle Bin calls live behind `cfg(windows)`. The
//! scan, hash, color, disk-cache, and recycle-versus-permanent rules run on
//! every platform.
//!
//! This crate is not called from `seiri-app` yet. Settings rescan (`M3-T05`)
//! starts [`scan_roots`] and [`LibraryWatcher`]. The gallery cache (`M4-T01`)
//! consumes [`ThumbPool`]. Context menus (`M3-T04`) call [`delete_paths`],
//! [`reveal_path`], [`open_path`], and [`copy_paths`].

mod classify;
mod cleanup;
mod color;
mod container;
mod error;
mod ops;
mod phash;
mod probe;
mod scan;
mod sidecar;
mod thumb;
mod timefmt;
mod walk;
mod watch;

#[cfg(windows)]
mod win;
#[cfg(windows)]
mod win_open;

pub use classify::classify_ext;
pub use cleanup::{
    EmptyFolder, FsCleanupScan, OrphanSidecar, is_dir_subtree_empty, is_file_corrupt_or_unreadable,
    is_screenshot_candidate, scan_filesystem_cleanup,
};
pub use color::color_bucket_rgba;
pub use container::{ContainerInfo, find_embedded_jpeg, probe_container};
pub use error::MediaError;
pub use ops::{
    ClipboardPayload, ClipboardStore, ConfirmedPermanent, DeleteFlags, DeleteMode, DeleteReport,
    Launch, MemoryClipboard, TrashLayout, build_dib_v3_bgra, clipboard_payload,
    collect_media_and_sidecar_paths, copy_media_items, copy_paths, copy_text_to_clipboard,
    delete_flags, delete_paths, open_launch, open_path, recycle_empty_directories,
    recycle_media_with_sidecars, reveal_launch, reveal_path, run_launch,
};
pub use phash::{compute_dhash_for_media, dhash_rgba};
pub use probe::{Probe, probe_file, read_exif_summary};
pub use scan::{
    LibraryChange, ScanPhase, ScanProgress, ScanReport, ScanRoot, ScannedFolder, is_unchanged,
    resolve_media_path, scan_roots, scan_roots_with_progress, sync_paths,
};
pub use sidecar::{
    SEIRI_SIDECAR_VERSION, SeiriCaptionEntry, SeiriMetadataSidecar, SeiriTranscriptEntry,
    SidecarTag, format_sidecar, parse_sidecar, read_seiri_sidecar, read_seiri_sidecar_or_default,
    read_sidecar, remove_seiri_entry, seiri_sidecar_path_for, seiri_sidecar_rel_for,
    sidecar_path_for, sidecar_rel_for, upsert_seiri_caption, upsert_seiri_transcript,
    write_seiri_sidecar_atomic, write_sidecar,
};
pub use thumb::{
    DEFAULT_EDGE_PX, DecodedFrame, DecodedThumb, DiskStats, FileThumbnailSource, RgbaThumb,
    ThumbDisk, ThumbDone, ThumbKey, ThumbOutcome, ThumbPool, ThumbRequest, ThumbnailSource,
    build_ffmpeg_scene_args, decode_cached_thumb, decode_preview_frames, decode_thumbnail,
    decode_thumbnail_checked, encode_rgba_png_to_path, extract_video_keyframes, find_ffmpeg_path,
    h264_playback_args, is_legacy_poster, parse_ffmpeg_duration_secs, record_thumb,
};
pub use walk::{Walked, WalkedFile, walk_backend, walk_under, walk_under_with_progress};
pub use watch::{DEFAULT_DEBOUNCE, LibraryWatcher};

#[cfg(windows)]
pub use ops::WindowsClipboard;
#[cfg(windows)]
pub use win_open::{OPEN_WITH_FOLDER_ARG, helper_main as open_with_folder_helper_main};
