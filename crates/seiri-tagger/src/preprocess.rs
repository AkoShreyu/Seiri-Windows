//! Model-specific ONNX image preprocessors (`M6-T02`, exact parity with Legacy C#, `Phase D`).
//!
//! - [`PreprocessKind::WdV3`]: NHWC `[1, 448, 448, 3]` BGR `f32` (`0.0..=255.0`), white padding, bicubic.
//! - [`PreprocessKind::PixaiV09`]: NCHW `[1, 3, 448, 448]` RGB `f32` normalized to `[-1.0, 1.0]`.
//! - [`PreprocessKind::PixaiV10`]: NCHW `[1, 3, 1008, 1008]` RGB `f32` letterboxed (`-1.0`) & normalized to `[-1.0, 1.0]`.
//! - [`PreprocessKind::JoyTag448`]: NCHW `[1, 3, 448, 448]` RGB `f32`, white padding, bicubic, CLIP mean/std normalized.
//! - [`PreprocessKind::NudeNet320`]: NCHW `[1, 3, 320, 320]` RGB `f32` in `[0.0, 1.0]`, bottom-right black padded square.
//! - [`PreprocessKind::NudeNet640`]: NCHW `[1, 3, 640, 640]` RGB `f32` in `[0.0, 1.0]`, bottom-right black padded square.
//! - [`PreprocessKind::Clip224`]: NCHW `[1, 3, 224, 224]` RGB `f32` normalized with OpenAI CLIP stats.

use crate::TaggerError;
use crate::catalog::PreprocessKind;

pub const WD_SIZE: usize = 448;
pub const PIXAI_V09_SIZE: usize = 448;
pub const PIXAI_V10_SIZE: usize = 1008;
pub const JOYTAG_SIZE: usize = 448;
pub const NUDENET_320_SIZE: usize = 320;
pub const NUDENET_640_SIZE: usize = 640;
pub const CLIP_SIZE: usize = 224;

const MAX_FLATTEN_EDGE: u32 = 896;

/// Preferred maximum image decode edge for the given preprocessor set.
#[must_use]
pub fn decode_edge_for(kinds: &[PreprocessKind]) -> u32 {
    if kinds.contains(&PreprocessKind::PixaiV10) {
        PIXAI_V10_SIZE as u32
    } else if kinds.contains(&PreprocessKind::NudeNet640) {
        NUDENET_640_SIZE as u32
    } else {
        WD_SIZE as u32
    }
}

/// Preprocess packed RGBA8 pixels into `(tensor_shape, tensor_f32_data)`.
///
/// # Errors
///
/// Returns [`TaggerError::InvalidModel`] when dimensions are zero or the buffer is short.
pub fn preprocess_rgba(
    kind: PreprocessKind,
    rgba: &[u8],
    width: u32,
    height: u32,
) -> Result<(Vec<i64>, Vec<f32>), TaggerError> {
    if matches!(
        kind,
        PreprocessKind::LlamaMmproj | PreprocessKind::WhisperGgml
    ) {
        return Err(TaggerError::InvalidModel(format!(
            "{} does not use ONNX image tensor preprocessing",
            kind.as_str()
        )));
    }
    validate_dims(rgba, width, height)?;
    let rgb = flatten_rgba_to_rgb(rgba, width, height);
    Ok(preprocess_rgb_flattened(
        kind,
        &rgb,
        width as usize,
        height as usize,
    ))
}

/// Preprocess packed BGRA8 pixels into `(tensor_shape, tensor_f32_data)`.
///
/// # Errors
///
/// Returns [`TaggerError::InvalidModel`] when dimensions are zero or the buffer is short.
pub fn preprocess_bgra(
    kind: PreprocessKind,
    bgra: &[u8],
    width: u32,
    height: u32,
) -> Result<(Vec<i64>, Vec<f32>), TaggerError> {
    if matches!(
        kind,
        PreprocessKind::LlamaMmproj | PreprocessKind::WhisperGgml
    ) {
        return Err(TaggerError::InvalidModel(format!(
            "{} does not use ONNX image tensor preprocessing",
            kind.as_str()
        )));
    }
    validate_dims(bgra, width, height)?;
    let rgb = flatten_bgra_to_rgb(bgra, width, height);
    Ok(preprocess_rgb_flattened(
        kind,
        &rgb,
        width as usize,
        height as usize,
    ))
}

