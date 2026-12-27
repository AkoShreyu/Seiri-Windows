//! Magic-byte sniffing & header validation for uploaded proxies (PNG/JPEG <= 100 MP)
//! and backup originals matching Legacy `ImageSniffer.cs`.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

pub const MAX_PIXELS: i64 = 100_000_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SniffedImage {
    pub extension: &'static str,
    pub width: i32,
    pub height: i32,
}

/// Validate a proxy file (PNG or JPEG only, positive dimensions <= 100 MP).
pub fn try_validate_proxy(path: &Path) -> Result<SniffedImage, String> {
    let mut file = File::open(path).map_err(|e| e.to_string())?;
    let mut header = [0u8; 24];
    let read = file.read(&mut header).map_err(|e| e.to_string())?;
    if read < 12 {
        return Err("File too small to be a valid image.".to_string());
    }

    // PNG: 89 50 4E 47 0D 0A 1A 0A + IHDR
    if read >= 24
        && header[0] == 0x89
        && header[1] == 0x50
        && header[2] == 0x4E
        && header[3] == 0x47
        && header[4] == 0x0D
        && header[5] == 0x0A
        && header[6] == 0x1A
        && header[7] == 0x0A
    {
        if &header[12..16] != b"IHDR" {
            return Err("Malformed PNG IHDR header.".to_string());
        }
        let w = i32::from_be_bytes([header[16], header[17], header[18], header[19]]);
        let h = i32::from_be_bytes([header[20], header[21], header[22], header[23]]);
        if w <= 0 || h <= 0 || i64::from(w) * i64::from(h) > MAX_PIXELS {
            return Err(format!("Image dimensions {w}x{h} exceed limit."));
        }
        return Ok(SniffedImage {
            extension: ".png",
            width: w,
            height: h,
        });
    }

    // JPEG: FF D8 FF
    if header[0] == 0xFF && header[1] == 0xD8 && header[2] == 0xFF {
        file.seek(SeekFrom::Start(2)).map_err(|e| e.to_string())?;
        let (w, h) =
            read_jpeg_dimensions(&mut file).ok_or_else(|| "Malformed JPEG header.".to_string())?;
        if w <= 0 || h <= 0 || i64::from(w) * i64::from(h) > MAX_PIXELS {
            return Err(format!("Image dimensions {w}x{h} exceed limit."));
        }
        return Ok(SniffedImage {
            extension: ".jpg",
            width: w,
            height: h,
        });
    }

    Err("Unsupported proxy format (expected PNG or JPEG).".to_string())
}

/// Validate an original backup file by magic bytes (PNG, JPEG, WebP, GIF, BMP, TIFF, JXL, HEIC, AVIF).
pub fn try_validate_original(path: &Path) -> Result<&'static str, String> {
    let mut file = File::open(path).map_err(|e| e.to_string())?;
    let mut header = [0u8; 32];
    let read = file.read(&mut header).map_err(|e| e.to_string())?;
    if read < 2 {
        return Err("File too small to be a valid image.".to_string());
    }

    if read >= 8 && header[0..8] == [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A] {
        return Ok(".png");
    }
    if read >= 3 && header[0] == 0xFF && header[1] == 0xD8 && header[2] == 0xFF {
        return Ok(".jpg");
    }
    if read >= 12 && &header[0..4] == b"RIFF" && &header[8..12] == b"WEBP" {
        return Ok(".webp");
    }
    if read >= 6 && (&header[0..6] == b"GIF87a" || &header[0..6] == b"GIF89a") {
        return Ok(".gif");
    }
    if &header[0..2] == b"BM" {
        return Ok(".bmp");
    }
    if read >= 4
        && (header[0..4] == [b'I', b'I', 0x2A, 0x00] || header[0..4] == [b'M', b'M', 0x00, 0x2A])
    {
        return Ok(".tif");
    }
    if (header[0] == 0xFF && header[1] == 0x0A) || (read >= 12 && &header[4..8] == b"JXL ") {
        return Ok(".jxl");
    }
    if read >= 12 && &header[4..8] == b"ftyp" {
        let brand = &header[8..12];
        if brand == b"avif" || brand == b"avis" {
            return Ok(".avif");
        }
        if matches!(
            brand,
            b"heic" | b"heix" | b"hevc" | b"hevx" | b"mif1" | b"msf1"
        ) {
            return Ok(".heic");
        }
    }
    Err("Unsupported original image format.".to_string())
}

fn read_jpeg_dimensions(file: &mut File) -> Option<(i32, i32)> {
    let mut byte = [0u8; 1];
    let mut sof_buf = [0u8; 7];
    loop {
        if file.read(&mut byte).ok()? == 0 {
            return None;
        }
        if byte[0] != 0xFF {
            continue;
        }
        let mut marker;
        loop {
            if file.read(&mut byte).ok()? == 0 {
                return None;
            }
            marker = byte[0];
            if marker != 0xFF {
                break;
            }
        }
        if marker == 0x00 || (0xD0..=0xD9).contains(&marker) || marker == 0x01 {
            continue;
        }
        if marker == 0xDA {
            return None;
        }
        let mut len_buf = [0u8; 2];
        file.read_exact(&mut len_buf).ok()?;
        let seg_len = u16::from_be_bytes(len_buf);
        if seg_len < 2 {
            return None;
        }
        let is_sof = (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC);
        if is_sof {
            if seg_len < 7 {
                return None;
            }
            file.read_exact(&mut sof_buf[..5]).ok()?;
            let h = i32::from(u16::from_be_bytes([sof_buf[1], sof_buf[2]]));
            let w = i32::from(u16::from_be_bytes([sof_buf[3], sof_buf[4]]));
            return Some((w, h));
        }
        let skip = i64::from(seg_len - 2);
        file.seek(SeekFrom::Current(skip)).ok()?;
    }
}
