//! Duration and pixel size from ISOBMFF (MP4/MOV) and AVI headers.
//! No video frames are decoded here.

/// Dimensions and duration read from a container header.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ContainerInfo {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub duration_ms: Option<i64>,
}

/// Read `mvhd` / `tkhd` or an AVI `avih` chunk from `bytes`.
#[must_use]
pub fn probe_container(bytes: &[u8]) -> ContainerInfo {
    let mut info = ContainerInfo::default();
    scan_fourcc(bytes, b"mvhd", |payload| parse_mvhd(payload, &mut info));
    scan_fourcc(bytes, b"tkhd", |payload| parse_tkhd(payload, &mut info));
    if info.duration_ms.is_none()
        && info.width.is_none()
        && let Some(avi) = probe_avi(bytes)
    {
        return avi;
    }
    info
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

fn parse_mvhd(payload: &[u8], info: &mut ContainerInfo) {
    if info.duration_ms.is_some() || payload.is_empty() {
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
    info.duration_ms = Some(
        i64::try_from(duration.saturating_mul(1000) / u64::from(timescale)).unwrap_or(i64::MAX),
    );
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
}
