//! Pure-Rust thumbnail decode, with Windows Shell and WIC as later fallbacks.

use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};

use image::codecs::gif::GifDecoder;
use image::codecs::webp::WebPDecoder;
use image::imageops::FilterType;
use image::{AnimationDecoder, DynamicImage, GenericImageView, ImageDecoder as _, RgbaImage};

use crate::classify::classify_ext;
use crate::container::{find_embedded_jpeg, probe_container};
use crate::error::MediaError;
use crate::probe::PROBE_FULL_LIMIT;
use seiri_core::MediaKind;

/// Longest side requested for a gallery thumbnail.
pub const DEFAULT_EDGE_PX: u32 = 256;

/// Decoded thumbnail pixels, packed RGBA.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbaThumb {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl RgbaThumb {
    #[must_use]
    pub fn from_rgba(image: &RgbaImage) -> Self {
        Self {
            width: image.width(),
            height: image.height(),
            pixels: image.as_raw().clone(),
        }
    }
}

/// Encode packed RGBA8 pixels as a PNG file at `path`.
///
/// # Errors
///
/// Returns [`MediaError`] if dimensions are invalid or writing fails.
pub fn encode_rgba_png_to_path(
    path: &Path,
    rgba: &[u8],
    width: u32,
    height: u32,
) -> Result<(), MediaError> {
    let img = RgbaImage::from_raw(width, height, rgba.to_vec())
        .ok_or_else(|| MediaError::message("invalid RGBA dimensions for PNG encode"))?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    img.save_with_format(path, image::ImageFormat::Png)
        .map_err(|err| MediaError::message(format!("PNG encode failed: {err}")))
}

/// Fit `width`/`height` inside a square of `edge` pixels, preserving aspect.
#[must_use]
pub fn fit_size(width: u32, height: u32, edge: u32) -> (u32, u32) {
    let edge = edge.max(1);
    if width == 0 || height == 0 {
        return (edge, edge);
    }
    if width.max(height) <= edge {
        return (width, height);
    }
    if width >= height {
        let height = (u64::from(height) * u64::from(edge) / u64::from(width)).max(1);
        (edge, u32::try_from(height).unwrap_or(1))
    } else {
        let width = (u64::from(width) * u64::from(edge) / u64::from(height)).max(1);
        (u32::try_from(width).unwrap_or(1), edge)
    }
}

/// Single RGBA frame from [`decode_preview_frames`] (still or animated GIF/WebP).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub delay_ms: u32,
}

const MAX_ANIMATED_FRAMES: usize = 240;
const MAX_ANIMATED_BYTES: usize = 160 * 1024 * 1024;
const MIN_ANIMATED_EDGE: u32 = 360;

/// Compute a longest-edge cap so `frame_count` RGBA frames stay within `max_bytes`.
#[must_use]
pub fn effective_animated_edge(
    src_width: u32,
    src_height: u32,
    frame_count: usize,
    requested_edge: u32,
    max_bytes: usize,
) -> u32 {
    if frame_count <= 1 || src_width == 0 || src_height == 0 {
        return requested_edge;
    }
    let (fit_w, fit_h) = fit_size(src_width, src_height, requested_edge);
    let est_bytes = (fit_w as u64)
        .saturating_mul(fit_h as u64)
        .saturating_mul(4)
        .saturating_mul(frame_count as u64);
    if est_bytes <= max_bytes as u64 {
        return requested_edge;
    }
    let max_px_per_frame = (max_bytes as f64) / ((frame_count as f64) * 4.0);
    let cur_px = (fit_w as f64) * (fit_h as f64);
    if cur_px <= 0.0 || max_px_per_frame <= 0.0 {
        return requested_edge.min(MIN_ANIMATED_EDGE);
    }
    let scale = (max_px_per_frame / cur_px).sqrt();
    let cur_edge = fit_w.max(fit_h);
    let scaled = ((cur_edge as f64) * scale).floor() as u32;
    scaled.clamp(MIN_ANIMATED_EDGE.min(cur_edge), cur_edge)
}

