//! Thumbnail decode, capped disk cache, and a small worker pool.
//!
//! The pool is not wired to GPUI. `M4-T01` attaches it to the in-memory image
//! cache and calls [`record_thumb`] when a [`ThumbDone`] arrives.

mod decode;
mod disk;
mod pool;

#[cfg(windows)]
pub use decode::fit_size;
pub use decode::{
    DEFAULT_EDGE_PX, DecodedFrame, RgbaThumb, build_ffmpeg_scene_args, decode_preview_frames,
    decode_thumbnail, extract_video_keyframes, find_ffmpeg_path, parse_ffmpeg_duration_secs,
};
pub use disk::{DiskStats, ThumbDisk, ThumbKey, decode_cached_thumb};
pub use pool::{
    FileThumbnailSource, ThumbDone, ThumbOutcome, ThumbPool, ThumbRequest, ThumbnailSource,
};

use seiri_db::LibraryDb;

use crate::error::MediaError;

/// Store the cache file name on the media row.
///
/// # Errors
///
/// Returns a database error when `done.media_id` does not exist.
pub fn record_thumb(db: &LibraryDb, done: &ThumbDone) -> Result<(), MediaError> {
    db.set_thumb_rel(done.media_id, Some(&done.file_name))?;
    Ok(())
}
