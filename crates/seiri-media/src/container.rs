//! Duration and pixel size from ISOBMFF (MP4/MOV) and AVI headers.
//! No video frames are decoded here.

/// Dimensions and duration read from a container header.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ContainerInfo {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub duration_ms: Option<i64>,
}

/// Read `mvhd` / `mehd` / `sidx` / `mdhd` / `tkhd` or an AVI `avih` chunk from `bytes`.
#[must_use]
pub fn probe_container(bytes: &[u8]) -> ContainerInfo {
    let mut info = ContainerInfo::default();
    let mut mvhd_timescale: Option<u32> = None;
    let mut mehd_duration_ms: Option<i64> = None;
    let mut sidx_duration_ms: Option<i64> = None;
    let mut mdhd_duration_ms: Option<i64> = None;

    scan_fourcc(bytes, b"mvhd", |payload| {
        parse_mvhd(payload, &mut info, &mut mvhd_timescale)
    });
    scan_fourcc(bytes, b"mehd", |payload| {
        parse_mehd(payload, mvhd_timescale, &mut mehd_duration_ms)
    });
    scan_fourcc(bytes, b"sidx", |payload| {
        parse_sidx(payload, &mut sidx_duration_ms)
    });
    scan_fourcc(bytes, b"mdhd", |payload| {
        parse_mdhd(payload, &mut mdhd_duration_ms)
    });
    scan_fourcc(bytes, b"tkhd", |payload| parse_tkhd(payload, &mut info));

    if info.duration_ms.is_none() {
        info.duration_ms = mehd_duration_ms.or(sidx_duration_ms).or(mdhd_duration_ms);
    }
    if info.duration_ms.is_none()
        && info.width.is_none()
        && let Some(avi) = probe_avi(bytes)
    {
        return avi;
    }
    info
}

/// Magic-byte animated image container detected from the leading header bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SniffedAnimFormat {
    Gif,
    Webp,
}

/// Sniff GIF or WebP container format from the first bytes of a file (ignoring extension).
#[must_use]
pub fn sniff_anim_format(header: &[u8]) -> Option<SniffedAnimFormat> {
    if header.len() >= 6 && (header.starts_with(b"GIF87a") || header.starts_with(b"GIF89a")) {
        return Some(SniffedAnimFormat::Gif);
    }
    if header.len() >= 12 && &header[0..4] == b"RIFF" && &header[8..12] == b"WEBP" {
        return Some(SniffedAnimFormat::Webp);
    }
    None
}

/// Fast zero-decode WebP animation check via `VP8X` animation flag (`0x02`) or `ANIM` chunk.
#[must_use]
pub fn is_animated_webp(bytes: &[u8]) -> bool {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return false;
    }
    let mut pos = 12usize;
    let limit = bytes.len().min(128 * 1024);
    while pos + 8 <= limit {
        let fourcc = &bytes[pos..pos + 4];
        let chunk_size =
            u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap_or([0; 4])) as usize;
        let payload_start = pos + 8;
        if fourcc == b"ANIM" {
            return true;
        }
        if fourcc == b"VP8X" && payload_start < bytes.len() {
            return (bytes[payload_start] & 0x02) != 0;
        }
        let padded = chunk_size.saturating_add(chunk_size & 1);
        match payload_start.checked_add(padded) {
            Some(next) if next > pos => pos = next,
            _ => break,
        }
    }
    false
}