/// Decode a still image or animated GIF/WebP sequence scaled inside `max_edge_px`
/// for the Preview Pane (`M5-T01`) and Lightbox (`M5-T04`).
///
/// Sniffs leading magic bytes rather than trusting the file extension so mislabeled
/// animated GIF/WebP downloads (e.g. Reddit `RDT_*.jpg`) still play smoothly within
/// [`MAX_ANIMATED_BYTES`].
///
/// # Errors
///
/// Returns an error if the image cannot be decoded.
pub fn decode_preview_frames(
    path: &Path,
    max_edge_px: u32,
) -> Result<Vec<DecodedFrame>, MediaError> {
    let max_edge = max_edge_px.max(256);
    let mut header = [0u8; 16];
    let header_len = File::open(path)
        .and_then(|mut f| std::io::Read::read(&mut f, &mut header))
        .unwrap_or(0);
    let anim_fmt = crate::container::sniff_anim_format(&header[..header_len]);

    if matches!(anim_fmt, Some(crate::container::SniffedAnimFormat::Gif)) {
        let effective_edge = crate::container::gif_header_info(path, MAX_ANIMATED_FRAMES)
            .map(|(w, h, n)| effective_animated_edge(w, h, n, max_edge, MAX_ANIMATED_BYTES))
            .unwrap_or(max_edge);
        if let Ok(file) = File::open(path)
            && let Ok(decoder) = GifDecoder::new(BufReader::new(file))
            && let Ok(frames) = collect_animated(decoder.into_frames(), effective_edge)
            && !frames.is_empty()
        {
            return Ok(frames);
        }
    }

    if matches!(anim_fmt, Some(crate::container::SniffedAnimFormat::Webp))
        && let Ok(file) = File::open(path)
        && let Ok(decoder) = WebPDecoder::new(BufReader::new(file))
        && decoder.has_animation()
    {
        let (w, h) = decoder.dimensions();
        let effective_edge =
            effective_animated_edge(w, h, MAX_ANIMATED_FRAMES / 2, max_edge, MAX_ANIMATED_BYTES);
        if let Ok(frames) = collect_animated(decoder.into_frames(), effective_edge)
            && !frames.is_empty()
        {
            return Ok(frames);
        }
    }

    let thumb = decode_thumbnail(path, max_edge)?;
    Ok(vec![DecodedFrame {
        width: thumb.width,
        height: thumb.height,
        rgba: thumb.pixels,
        delay_ms: 0,
    }])
}

fn collect_animated<'a>(
    frames: image::Frames<'a>,
    max_edge: u32,
) -> Result<Vec<DecodedFrame>, MediaError> {
    let mut out = Vec::new();
    for frame_res in frames.take(MAX_ANIMATED_FRAMES) {
        let frame =
            frame_res.map_err(|err| MediaError::message(format!("animation frame: {err}")))?;
        let (num, den) = frame.delay().numer_denom_ms();
        let delay_ms = (num / den.max(1)).max(20);
        let rgba = frame.into_buffer();
        let dyn_img = DynamicImage::ImageRgba8(rgba);
        let fitted = fit_image(&dyn_img, max_edge);
        out.push(DecodedFrame {
            width: fitted.width,
            height: fitted.height,
            rgba: fitted.pixels,
            delay_ms,
        });
    }
    Ok(out)
}

/// Decoded thumbnail pixels paired with whether the result is only a synthetic
/// placeholder poster (which callers should not persist to disk cache).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedThumb {
    pub thumb: RgbaThumb,
    pub is_placeholder: bool,
}

/// Decode a thumbnail for `path`, longest side `edge`.
///
/// # Errors
///
/// Returns an error when every decoder misses and the file is not a video.
pub fn decode_thumbnail(path: &Path, edge: u32) -> Result<RgbaThumb, MediaError> {
    decode_thumbnail_checked(path, edge).map(|d| d.thumb)
}

