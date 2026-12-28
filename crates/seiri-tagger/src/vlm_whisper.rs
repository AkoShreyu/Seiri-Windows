//! Subprocess runners for multimodal GGUF VLM captioning (`llama-mtmd-cli.exe`)
//! and video audio speech transcription (`ffmpeg.exe` + `whisper-cli.exe`, `Item #6`).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use seiri_media::{encode_rgba_png_to_path, extract_video_keyframes, find_ffmpeg_path};
use serde::Deserialize;

use crate::catalog::{
    ModelCatalogEntry, TagMediaKind, resolve_model_gguf_paths, resolve_whisper_model_path,
};
use crate::llama_runtime::llama_runtime_status;
use crate::whisper_runtime::whisper_runtime_status;
use crate::{TaggerError, models_directory};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

static TMP_RUN_SEQ: AtomicU64 = AtomicU64::new(1);

/// Current UTC timestamp formatted as RFC 3339 (`YYYY-MM-DDTHH:MM:SSZ`).
#[must_use]
pub fn current_utc_iso_string() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format_unix_utc(secs)
}

#[must_use]
pub fn format_unix_utc(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3_600;
    let min = (rem % 3_600) / 60;
    let sec = rem % 60;
    // Howard Hinnant's civil-from-days algorithm.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{min:02}:{sec:02}Z")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptionOutcome {
    pub model_id: String,
    pub text: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TranscribeOutcome {
    Transcribed {
        model_id: String,
        text: String,
        lang: Option<String>,
        updated_at: String,
    },
    NoAudioStream,
}

struct TempDirGuard(PathBuf);
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn new_temp_run_dir(prefix: &str) -> Result<TempDirGuard, TaggerError> {
    let seq = TMP_RUN_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("{prefix}-{}-{seq}", std::process::id()));
    fs::create_dir_all(&dir)?;
    Ok(TempDirGuard(dir))
}

fn hidden_command(program: &Path) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

/// Generate an uncensored natural-language caption for an image or video via `llama-mtmd-cli`.
///
/// # Errors
///
/// Returns [`TaggerError`] if the runtime or model weights are missing, media type is unsupported,
/// frame preparation fails, or `llama-mtmd-cli` returns an error.
pub fn caption_media_with_llama(
    data_dir: &Path,
    entry: &ModelCatalogEntry,
    media_path: &Path,
    media_kind: TagMediaKind,
    video_keyframes: u32,
) -> Result<CaptionOutcome, TaggerError> {
    if !entry.is_captioner() || !entry.supports_media(media_kind) {
        return Err(TaggerError::InvalidModel(format!(
            "{} does not support {:?}",
            entry.display_name, media_kind
        )));
    }
    let runtime = llama_runtime_status(data_dir);
    let cli = runtime.path.ok_or_else(|| {
        TaggerError::InvalidModel(
            "llama.cpp runtime not installed — install it in Settings → Tagging & Models"
                .to_string(),
        )
    })?;
    let models_dir = models_directory(data_dir);
    let (model_gguf, mmproj_gguf) =
        resolve_model_gguf_paths(&models_dir, entry).ok_or_else(|| {
            TaggerError::InvalidModel(format!(
                "GGUF/mmproj files missing for '{}' under {}",
                entry.id,
                models_dir.display()
            ))
        })?;

    let clean_media = seiri_core::strip_verbatim_path(media_path);
    let _tmp_guard = new_temp_run_dir("seiri-vlm")?;
    let mut image_args: Vec<PathBuf> = Vec::new();
    let prompt: &str = if media_kind == TagMediaKind::Video {
        let count = video_keyframes.clamp(1, 4);
        let frames = extract_video_keyframes(&clean_media, count, 672)
            .map_err(|e| TaggerError::InvalidModel(format!("video keyframe decode: {e}")))?;
        if frames.is_empty() {
            return Err(TaggerError::InvalidModel(
                "no keyframes could be extracted from video".to_string(),
            ));
        }
        for (ix, frame) in frames.iter().enumerate() {
            let p = _tmp_guard.0.join(format!("frame_{ix:02}.png"));
            encode_rgba_png_to_path(&p, &frame.pixels, frame.width, frame.height)
                .map_err(|e| TaggerError::InvalidModel(format!("PNG encode failed: {e}")))?;
            image_args.push(p);
        }
        "Describe what is shown and happening across these video keyframes concisely and accurately."
    } else {
        let ext = clean_media
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        // llama.cpp stb_image handles JPG/PNG/BMP natively; convert WebP/AVIF/HEIC/GIF to PNG cleanly.
        if matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "bmp") {
            image_args.push(clean_media);
        } else {
            let thumb = seiri_media::decode_thumbnail(&clean_media, 1024)
                .map_err(|e| TaggerError::InvalidModel(format!("image decode failed: {e}")))?;
            let p = _tmp_guard.0.join("input.png");
            encode_rgba_png_to_path(&p, &thumb.pixels, thumb.width, thumb.height)
                .map_err(|e| TaggerError::InvalidModel(format!("PNG encode failed: {e}")))?;
            image_args.push(p);
        }
        "Describe this image in clear, detailed natural language."
    };

    let mut cmd = hidden_command(&cli);
    cmd.arg("-m")
        .arg(&model_gguf)
        .arg("--mmproj")
        .arg(&mmproj_gguf)
        .arg("-c")
        .arg("4096")
        .arg("-n")
        .arg("512")
        .arg("--temp")
        .arg("0.2")
        .arg("-ngl")
        .arg("99");
    for img in &image_args {
        cmd.arg("--image").arg(img);
    }
    cmd.arg("-p").arg(prompt);

    let output = cmd.output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let snippet = stderr.lines().last().unwrap_or("llama-mtmd-cli failed");
        return Err(TaggerError::InvalidModel(format!(
            "captioner exited with {}: {snippet}",
            output.status
        )));
    }
    let text = clean_llama_stdout(&String::from_utf8_lossy(&output.stdout));
    if text.is_empty() {
        return Err(TaggerError::InvalidModel(
            "captioner returned empty output".to_string(),
        ));
    }

    Ok(CaptionOutcome {
        model_id: entry.id.clone(),
        text,
        updated_at: current_utc_iso_string(),
    })
}