/// Fast zero-decode GIF header walk returning `(width, height, frame_count_up_to_max)`.
/// Uses seeking over sub-blocks so even large multi-megabyte GIFs finish in milliseconds.
#[must_use]
pub fn gif_header_info(path: &std::path::Path, max_frames: usize) -> Option<(u32, u32, usize)> {
    use std::io::{BufReader, Read, Seek, SeekFrom};

    let file = std::fs::File::open(path).ok()?;
    let mut r = BufReader::with_capacity(32 * 1024, file);
    let mut hdr = [0u8; 13];
    r.read_exact(&mut hdr).ok()?;
    if !hdr.starts_with(b"GIF87a") && !hdr.starts_with(b"GIF89a") {
        return None;
    }
    let width = u32::from(u16::from_le_bytes([hdr[6], hdr[7]]));
    let height = u32::from(u16::from_le_bytes([hdr[8], hdr[9]]));
    let packed = hdr[10];
    if (packed & 0x80) != 0 {
        let gct_bytes = 3i64 * (1i64 << ((packed & 0x07) + 1));
        r.seek(SeekFrom::Current(gct_bytes)).ok()?;
    }

    let skip_sub_blocks = |reader: &mut BufReader<std::fs::File>| -> Option<()> {
        let mut len_buf = [0u8; 1];
        loop {
            reader.read_exact(&mut len_buf).ok()?;
            let len = i64::from(len_buf[0]);
            if len == 0 {
                return Some(());
            }
            reader.seek(SeekFrom::Current(len)).ok()?;
        }
    };

    let mut frames = 0usize;
    let mut tag = [0u8; 1];
    while r.read_exact(&mut tag).is_ok() {
        match tag[0] {
            0x3B => break, // Trailer
            0x21 => {
                // Extension introducer + label byte + sub-blocks
                r.seek(SeekFrom::Current(1)).ok()?;
                skip_sub_blocks(&mut r)?;
            }
            0x2C => {
                // Image descriptor (9 bytes remaining after 0x2C)
                frames += 1;
                if frames >= max_frames {
                    return Some((width, height, frames));
                }
                let mut desc = [0u8; 9];
                r.read_exact(&mut desc).ok()?;
                let local_packed = desc[8];
                if (local_packed & 0x80) != 0 {
                    let lct_bytes = 3i64 * (1i64 << ((local_packed & 0x07) + 1));
                    r.seek(SeekFrom::Current(lct_bytes)).ok()?;
                }
                // LZW minimum code size byte + image data sub-blocks
                r.seek(SeekFrom::Current(1)).ok()?;
                skip_sub_blocks(&mut r)?;
            }
            _ => break,
        }
    }
    Some((width, height, frames))
}

/// Returns `true` when `path` is a GIF container with 2 or more frames.
#[must_use]
pub fn is_animated_gif(path: &std::path::Path) -> bool {
    gif_header_info(path, 2).is_some_and(|(_, _, n)| n >= 2)
}

/// First JPEG bit-stream embedded in a non-JPEG container, when one is present.
#[must_use]
pub fn find_embedded_jpeg(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut index = 0;
    while index + 4 < bytes.len() {
        if bytes[index] == 0xFF && bytes[index + 1] == 0xD8 && bytes[index + 2] == 0xFF {
            let marker = bytes[index + 3];
            if matches!(marker, 0xE0 | 0xE1 | 0xDB | 0xC0 | 0xC4 | 0xDA | 0xFE)
                && let Some(end) = find_eoi(bytes, index + 2)
            {
                return Some(bytes[index..end].to_vec());
            }
        }
        index += 1;
    }
    None
}

fn scan_fourcc(bytes: &[u8], tag: &[u8; 4], mut visit: impl FnMut(&[u8])) {
    let mut start = 0;
    while start + 4 <= bytes.len() {
        let Some(rel) = bytes[start..].windows(4).position(|window| window == tag) else {
            break;
        };
        let at = start + rel;
        visit(bytes.get(at + 4..).unwrap_or_default());
        start = at + 4;
    }
}

fn parse_mvhd(payload: &[u8], info: &mut ContainerInfo, mvhd_timescale: &mut Option<u32>) {
    if payload.is_empty() {
        return;
    }
    let version = payload[0];
    let (timescale, duration) = if version == 0 && payload.len() >= 20 {
        (
            u32::from_be_bytes(payload[12..16].try_into().unwrap_or([0; 4])),
            u64::from(u32::from_be_bytes(
                payload[16..20].try_into().unwrap_or([0; 4]),
            )),
        )
    } else if version == 1 && payload.len() >= 32 {
        (
            u32::from_be_bytes(payload[20..24].try_into().unwrap_or([0; 4])),
            u64::from_be_bytes(payload[24..32].try_into().unwrap_or([0; 8])),
        )
    } else {
        return;
    };
    if timescale == 0 {
        return;
    }
    if mvhd_timescale.is_none() {
        *mvhd_timescale = Some(timescale);
    }
    if duration > 0 && info.duration_ms.is_none() {
        info.duration_ms = Some(
            i64::try_from(duration.saturating_mul(1000) / u64::from(timescale)).unwrap_or(i64::MAX),
        );
    }
}