fn validate_dims(buf: &[u8], width: u32, height: u32) -> Result<(), TaggerError> {
    if width == 0 || height == 0 {
        return Err(TaggerError::InvalidModel(
            "image width and height must be positive".to_string(),
        ));
    }
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| TaggerError::InvalidModel("image dimensions overflow".to_string()))?;
    if buf.len() < expected {
        return Err(TaggerError::InvalidModel(format!(
            "pixel buffer too small: got {}, expected {expected}",
            buf.len()
        )));
    }
    Ok(())
}

fn preprocess_rgb_flattened(
    kind: PreprocessKind,
    rgb: &[u8],
    width: usize,
    height: usize,
) -> (Vec<i64>, Vec<f32>) {
    match kind {
        PreprocessKind::WdV3 => {
            let (lim_rgb, lw, lh) = limit_edge(rgb, width, height, MAX_FLATTEN_EDGE as usize);
            let (padded, sq) = pad_to_square(&lim_rgb, lw, lh, 255);
            let resized = bicubic_rgb(&padded, sq, sq, WD_SIZE, WD_SIZE);
            let mut tensor = vec![0.0f32; WD_SIZE * WD_SIZE * 3];
            for i in 0..(WD_SIZE * WD_SIZE) {
                let s = i * 3;
                tensor[s] = f32::from(resized[s + 2]);
                tensor[s + 1] = f32::from(resized[s + 1]);
                tensor[s + 2] = f32::from(resized[s]);
            }
            (vec![1, WD_SIZE as i64, WD_SIZE as i64, 3], tensor)
        }
        PreprocessKind::PixaiV09 => {
            let (lim_rgb, lw, lh) = limit_edge(rgb, width, height, MAX_FLATTEN_EDGE as usize);
            let resized = bilinear_rgb(&lim_rgb, lw, lh, PIXAI_V09_SIZE, PIXAI_V09_SIZE);
            let plane = PIXAI_V09_SIZE * PIXAI_V09_SIZE;
            let mut tensor = vec![0.0f32; 3 * plane];
            for i in 0..plane {
                let s = i * 3;
                tensor[i] = (f32::from(resized[s]) / 255.0 - 0.5) / 0.5;
                tensor[plane + i] = (f32::from(resized[s + 1]) / 255.0 - 0.5) / 0.5;
                tensor[plane * 2 + i] = (f32::from(resized[s + 2]) / 255.0 - 0.5) / 0.5;
            }
            (
                vec![1, 3, PIXAI_V09_SIZE as i64, PIXAI_V09_SIZE as i64],
                tensor,
            )
        }
        PreprocessKind::PixaiV10 => {
            let scale =
                (PIXAI_V10_SIZE as f64 / height as f64).min(PIXAI_V10_SIZE as f64 / width as f64);
            let nw = ((width as f64 * scale) as usize).clamp(1, PIXAI_V10_SIZE);
            let nh = ((height as f64 * scale) as usize).clamp(1, PIXAI_V10_SIZE);
            let resized = bilinear_rgb(rgb, width, height, nw, nh);
            let plane = PIXAI_V10_SIZE * PIXAI_V10_SIZE;
            let mut tensor = vec![-1.0f32; 3 * plane];
            let ox = (PIXAI_V10_SIZE - nw) / 2;
            let oy = (PIXAI_V10_SIZE - nh) / 2;
            for y in 0..nh {
                let dst_row = (oy + y) * PIXAI_V10_SIZE + ox;
                let src_row = y * nw;
                for x in 0..nw {
                    let s = (src_row + x) * 3;
                    let d = dst_row + x;
                    tensor[d] = (f32::from(resized[s]) / 255.0 - 0.5) / 0.5;
                    tensor[plane + d] = (f32::from(resized[s + 1]) / 255.0 - 0.5) / 0.5;
                    tensor[plane * 2 + d] = (f32::from(resized[s + 2]) / 255.0 - 0.5) / 0.5;
                }
            }
            (
                vec![1, 3, PIXAI_V10_SIZE as i64, PIXAI_V10_SIZE as i64],
                tensor,
            )
        }
        PreprocessKind::JoyTag448 => {
            let (lim_rgb, lw, lh) = limit_edge(rgb, width, height, MAX_FLATTEN_EDGE as usize);
            let (padded, sq) = pad_to_square(&lim_rgb, lw, lh, 255);
            let resized = bicubic_rgb(&padded, sq, sq, JOYTAG_SIZE, JOYTAG_SIZE);
            normalize_clip_nchw(&resized, JOYTAG_SIZE)
        }
        PreprocessKind::NudeNet320 => preprocess_nudenet(rgb, width, height, NUDENET_320_SIZE),
        PreprocessKind::NudeNet640 => preprocess_nudenet(rgb, width, height, NUDENET_640_SIZE),
        PreprocessKind::Clip224 => {
            let resized = bilinear_rgb(rgb, width, height, CLIP_SIZE, CLIP_SIZE);
            normalize_clip_nchw(&resized, CLIP_SIZE)
        }
        PreprocessKind::LlamaMmproj | PreprocessKind::WhisperGgml => (Vec::new(), Vec::new()),
    }
}