fn clean_llama_stdout(raw: &str) -> String {
    let mut s = raw.trim();
    loop {
        let next = s
            .trim_end_matches("[end of text]")
            .trim_end_matches("<|im_end|>")
            .trim_end_matches("<|eot_id|>")
            .trim();
        if next.len() == s.len() {
            return next.to_string();
        }
        s = next;
    }
}

#[derive(Debug, Deserialize)]
struct WhisperJsonOutput {
    #[serde(default)]
    result: Option<WhisperJsonResult>,
    #[serde(default)]
    transcription: Vec<WhisperJsonSegment>,
}

#[derive(Debug, Deserialize)]
struct WhisperJsonResult {
    #[serde(default)]
    language: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WhisperJsonSegment {
    #[serde(default)]
    text: String,
}

/// Extract audio from `video_path` via `ffmpeg` (16 kHz mono WAV) and transcribe with `whisper-cli`.
///
/// Returns [`TranscribeOutcome::NoAudioStream`] cleanly when `video_path` has no audio stream.
///
/// # Errors
///
/// Returns [`TaggerError`] if runtimes/model files are missing or `whisper-cli` fails.
pub fn transcribe_video_with_whisper(
    data_dir: &Path,
    entry: &ModelCatalogEntry,
    video_path: &Path,
) -> Result<TranscribeOutcome, TaggerError> {
    if !entry.is_transcriber() {
        return Err(TaggerError::InvalidModel(format!(
            "{} is not an audio transcriber",
            entry.display_name
        )));
    }
    let ffmpeg = find_ffmpeg_path(Some(data_dir)).ok_or_else(|| {
        TaggerError::InvalidModel(
            "ffmpeg is required to extract video audio — install it in Settings → Tagging & Models"
                .to_string(),
        )
    })?;
    let runtime = whisper_runtime_status(data_dir);
    let cli = runtime.path.ok_or_else(|| {
        TaggerError::InvalidModel(
            "whisper.cpp runtime not installed — install it in Settings → Tagging & Models"
                .to_string(),
        )
    })?;
    let models_dir = models_directory(data_dir);
    let model_bin = resolve_whisper_model_path(&models_dir, entry).ok_or_else(|| {
        TaggerError::InvalidModel(format!(
            "Whisper GGML weights missing for '{}' under {}",
            entry.id,
            models_dir.display()
        ))
    })?;

    let tmp_dir = new_temp_run_dir("seiri-whisper")?;
    let clean_video = seiri_core::strip_verbatim_path(video_path);
    let wav_path = tmp_dir.0.join("audio.wav");
    let out_prefix = tmp_dir.0.join("transcript");

    let ff_out = hidden_command(&ffmpeg)
        .arg("-v")
        .arg("error")
        .arg("-y")
        .arg("-i")
        .arg(&clean_video)
        .arg("-vn")
        .arg("-ac")
        .arg("1")
        .arg("-ar")
        .arg("16000")
        .arg("-c:a")
        .arg("pcm_s16le")
        .arg(&wav_path)
        .output()?;

    if !ff_out.status.success() {
        let stderr = String::from_utf8_lossy(&ff_out.stderr).to_ascii_lowercase();
        if stderr.contains("does not contain any stream")
            || stderr.contains("no audio")
            || !wav_path.is_file()
        {
            return Ok(TranscribeOutcome::NoAudioStream);
        }
        return Err(TaggerError::InvalidModel(format!(
            "ffmpeg audio extraction failed: {}",
            stderr.trim()
        )));
    }
    let wav_size = fs::metadata(&wav_path).map(|m| m.len()).unwrap_or(0);
    if wav_size <= 44 {
        return Ok(TranscribeOutcome::NoAudioStream);
    }

    let wh_out = hidden_command(&cli)
        .arg("-m")
        .arg(&model_bin)
        .arg("-f")
        .arg(&wav_path)
        .arg("-l")
        .arg("auto")
        .arg("-nt")
        .arg("-oj")
        .arg("-of")
        .arg(&out_prefix)
        .output()?;

    if !wh_out.status.success() {
        let stderr = String::from_utf8_lossy(&wh_out.stderr);
        let snippet = stderr.lines().last().unwrap_or("whisper-cli failed");
        return Err(TaggerError::InvalidModel(format!(
            "whisper-cli exited with {}: {snippet}",
            wh_out.status
        )));
    }

    let json_path = out_prefix.with_extension("json");
    let (text, lang) = if let Ok(raw_json) = fs::read_to_string(&json_path)
        && let Ok(parsed) = serde_json::from_str::<WhisperJsonOutput>(&raw_json)
    {
        let joined = parsed
            .transcription
            .into_iter()
            .map(|seg| seg.text.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let lang = parsed
            .result
            .and_then(|r| r.language)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        (joined, lang)
    } else {
        (
            String::from_utf8_lossy(&wh_out.stdout).trim().to_string(),
            None,
        )
    };

    Ok(TranscribeOutcome::Transcribed {
        model_id: entry.id.clone(),
        text,
        lang,
        updated_at: current_utc_iso_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unix_utc_formats_known_epoch_cleanly() {
        assert_eq!(format_unix_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_unix_utc(1_735_344_000), "2024-12-28T00:00:00Z");
    }

    #[test]
    fn clean_llama_stdout_strips_eos_tokens() {
        assert_eq!(
            clean_llama_stdout("  hello world <|im_end|> [end of text]  "),
            "hello world"
        );
    }

    #[test]
    fn whisper_json_parses_text_and_language() {
        let json = r#"{
            "result": { "language": "en" },
            "transcription": [
                { "text": " Hello there. " },
                { "text": "General Kenobi. " }
            ]
        }"#;
        let parsed: WhisperJsonOutput = serde_json::from_str(json).unwrap();
        let text = parsed
            .transcription
            .into_iter()
            .map(|s| s.text.trim().to_string())
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(text, "Hello there. General Kenobi.");
        assert_eq!(parsed.result.unwrap().language.as_deref(), Some("en"));
    }
}