/// Universal thumbnail decoder returning [`DecodedThumb`] so callers can skip
/// disk-caching placeholder posters when a video codec is unavailable:
/// 1. Still images: `image` crate → embedded JPEG → Shell → WIC.
/// 2. Videos: Windows Shell → `ffmpeg` single-frame extract → Media Foundation → synthetic poster (`is_placeholder = true`).
///
/// # Errors
///
/// Returns an error when every decoder misses and the file is not a video.
pub fn decode_thumbnail_checked(path: &Path, edge: u32) -> Result<DecodedThumb, MediaError> {
    let edge = if edge == 0 { DEFAULT_EDGE_PX } else { edge };
    let ready = |thumb: RgbaThumb| DecodedThumb {
        thumb,
        is_placeholder: false,
    };
    if let Ok(image) = image::open(path) {
        return Ok(ready(fit_image(&image, edge)));
    }
    let window = read_prefix(path, PROBE_FULL_LIMIT).unwrap_or_default();
    if let Some(jpeg) = find_embedded_jpeg(&window)
        && let Ok(image) = image::load_from_memory(&jpeg)
    {
        return Ok(ready(fit_image(&image, edge)));
    }
    #[cfg(windows)]
    if let Ok(thumb) = crate::win::shell_thumbnail(path, edge) {
        return Ok(ready(thumb));
    }
    let ext = path.extension().and_then(|ext| ext.to_str()).unwrap_or("");
    let kind = classify_ext(ext);
    #[cfg(windows)]
    if kind != Some(MediaKind::Video)
        && let Ok(thumb) = crate::win::wic_rgba(path, edge)
    {
        return Ok(ready(fit_thumb(&thumb, edge)));
    }
    if kind == Some(MediaKind::Video) {
        if let Some(ffmpeg) = find_ffmpeg_path(None)
            && let Ok(thumb) = extract_video_thumb_ffmpeg(&ffmpeg, path, edge)
        {
            return Ok(ready(thumb));
        }
        #[cfg(windows)]
        if let Ok(mut frames) = crate::win::extract_video_keyframes_mf(path, 1, edge)
            && !frames.is_empty()
        {
            return Ok(ready(frames.swap_remove(0)));
        }
        let info = probe_container(&window);
        let (width, height) = (info.width.unwrap_or(320), info.height.unwrap_or(180));
        return Ok(DecodedThumb {
            thumb: poster(width, height, edge),
            is_placeholder: true,
        });
    }
    Err(MediaError::message(format!(
        "no thumbnail decoder for {}",
        path.display()
    )))
}

/// Locate `ffmpeg` under `<data_dir>/bin/ffmpeg(.exe)` (or `SEIRI_DATA_DIR` / `%LOCALAPPDATA%\Seiri\bin`) or `PATH`.
#[must_use]
pub fn find_ffmpeg_path(data_dir: Option<&Path>) -> Option<PathBuf> {
    let exe_name = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };

    let candidate_data_dir = data_dir.map(Path::to_path_buf).or_else(|| {
        std::env::var_os("SEIRI_DATA_DIR")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("Seiri")))
    });
    if let Some(dir) = candidate_data_dir {
        let bundled = dir.join("bin").join(exe_name);
        if bundled.is_file() {
            return Some(bundled);
        }
    }

    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let cand = dir.join(exe_name);
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

/// Arguments that remux one video into H.264 + AAC so MFPlay can open it.
///
/// MFPlay returns `E_NOTIMPL` from `Play` for AV1 (and for xHE-AAC in the same
/// file). The optional audio map (`0:a:0?`) keeps video-only files working.
/// The original file is only an input.
#[must_use]
pub fn h264_playback_args(input: &Path, output: &Path) -> Vec<std::ffi::OsString> {
    let input = seiri_core::strip_verbatim_path(input);
    let output = seiri_core::strip_verbatim_path(output);
    ["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-i"]
        .into_iter()
        .map(std::ffi::OsString::from)
        .chain(std::iter::once(input.into_os_string()))
        .chain(
            [
                "-map",
                "0:v:0",
                "-map",
                "0:a:0?",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-crf",
                "23",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-profile:a",
                "aac_low",
                "-movflags",
                "+faststart",
            ]
            .into_iter()
            .map(std::ffi::OsString::from),
        )
        .chain(std::iter::once(output.into_os_string()))
        .collect()
}