fn normalize_clip_nchw(rgb: &[u8], size: usize) -> (Vec<i64>, Vec<f32>) {
    let plane = size * size;
    let mut tensor = vec![0.0f32; 3 * plane];
    for i in 0..plane {
        let s = i * 3;
        tensor[i] = (f32::from(rgb[s]) / 255.0 - 0.481_454_66) / 0.268_629_54;
        tensor[plane + i] = (f32::from(rgb[s + 1]) / 255.0 - 0.457_827_5) / 0.261_302_6;
        tensor[plane * 2 + i] = (f32::from(rgb[s + 2]) / 255.0 - 0.408_210_73) / 0.275_777_1;
    }
    (vec![1, 3, size as i64, size as i64], tensor)
}

fn preprocess_nudenet(
    rgb: &[u8],
    width: usize,
    height: usize,
    target_size: usize,
) -> (Vec<i64>, Vec<f32>) {
    let (padded, sq) = pad_bottom_right(rgb, width, height, 0);
    let resized = bilinear_rgb(&padded, sq, sq, target_size, target_size);
    let plane = target_size * target_size;
    let mut tensor = vec![0.0f32; 3 * plane];
    for i in 0..plane {
        let s = i * 3;
        tensor[i] = f32::from(resized[s]) / 255.0;
        tensor[plane + i] = f32::from(resized[s + 1]) / 255.0;
        tensor[plane * 2 + i] = f32::from(resized[s + 2]) / 255.0;
    }
    (vec![1, 3, target_size as i64, target_size as i64], tensor)
}

fn pad_bottom_right(rgb: &[u8], width: usize, height: usize, fill: u8) -> (Vec<u8>, usize) {
    let size = width.max(height);
    if width == size && height == size {
        return (rgb.to_vec(), size);
    }
    let mut dest = vec![fill; size * size * 3];
    for y in 0..height {
        let src_start = y * width * 3;
        let dst_start = y * size * 3;
        dest[dst_start..dst_start + width * 3]
            .copy_from_slice(&rgb[src_start..src_start + width * 3]);
    }
    (dest, size)
}

fn flatten_rgba_to_rgb(rgba: &[u8], width: u32, height: u32) -> Vec<u8> {
    let n = (width as usize) * (height as usize);
    let mut rgb = Vec::with_capacity(n * 3);
    for px in rgba[..n * 4].as_chunks::<4>().0 {
        let a = u16::from(px[3]);
        let inv = 255 - a;
        let r = (u16::from(px[0]) * a + 255 * inv) / 255;
        let g = (u16::from(px[1]) * a + 255 * inv) / 255;
        let b = (u16::from(px[2]) * a + 255 * inv) / 255;
        rgb.push(r as u8);
        rgb.push(g as u8);
        rgb.push(b as u8);
    }
    rgb
}