fn parse_mehd(payload: &[u8], mvhd_timescale: Option<u32>, out_ms: &mut Option<i64>) {
    if out_ms.is_some() || payload.is_empty() {
        return;
    }
    let Some(timescale) = mvhd_timescale.filter(|&ts| ts > 0) else {
        return;
    };
    let version = payload[0];
    let frag_duration = if version == 0 && payload.len() >= 8 {
        u64::from(u32::from_be_bytes(
            payload[4..8].try_into().unwrap_or([0; 4]),
        ))
    } else if version == 1 && payload.len() >= 12 {
        u64::from_be_bytes(payload[4..12].try_into().unwrap_or([0; 8]))
    } else {
        return;
    };
    if frag_duration > 0 {
        *out_ms = Some(
            i64::try_from(frag_duration.saturating_mul(1000) / u64::from(timescale))
                .unwrap_or(i64::MAX),
        );
    }
}

fn parse_sidx(payload: &[u8], out_ms: &mut Option<i64>) {
    if payload.len() < 24 {
        return;
    }
    let version = payload[0];
    let timescale = u32::from_be_bytes(payload[8..12].try_into().unwrap_or([0; 4]));
    if timescale == 0 {
        return;
    }
    let (ref_count_at, entries_at) = match version {
        0 => (22usize, 24usize),
        1 => (30usize, 32usize),
        _ => return,
    };
    if payload.len() < entries_at {
        return;
    }
    let ref_count = usize::from(u16::from_be_bytes(
        payload[ref_count_at..ref_count_at + 2]
            .try_into()
            .unwrap_or([0; 2]),
    ));
    let max_entries = (payload.len() - entries_at) / 12;
    let count = ref_count.min(max_entries);
    if count == 0 {
        return;
    }
    let mut total_ticks = 0u64;
    for i in 0..count {
        let base = entries_at + i * 12;
        let sub_dur = u32::from_be_bytes(payload[base + 4..base + 8].try_into().unwrap_or([0; 4]));
        total_ticks = total_ticks.saturating_add(u64::from(sub_dur));
    }
    if total_ticks > 0 {
        let ms = i64::try_from(total_ticks.saturating_mul(1000) / u64::from(timescale))
            .unwrap_or(i64::MAX);
        if out_ms.is_none_or(|prev| ms > prev) {
            *out_ms = Some(ms);
        }
    }
}

fn parse_mdhd(payload: &[u8], out_ms: &mut Option<i64>) {
    if payload.is_empty() {
        return;
    }
    let (timescale, duration) = match payload[0] {
        0 if payload.len() >= 20 => (
            u32::from_be_bytes(payload[12..16].try_into().unwrap_or([0; 4])),
            u64::from(u32::from_be_bytes(
                payload[16..20].try_into().unwrap_or([0; 4]),
            )),
        ),
        1 if payload.len() >= 32 => (
            u32::from_be_bytes(payload[20..24].try_into().unwrap_or([0; 4])),
            u64::from_be_bytes(payload[24..32].try_into().unwrap_or([0; 8])),
        ),
        _ => return,
    };
    if timescale == 0 || duration == 0 {
        return;
    }
    let ms =
        i64::try_from(duration.saturating_mul(1000) / u64::from(timescale)).unwrap_or(i64::MAX);
    if out_ms.is_none_or(|prev| ms > prev) {
        *out_ms = Some(ms);
    }
}

fn parse_tkhd(payload: &[u8], info: &mut ContainerInfo) {
    if payload.is_empty() {
        return;
    }
    let (width_at, height_at) = match payload[0] {
        0 => (76, 80),
        1 => (88, 92),
        _ => return,
    };
    if payload.len() < height_at + 4 {
        return;
    }
    let width =
        u32::from_be_bytes(payload[width_at..width_at + 4].try_into().unwrap_or([0; 4])) >> 16;
    let height = u32::from_be_bytes(
        payload[height_at..height_at + 4]
            .try_into()
            .unwrap_or([0; 4]),
    ) >> 16;
    if width == 0 || height == 0 {
        return;
    }
    let area = u64::from(width) * u64::from(height);
    let current = info
        .width
        .zip(info.height)
        .map(|(w, h)| u64::from(w) * u64::from(h))
        .unwrap_or(0);
    if area > current {
        info.width = Some(width);
        info.height = Some(height);
    }
}