/// Build the `ffmpeg` CLI arguments for scene-change keyframe extraction.
#[must_use]
pub fn build_ffmpeg_scene_args(
    input: &Path,
    out_pattern: &Path,
    target_count: u32,
    edge: u32,
) -> Vec<String> {
    let count = target_count.clamp(1, 16);
    let edge = edge.max(224);
    let clean_input = seiri_core::strip_verbatim_path(input);
    vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
        "-y".to_string(),
        "-i".to_string(),
        clean_input.to_string_lossy().into_owned(),
        "-vf".to_string(),
        format!(
            "select='gt(scene,0.25)',scale=w={edge}:h={edge}:force_original_aspect_ratio=decrease"
        ),
        "-vsync".to_string(),
        "vfr".to_string(),
        "-frames:v".to_string(),
        count.to_string(),
        out_pattern.to_string_lossy().into_owned(),
    ]
}

/// Parse `Duration: HH:MM:SS.xx` from `ffmpeg -i <input>` stderr output.
#[must_use]
pub fn parse_ffmpeg_duration_secs(stderr: &str) -> Option<f64> {
    for line in stderr.lines() {
        let Some(pos) = line.find("Duration:") else {
            continue;
        };
        let rest = line[pos + "Duration:".len()..].trim_start();
        let token = rest.split(',').next()?.trim();
        if token.eq_ignore_ascii_case("N/A") {
            continue;
        }
        let mut parts = token.split(':');
        let hours = parts.next()?.parse::<f64>().ok()?;
        let mins = parts.next()?.parse::<f64>().ok()?;
        let secs = parts.next()?.parse::<f64>().ok()?;
        let total = hours * 3600.0 + mins * 60.0 + secs;
        if total.is_finite() && total > 0.0 {
            return Some(total);
        }
    }
    None
}