fn flatten_bgra_to_rgb(bgra: &[u8], width: u32, height: u32) -> Vec<u8> {
    let n = (width as usize) * (height as usize);
    let mut rgb = Vec::with_capacity(n * 3);
    for px in bgra[..n * 4].as_chunks::<4>().0 {
        let a = u16::from(px[3]);
        let inv = 255 - a;
        let b = (u16::from(px[0]) * a + 255 * inv) / 255;
        let g = (u16::from(px[1]) * a + 255 * inv) / 255;
        let r = (u16::from(px[2]) * a + 255 * inv) / 255;
        rgb.push(r as u8);
        rgb.push(g as u8);
        rgb.push(b as u8);
    }
    rgb
}

fn limit_edge(rgb: &[u8], width: usize, height: usize, max_edge: usize) -> (Vec<u8>, usize, usize) {
    let edge = width.max(height);
    if edge <= max_edge {
        return (rgb.to_vec(), width, height);
    }
    let scale = max_edge as f64 / edge as f64;
    let nw = ((width as f64 * scale).round() as usize).max(1);
    let nh = ((height as f64 * scale).round() as usize).max(1);
    (bilinear_rgb(rgb, width, height, nw, nh), nw, nh)
}

fn pad_to_square(rgb: &[u8], width: usize, height: usize, fill: u8) -> (Vec<u8>, usize) {
    let size = width.max(height);
    let mut dest = vec![fill; size * size * 3];
    let ox = (size - width) / 2;
    let oy = (size - height) / 2;
    for y in 0..height {
        let src_start = y * width * 3;
        let dst_start = ((oy + y) * size + ox) * 3;
        dest[dst_start..dst_start + width * 3]
            .copy_from_slice(&rgb[src_start..src_start + width * 3]);
    }
    (dest, size)
}

fn sample_rgb(rgb: &[u8], w: usize, h: usize, x: isize, y: isize, c: usize) -> f32 {
    let cx = x.clamp(0, (w as isize) - 1) as usize;
    let cy = y.clamp(0, (h as isize) - 1) as usize;
    f32::from(rgb[(cy * w + cx) * 3 + c])
}