fn probe_avi(bytes: &[u8]) -> Option<ContainerInfo> {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" {
        return None;
    }
    let index = bytes.windows(4).position(|window| window == b"avih")?;
    let data = bytes.get(index + 4..)?;
    if data.len() < 40 {
        return None;
    }
    let micro = u32::from_le_bytes(data[0..4].try_into().ok()?);
    let frames = u32::from_le_bytes(data[16..20].try_into().ok()?);
    let width = u32::from_le_bytes(data[32..36].try_into().ok()?);
    let height = u32::from_le_bytes(data[36..40].try_into().ok()?);
    let mut info = ContainerInfo::default();
    if width > 0 && height > 0 {
        info.width = Some(width);
        info.height = Some(height);
    }
    if micro > 0 && frames > 0 {
        info.duration_ms = Some(i64::from(micro) * i64::from(frames) / 1000);
    }
    Some(info)
}

fn find_eoi(bytes: &[u8], from: usize) -> Option<usize> {
    let mut index = from;
    while index + 1 < bytes.len() {
        if bytes[index] == 0xFF && bytes[index + 1] == 0xD9 {
            return Some(index + 2);
        }
        index += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mvhd_v0(timescale: u32, duration: u32) -> Vec<u8> {
        let mut payload = vec![0u8; 24];
        payload[12..16].copy_from_slice(&timescale.to_be_bytes());
        payload[16..20].copy_from_slice(&duration.to_be_bytes());
        let mut bytes = b"....ftyp".to_vec();
        bytes.extend_from_slice(b"mvhd");
        bytes.extend_from_slice(&payload);
        bytes
    }

    fn tkhd_v0(width: u32, height: u32) -> Vec<u8> {
        let mut payload = vec![0u8; 84];
        payload[76..80].copy_from_slice(&(width << 16).to_be_bytes());
        payload[80..84].copy_from_slice(&(height << 16).to_be_bytes());
        let mut bytes = b"tkhd".to_vec();
        bytes.extend_from_slice(&payload);
        bytes
    }

    #[test]
    fn reads_mp4_duration_and_largest_track_size() {
        let mut bytes = mvhd_v0(1000, 2500);
        bytes.extend_from_slice(&tkhd_v0(0, 0));
        bytes.extend_from_slice(&tkhd_v0(640, 360));
        let info = probe_container(&bytes);
        assert_eq!(info.duration_ms, Some(2500));
        assert_eq!(info.width, Some(640));
        assert_eq!(info.height, Some(360));
    }

    #[test]
    fn reads_mvhd_version_1_duration() {
        let mut payload = vec![0u8; 32];
        payload[0] = 1;
        payload[20..24].copy_from_slice(&1000u32.to_be_bytes());
        payload[24..32].copy_from_slice(&4_000u64.to_be_bytes());
        let mut bytes = b"mvhd".to_vec();
        bytes.extend_from_slice(&payload);
        assert_eq!(probe_container(&bytes).duration_ms, Some(4000));
    }

    #[test]
    fn reads_avi_header() {
        let mut bytes = b"RIFF....AVI ".to_vec();
        bytes.extend_from_slice(b"avih");
        let mut chunk = vec![0u8; 40];
        chunk[0..4].copy_from_slice(&33_333u32.to_le_bytes());
        chunk[16..20].copy_from_slice(&90u32.to_le_bytes());
        chunk[32..36].copy_from_slice(&320u32.to_le_bytes());
        chunk[36..40].copy_from_slice(&240u32.to_le_bytes());
        bytes.extend_from_slice(&chunk);
        let info = probe_container(&bytes);
        assert_eq!(info.width, Some(320));
        assert_eq!(info.height, Some(240));
        assert_eq!(info.duration_ms, Some(2_999));
    }

    #[test]
    fn finds_a_jpeg_embedded_after_a_header() {
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
        jpeg.extend_from_slice(&[0u8; 8]);
        jpeg.extend_from_slice(&[0xFF, 0xD9]);
        let mut bytes = b"ftypheic".to_vec();
        bytes.extend_from_slice(&jpeg);
        let found = find_embedded_jpeg(&bytes).unwrap();
        assert_eq!(&found[..4], &[0xFF, 0xD8, 0xFF, 0xE0]);
        assert_eq!(&found[found.len() - 2..], &[0xFF, 0xD9]);
    }

    #[test]
    fn reads_fragmented_mp4_mehd_and_sidx_durations_when_mvhd_duration_is_zero() {
        // mvhd(ts=15360, dur=0) + mvex/mehd(v0, fragment_duration=130048) => 8466 ms
        let mut bytes = mvhd_v0(15360, 0);
        bytes.extend_from_slice(b"mvex");
        bytes.extend_from_slice(b"mehd");
        let mut mehd_payload = vec![0u8; 8];
        mehd_payload[4..8].copy_from_slice(&130_048u32.to_be_bytes());
        bytes.extend_from_slice(&mehd_payload);
        bytes.extend_from_slice(&tkhd_v0(756, 1008));

        let info = probe_container(&bytes);
        assert_eq!(info.duration_ms, Some(8_466));
        assert_eq!(info.width, Some(756));
        assert_eq!(info.height, Some(1008));

        // When mehd is absent and mvhd=0, sidx subsegment durations sum accurately.
        let mut sidx_bytes = mvhd_v0(1000, 0);
        sidx_bytes.extend_from_slice(b"sidx");
        let mut sidx_payload = vec![0u8; 24 + 24];
        sidx_payload[8..12].copy_from_slice(&1000u32.to_be_bytes()); // timescale = 1000
        sidx_payload[22..24].copy_from_slice(&2u16.to_be_bytes()); // ref_count = 2
        sidx_payload[24 + 4..24 + 8].copy_from_slice(&1500u32.to_be_bytes());
        sidx_payload[36 + 4..36 + 8].copy_from_slice(&2750u32.to_be_bytes());
        sidx_bytes.extend_from_slice(&sidx_payload);
        assert_eq!(probe_container(&sidx_bytes).duration_ms, Some(4_250));
    }

    #[test]
    fn sniffs_animated_webp_and_gif_ignoring_extension() {
        let mut static_webp = b"RIFF\x24\x00\x00\x00WEBPVP8X\x0a\x00\x00\x00".to_vec();
        static_webp.extend_from_slice(&[0x00, 0, 0, 0, 0, 0, 0, 0, 0, 0]); // anim bit off
        assert_eq!(
            sniff_anim_format(&static_webp),
            Some(SniffedAnimFormat::Webp)
        );
        assert!(!is_animated_webp(&static_webp));

        let mut anim_webp = b"RIFF\x24\x00\x00\x00WEBPVP8X\x0a\x00\x00\x00".to_vec();
        anim_webp.extend_from_slice(&[0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0]); // anim bit on
        assert!(is_animated_webp(&anim_webp));

        // 1-frame vs 2-frame minimal GIF89a saved under .jpg extension.
        let dir = std::env::temp_dir().join(format!(
            "seiri-gif-sniff-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let one_frame = dir.join("static.jpg");
        let two_frame = dir.join("anim.jpg");

        let mut gif = b"GIF89a\x02\x00\x02\x00\x00\x00\x00".to_vec();
        gif.extend_from_slice(&[0x2C, 0, 0, 0, 0, 2, 0, 2, 0, 0, 2, 2, 0x44, 0x01, 0]);
        let mut one = gif.clone();
        one.push(0x3B);
        std::fs::write(&one_frame, &one).unwrap();
        assert!(!is_animated_gif(&one_frame));

        gif.extend_from_slice(&[0x2C, 0, 0, 0, 0, 2, 0, 2, 0, 0, 2, 2, 0x44, 0x01, 0, 0x3B]);
        std::fs::write(&two_frame, &gif).unwrap();
        assert!(is_animated_gif(&two_frame));
        assert_eq!(gif_header_info(&two_frame, 10), Some((2, 2, 2)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