fn new_ffmpeg_command(ffmpeg: &Path) -> std::process::Command {
    let mut cmd = std::process::Command::new(ffmpeg);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn extract_video_keyframes_ffmpeg(
    ffmpeg: &Path,
    path: &Path,
    target_count: u32,
    edge: u32,
) -> Result<Vec<RgbaThumb>, MediaError> {
    struct TempDirGuard(PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_dir =
        std::env::temp_dir().join(format!("seiri-ffmpeg-kf-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&tmp_dir)?;
    let _guard = TempDirGuard(tmp_dir.clone());

    let scene_pattern = tmp_dir.join("scene_%04d.png");
    let scene_args = build_ffmpeg_scene_args(path, &scene_pattern, target_count, edge);
    let scene_out = new_ffmpeg_command(ffmpeg).args(&scene_args).output()?;
    if !scene_out.status.success() && scene_out.stderr.is_empty() {
        return Err(MediaError::message("ffmpeg scene extraction failed"));
    }

    let mut frames = decode_sorted_pngs(&tmp_dir, "scene_")?;
    let clean_input = seiri_core::strip_verbatim_path(path);
    let min_expected = (target_count as usize).min(4);
    if frames.len() < min_expected {
        let needed = (target_count as usize).saturating_sub(frames.len());
        if needed > 0
            && let Some(duration) = probe_duration_ffmpeg(ffmpeg, &clean_input)
        {
            for i in 0..needed {
                let frac = if needed == 1 {
                    0.5
                } else {
                    0.10 + 0.80 * (i as f64 / (needed - 1) as f64)
                };
                let ts = (duration * frac).max(0.0);
                let out_path = tmp_dir.join(format!("even_{i:04}.png"));
                let _ = new_ffmpeg_command(ffmpeg)
                    .args([
                        "-hide_banner",
                        "-loglevel",
                        "error",
                        "-y",
                        "-ss",
                        &format!("{ts:.3}"),
                        "-i",
                    ])
                    .arg(&clean_input)
                    .args([
                        "-frames:v",
                        "1",
                        "-vf",
                        &format!("scale=w={edge}:h={edge}:force_original_aspect_ratio=decrease"),
                    ])
                    .arg(&out_path)
                    .output();
            }
            let even_frames = decode_sorted_pngs(&tmp_dir, "even_")?;
            for frame in even_frames {
                if frames.len() >= target_count as usize {
                    break;
                }
                frames.push(frame);
            }
        }
    }

    frames.truncate(target_count as usize);
    if frames.is_empty() {
        return Err(MediaError::message("ffmpeg yielded zero keyframes"));
    }
    Ok(frames)
}

fn extract_video_thumb_ffmpeg(
    ffmpeg: &Path,
    path: &Path,
    edge: u32,
) -> Result<RgbaThumb, MediaError> {
    struct TempDirGuard(PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let edge = edge.max(64);
    let clean_input = seiri_core::strip_verbatim_path(path);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_dir =
        std::env::temp_dir().join(format!("seiri-ffmpeg-thumb-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&tmp_dir)?;
    let _guard = TempDirGuard(tmp_dir.clone());
    let out_path = tmp_dir.join("thumb.png");

    let scale = format!("scale=w={edge}:h={edge}:force_original_aspect_ratio=decrease");
    // Fast seek into 1s avoids initial black fade-ins; fall back to frame 0 for < 1s clips.
    for seek in [true, false] {
        let mut cmd = new_ffmpeg_command(ffmpeg);
        cmd.args(["-hide_banner", "-loglevel", "error", "-y"]);
        if seek {
            cmd.args(["-ss", "1"]);
        }
        cmd.arg("-i").arg(&clean_input).args([
            "-frames:v",
            "1",
            "-vf",
            if seek {
                &scale
            } else {
                // Use thumbnail filter when seeking failed on short clips.
                ""
            },
        ]);
        if !seek {
            // Reconstruct args cleanly so empty string isn't passed.
            cmd = new_ffmpeg_command(ffmpeg);
            cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
                .arg(&clean_input)
                .args(["-frames:v", "1", "-vf", &format!("thumbnail,{scale}")]);
        }
        cmd.arg(&out_path);
        let _ = cmd.output();
        if out_path.is_file()
            && let Ok(img) = image::open(&out_path)
        {
            return Ok(fit_image(&img, edge));
        }
    }
    Err(MediaError::message("ffmpeg thumbnail decode failed"))
}

pub(crate) fn probe_duration_ffmpeg(ffmpeg: &Path, path: &Path) -> Option<f64> {
    let clean_input = seiri_core::strip_verbatim_path(path);
    let out = new_ffmpeg_command(ffmpeg)
        .args(["-hide_banner", "-i"])
        .arg(&clean_input)
        .output()
        .ok()?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    parse_ffmpeg_duration_secs(&stderr)
}

fn decode_sorted_pngs(dir: &Path, prefix: &str) -> Result<Vec<RgbaThumb>, MediaError> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(prefix) && n.ends_with(".png"))
        })
        .collect();
    paths.sort();

    let mut out = Vec::with_capacity(paths.len());
    for p in paths {
        if let Ok(img) = image::open(&p) {
            out.push(RgbaThumb::from_rgba(&img.to_rgba8()));
        }
    }
    Ok(out)
}

/// Extract up to `count` keyframes (`1..=16`) for video tagging (`M6-T03`, `Phase D`).
/// Prefers `ffmpeg` scene-change sampling (`select='gt(scene,0.25)'`, supplemented with
/// evenly spaced frames on short/static clips) when `ffmpeg` is available, falling back
/// cleanly to Windows Media Foundation (`extract_video_keyframes_mf`) and finally `decode_thumbnail`.
///
/// # Errors
///
/// Returns an error when even the fallback thumbnail decode fails.
pub fn extract_video_keyframes(
    path: &Path,
    count: u32,
    edge: u32,
) -> Result<Vec<RgbaThumb>, MediaError> {
    let count = count.clamp(1, 16);
    let edge = edge.max(224);
    if let Some(ffmpeg) = find_ffmpeg_path(None)
        && let Ok(frames) = extract_video_keyframes_ffmpeg(&ffmpeg, path, count, edge)
        && !frames.is_empty()
    {
        return Ok(frames);
    }
    #[cfg(windows)]
    if let Ok(frames) = crate::win::extract_video_keyframes_mf(path, count, edge)
        && !frames.is_empty()
    {
        return Ok(frames);
    }
    Ok(vec![decode_thumbnail(path, edge)?])
}

fn read_prefix(path: &Path, limit: u64) -> Result<Vec<u8>, MediaError> {
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len().min(limit);
    let mut bytes = vec![0u8; usize::try_from(len).unwrap_or(0)];
    use std::io::Read;
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn fit_image(image: &DynamicImage, edge: u32) -> RgbaThumb {
    let (width, height) = fit_size(image.width(), image.height(), edge);
    let fitted = if (width, height) == image.dimensions() {
        image.to_rgba8()
    } else {
        image
            .resize_exact(width, height, FilterType::Triangle)
            .to_rgba8()
    };
    RgbaThumb::from_rgba(&fitted)
}

#[cfg(windows)]
fn fit_thumb(thumb: &RgbaThumb, edge: u32) -> RgbaThumb {
    if thumb.width.max(thumb.height) <= edge {
        return thumb.clone();
    }
    let image = RgbaImage::from_raw(thumb.width, thumb.height, thumb.pixels.clone())
        .map(DynamicImage::ImageRgba8);
    match image {
        Some(image) => fit_image(&image, edge),
        None => thumb.clone(),
    }
}

fn poster(width: u32, height: u32, edge: u32) -> RgbaThumb {
    let (width, height) = fit_size(width, height, edge);
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for _ in 0..width * height {
        pixels.extend_from_slice(&[32, 48, 64, 255]);
    }
    RgbaThumb {
        width,
        height,
        pixels,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, ImageFormat, Rgb};
    use std::io::Cursor;

    #[test]
    fn h264_playback_args_match_the_mfplay_fallback_and_strip_verbatim_paths() {
        let args = h264_playback_args(
            Path::new(r"\\?\C:\Users\A B\動画.mp4"),
            Path::new(r"\\?\C:\Temp\out.mp4"),
        );
        let text: Vec<String> = args
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert!(text.windows(2).any(|pair| pair == ["-c:v", "libx264"]));
        assert!(text.windows(2).any(|pair| pair == ["-c:a", "aac"]));
        assert!(
            text.windows(2)
                .any(|pair| pair == ["-profile:a", "aac_low"])
        );
        assert!(text.windows(2).any(|pair| pair == ["-map", "0:v:0"]));
        assert!(text.windows(2).any(|pair| pair == ["-map", "0:a:0?"]));
        assert!(text.iter().any(|arg| arg == "ultrafast"));
        assert!(text.iter().any(|arg| arg == "+faststart"));
        assert!(text.iter().any(|arg| arg == r"C:\Users\A B\動画.mp4"));
        assert_eq!(text.last().map(String::as_str), Some(r"C:\Temp\out.mp4"));
        assert!(!text.iter().any(|arg| arg.starts_with(r"\\?\")));
    }

    #[test]
    fn fit_preserves_aspect_inside_the_edge() {
        assert_eq!(fit_size(400, 200, 100), (100, 50));
        assert_eq!(fit_size(20, 10, 100), (20, 10));
    }

    #[test]
    fn decodes_png_and_an_embedded_jpeg_heic_and_an_mp4_poster() {
        let dir = std::env::temp_dir().join(format!(
            "seiri-dec-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("a.png");
        let image: ImageBuffer<Rgb<u8>, Vec<u8>> =
            ImageBuffer::from_fn(30, 10, |_, _| Rgb([0, 0, 255]));
        image.save(&png).unwrap();
        let thumb = decode_thumbnail(&png, 16).unwrap();
        assert_eq!(thumb.width, 16);
        assert!(thumb.height >= 1);

        let mut jpeg = Vec::new();
        DynamicImage::ImageRgb8(image)
            .write_to(&mut Cursor::new(&mut jpeg), ImageFormat::Jpeg)
            .unwrap();
        let mut heic = b"ftypheic".to_vec();
        heic.extend_from_slice(&jpeg);
        let heic_path = dir.join("b.heic");
        std::fs::write(&heic_path, heic).unwrap();
        let heic_thumb = decode_thumbnail(&heic_path, 64).unwrap();
        assert!(heic_thumb.width > 0 && heic_thumb.height > 0);

        let mut mp4 = b"....ftyp".to_vec();
        mp4.extend_from_slice(b"mvhd");
        let mut payload = vec![0u8; 24];
        payload[12..16].copy_from_slice(&1000u32.to_be_bytes());
        payload[16..20].copy_from_slice(&1500u32.to_be_bytes());
        mp4.extend_from_slice(&payload);
        mp4.extend_from_slice(b"tkhd");
        let mut track = vec![0u8; 84];
        track[76..80].copy_from_slice(&(640u32 << 16).to_be_bytes());
        track[80..84].copy_from_slice(&(360u32 << 16).to_be_bytes());
        mp4.extend_from_slice(&track);
        let mp4_path = dir.join("c.mp4");
        std::fs::write(&mp4_path, mp4).unwrap();
        let poster = decode_thumbnail_checked(&mp4_path, 160).unwrap();
        assert_eq!(poster.thumb.width, 160);
        assert_eq!(poster.thumb.height, 90);
        assert!(poster.is_placeholder);
        let img_checked = decode_thumbnail_checked(&png, 16).unwrap();
        assert!(!img_checked.is_placeholder);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn ffmpeg_duration_parser_and_scene_args_and_discovery() {
        let stderr = "Input #0, mov,mp4,m4a:\n  Duration: 00:02:15.50, start: 0.000000, bitrate: 1200 kb/s\n";
        let dur = parse_ffmpeg_duration_secs(stderr).unwrap();
        assert!((dur - 135.5).abs() < 1e-6);
        assert!(parse_ffmpeg_duration_secs("Duration: N/A, bitrate: N/A").is_none());

        let args = build_ffmpeg_scene_args(
            Path::new(r"\\?\C:\clips\sample.mp4"),
            Path::new("C:/tmp/scene_%04d.png"),
            12,
            448,
        );
        assert!(args.windows(2).any(|w| w == ["-i", r"C:\clips\sample.mp4"]));
        let unc_args = build_ffmpeg_scene_args(
            Path::new(r"\\?\UNC\server\share\sample.mp4"),
            Path::new("C:/tmp/scene_%04d.png"),
            8,
            448,
        );
        assert!(
            unc_args
                .windows(2)
                .any(|w| w == ["-i", r"\\server\share\sample.mp4"])
        );
        assert!(args.iter().any(|a| a.contains("select='gt(scene,0.25)'")));
        assert!(
            args.iter()
                .any(|a| a.contains("force_original_aspect_ratio=decrease"))
        );
        assert!(args.windows(2).any(|w| w == ["-frames:v", "12"]));

        let dir = std::env::temp_dir().join(format!(
            "seiri-ffmpeg-find-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let exe = bin.join(if cfg!(windows) {
            "ffmpeg.exe"
        } else {
            "ffmpeg"
        });
        std::fs::write(&exe, b"stub").unwrap();
        assert_eq!(find_ffmpeg_path(Some(&dir)), Some(exe));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn effective_animated_edge_caps_large_sequences_within_budget() {
        // 1920x1080 x 149 frames at 2560px would exceed 1.2 GiB; budget must downscale it.
        let edge = effective_animated_edge(1920, 1080, 149, 2560, MAX_ANIMATED_BYTES);
        let (w, h) = fit_size(1920, 1080, edge);
        let bytes = (w as u64) * (h as u64) * 4 * 149;
        assert!(edge < 1000, "expected downscaled edge, got {edge}");
        assert!(bytes <= MAX_ANIMATED_BYTES as u64, "bytes {bytes} > budget");

        // Small animation stays at full requested edge.
        assert_eq!(
            effective_animated_edge(400, 300, 12, 1600, MAX_ANIMATED_BYTES),
            1600
        );
    }

    #[test]
    fn decode_preview_frames_plays_mislabeled_gif_with_jpg_extension() {
        use image::codecs::gif::GifEncoder;
        use image::{Delay, Frame, Rgba};

        let dir = std::env::temp_dir().join(format!(
            "seiri-mislabeled-gif-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("reddit_anim.jpg");
        let file = std::fs::File::create(&path).unwrap();
        let mut enc = GifEncoder::new(file);
        let f1 = RgbaImage::from_pixel(4, 4, Rgba([255, 0, 0, 255]));
        let f2 = RgbaImage::from_pixel(4, 4, Rgba([0, 0, 255, 255]));
        enc.encode_frames(vec![
            Frame::from_parts(f1, 0, 0, Delay::from_numer_denom_ms(100, 1)),
            Frame::from_parts(f2, 0, 0, Delay::from_numer_denom_ms(100, 1)),
        ])
        .unwrap();
        drop(enc);

        let frames = decode_preview_frames(&path, 512).unwrap();
        assert_eq!(frames.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