fn bilinear_rgb(rgb: &[u8], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<u8> {
    if sw == dw && sh == dh {
        return rgb.to_vec();
    }
    let mut dest = vec![0u8; dw * dh * 3];
    let x_ratio = sw as f64 / dw as f64;
    let y_ratio = sh as f64 / dh as f64;
    for y in 0..dh {
        let sy = (y as f64 + 0.5) * y_ratio - 0.5;
        let y0 = sy.floor() as isize;
        let y1 = y0 + 1;
        let fy = (sy - y0 as f64) as f32;
        for x in 0..dw {
            let sx = (x as f64 + 0.5) * x_ratio - 0.5;
            let x0 = sx.floor() as isize;
            let x1 = x0 + 1;
            let fx = (sx - x0 as f64) as f32;
            for c in 0..3 {
                let v00 = sample_rgb(rgb, sw, sh, x0, y0, c);
                let v10 = sample_rgb(rgb, sw, sh, x1, y0, c);
                let v01 = sample_rgb(rgb, sw, sh, x0, y1, c);
                let v11 = sample_rgb(rgb, sw, sh, x1, y1, c);
                let v0 = v00 + (v10 - v00) * fx;
                let v1 = v01 + (v11 - v01) * fx;
                let val = (v0 + (v1 - v0) * fy).round().clamp(0.0, 255.0) as u8;
                dest[(y * dw + x) * 3 + c] = val;
            }
        }
    }
    dest
}

fn cubic(a: f32, b: f32, c: f32, d: f32, t: f32) -> f32 {
    let a0 = -0.5 * a + 1.5 * b - 1.5 * c + 0.5 * d;
    let a1 = a - 2.5 * b + 2.0 * c - 0.5 * d;
    let a2 = -0.5 * a + 0.5 * c;
    ((a0 * t + a1) * t + a2) * t + b
}

fn bicubic_rgb(rgb: &[u8], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<u8> {
    if sw == dw && sh == dh {
        return rgb.to_vec();
    }
    let mut dest = vec![0u8; dw * dh * 3];
    let x_ratio = sw as f64 / dw as f64;
    let y_ratio = sh as f64 / dh as f64;
    let mut col = [0.0f32; 4];
    let mut row = [0.0f32; 4];
    for y in 0..dh {
        let sy = (y as f64 + 0.5) * y_ratio - 0.5;
        let y0 = sy.floor() as isize;
        let fy = (sy - y0 as f64) as f32;
        for x in 0..dw {
            let sx = (x as f64 + 0.5) * x_ratio - 0.5;
            let x0 = sx.floor() as isize;
            let fx = (sx - x0 as f64) as f32;
            for c in 0..3 {
                for ky in 0..4isize {
                    let iy = y0 + ky - 1;
                    for kx in 0..4isize {
                        row[kx as usize] = sample_rgb(rgb, sw, sh, x0 + kx - 1, iy, c);
                    }
                    col[ky as usize] = cubic(row[0], row[1], row[2], row[3], fx);
                }
                let val = cubic(col[0], col[1], col[2], col[3], fy)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                dest[(y * dw + x) * 3 + c] = val;
            }
        }
    }
    dest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preprocessors_emit_expected_shapes_channel_order_and_normalization() {
        // Pure red 2x2 RGBA image.
        let red_rgba = [255, 0, 0, 255].repeat(4);

        // WdV3 expects NHWC BGR [0..255]: red becomes [0, 0, 255].
        let (shape, data) = preprocess_rgba(PreprocessKind::WdV3, &red_rgba, 2, 2).unwrap();
        assert_eq!(shape, vec![1, 448, 448, 3]);
        assert_eq!(data.len(), 448 * 448 * 3);
        assert!((data[0] - 0.0).abs() < 1e-4);
        assert!((data[1] - 0.0).abs() < 1e-4);
        assert!((data[2] - 255.0).abs() < 1e-4);

        // PixaiV09 expects NCHW RGB [-1..1]: red is [+1, -1, -1].
        let (shape, data) = preprocess_rgba(PreprocessKind::PixaiV09, &red_rgba, 2, 2).unwrap();
        assert_eq!(shape, vec![1, 3, 448, 448]);
        let plane = 448 * 448;
        assert!((data[0] - 1.0).abs() < 1e-4);
        assert!((data[plane] - (-1.0)).abs() < 1e-4);
        assert!((data[2 * plane] - (-1.0)).abs() < 1e-4);

        // PixaiV10 expects 1008x1008 NCHW with black (-1.0) padding for non-square inputs.
        let wide_rgba = [255, 255, 255, 255].repeat(4 * 2);
        let (shape, data) = preprocess_rgba(PreprocessKind::PixaiV10, &wide_rgba, 4, 2).unwrap();
        assert_eq!(shape, vec![1, 3, 1008, 1008]);
        // Top padding row pixel (0, 0) stays -1.0 while center pixel is +1.0.
        assert!((data[0] - (-1.0)).abs() < 1e-4);
        let center_idx = (1008 / 2) * 1008 + (1008 / 2);
        assert!((data[center_idx] - 1.0).abs() < 1e-4);

        // Clip224 flattens transparent alpha to white (255, 255, 255) and normalizes with CLIP stats.
        let transparent = [0, 0, 0, 0].repeat(4);
        let (shape, data) = preprocess_rgba(PreprocessKind::Clip224, &transparent, 2, 2).unwrap();
        assert_eq!(shape, vec![1, 3, 224, 224]);
        let expected_white_r = (1.0 - 0.481_454_66) / 0.268_629_54;
        assert!((data[0] - expected_white_r).abs() < 1e-4);

        // JoyTag448 pads non-square with white and outputs [1, 3, 448, 448] normalized with CLIP stats.
        let black_wide = [0, 0, 0, 255].repeat(4 * 2);
        let (shape, data) = preprocess_rgba(PreprocessKind::JoyTag448, &black_wide, 4, 2).unwrap();
        assert_eq!(shape, vec![1, 3, 448, 448]);
        assert!((data[0] - expected_white_r).abs() < 1e-4);

        // NudeNet320 pads bottom/right black and scales RGB into [0.0, 1.0].
        let (shape, data) = preprocess_rgba(PreprocessKind::NudeNet320, &red_rgba, 2, 2).unwrap();
        assert_eq!(shape, vec![1, 3, 320, 320]);
        let nn_plane = 320 * 320;
        assert!((data[0] - 1.0).abs() < 1e-4);
        assert!(data[nn_plane].abs() < 1e-4);
        assert!(data[2 * nn_plane].abs() < 1e-4);
    }
}
