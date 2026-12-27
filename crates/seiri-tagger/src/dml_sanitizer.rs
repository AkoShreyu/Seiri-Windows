//! DirectML ONNX sanitizer (`RSK-004`, ported from `OnnxDmlSanitizer.cs`).
//!
//! DirectML fails on `Reshape` nodes carrying the `allowzero` attribute
//! (emitted by `torch.onnx.export(dynamo=True)`). When every `Reshape` shape
//! input is a static `int64` initializer containing no zero dimensions, we
//! safely strip `allowzero` and cache `<stem>.dml.onnx` beside the original.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const WIRE_VARINT: u8 = 0;
const WIRE_FIXED64: u8 = 1;
const WIRE_LENGTH_DELIMITED: u8 = 2;
const WIRE_FIXED32: u8 = 5;
const TENSOR_DATA_TYPE_INT64: u64 = 7;
const MAX_SHAPE_INITIALIZER_BYTES: u64 = 4096;

/// Compute the cached DirectML sibling path (`<stem>.dml.onnx`) and rewrite the model
/// if needed and safe. Returns `Some(dml_path)` when a sanitized copy is ready.
#[must_use]
pub fn try_prepare_dml_model(onnx_path: &Path) -> Option<PathBuf> {
    if !onnx_path.is_file() {
        return None;
    }
    let stem = onnx_path.file_stem()?.to_str()?;
    let dml_path = onnx_path.with_file_name(format!("{stem}.dml.onnx"));
    if is_cached_copy_fresh(onnx_path, &dml_path) {
        return Some(dml_path);
    }
    match try_rewrite_without_reshape_allow_zero(onnx_path, &dml_path) {
        Ok(true) => Some(dml_path),
        _ => {
            let tmp = dml_path.with_extension("onnx.tmp");
            let _ = fs::remove_file(tmp);
            None
        }
    }
}

fn is_cached_copy_fresh(onnx_path: &Path, dml_path: &Path) -> bool {
    let (Ok(src_meta), Ok(dml_meta)) = (fs::metadata(onnx_path), fs::metadata(dml_path)) else {
        return false;
    };
    if !dml_meta.is_file() || dml_meta.len() == 0 {
        return false;
    }
    match (src_meta.modified(), dml_meta.modified()) {
        (Ok(src_t), Ok(dml_t)) => dml_t >= src_t,
        _ => false,
    }
}

#[derive(Default)]
struct GraphAnalysis {
    has_allow_zero: bool,
    has_unsafe_reshape: bool,
    graph_byte_delta: i64,
    reshape_shape_inputs: Vec<String>,
    int64_init_has_zero: HashMap<String, bool>,
}

impl GraphAnalysis {
    fn can_safely_strip(&self) -> bool {
        self.has_allow_zero
            && !self.has_unsafe_reshape
            && self.graph_byte_delta > 0
            && self
                .reshape_shape_inputs
                .iter()
                .all(|name| self.int64_init_has_zero.get(name) == Some(&false))
    }
}

fn try_rewrite_without_reshape_allow_zero(src_path: &Path, dst_path: &Path) -> io::Result<bool> {
    let Some(analysis) = analyze_graph(src_path)? else {
        return Ok(false);
    };
    if !analysis.can_safely_strip() {
        return Ok(false);
    }

    let tmp_path = dst_path.with_extension("onnx.tmp");
    let _ = fs::remove_file(&tmp_path);

    let rewrite_ok = (|| -> io::Result<bool> {
        let mut input = File::open(src_path)?;
        let file_len = input.metadata()?.len();
        let mut output = File::create(&tmp_path)?;

        while input.stream_position()? < file_len {
            let field_start = input.stream_position()?;
            let Some(tag) = try_read_varint_stream(&mut input)? else {
                break;
            };
            let field_number = (tag >> 3) as u32;
            let wire_type = (tag & 0x7) as u8;
            if field_number == 7 && wire_type == WIRE_LENGTH_DELIMITED {
                let old_graph_len = read_varint_stream(&mut input)?;
                let new_graph_len_i64 = (old_graph_len as i64) - analysis.graph_byte_delta;
                if new_graph_len_i64 <= 0 {
                    return Ok(false);
                }
                let new_graph_len = new_graph_len_i64 as u64;
                write_varint_stream(&mut output, tag)?;
                write_varint_stream(&mut output, new_graph_len)?;

                let graph_start = input.stream_position()?;
                let graph_end = graph_start + old_graph_len;
                let out_graph_start = output.stream_position()?;

                while input.stream_position()? < graph_end {
                    let gf_start = input.stream_position()?;
                    let gtag = read_varint_stream(&mut input)?;
                    let gfn = (gtag >> 3) as u32;
                    let gwt = (gtag & 0x7) as u8;
                    if gfn == 1 && gwt == WIRE_LENGTH_DELIMITED {
                        let node_len = read_varint_stream(&mut input)? as usize;
                        let node_body = read_exact_vec(&mut input, node_len)?;
                        let (body, _, _) = strip_allow_zero_from_reshape_node(&node_body)?;
                        write_varint_stream(&mut output, gtag)?;
                        write_varint_stream(&mut output, body.len() as u64)?;
                        output.write_all(&body)?;
                    } else {
                        copy_raw_field(&mut input, &mut output, gf_start, gwt)?;
                    }
                }
                let out_written = output.stream_position()? - out_graph_start;
                if out_written != new_graph_len {
                    return Ok(false);
                }
            } else {
                copy_raw_field(&mut input, &mut output, field_start, wire_type)?;
            }
        }
        output.flush()?;
        Ok(true)
    })();

    match rewrite_ok {
        Ok(true) => {
            if dst_path.exists() {
                let _ = fs::remove_file(dst_path);
            }
            fs::rename(&tmp_path, dst_path)?;
            Ok(true)
        }
        Ok(false) => {
            let _ = fs::remove_file(&tmp_path);
            Ok(false)
        }
        Err(err) => {
            let _ = fs::remove_file(&tmp_path);
            Err(err)
        }
    }
}

fn analyze_graph(src_path: &Path) -> io::Result<Option<GraphAnalysis>> {
    let mut input = File::open(src_path)?;
    let file_len = input.metadata()?.len();
    let mut analysis = GraphAnalysis::default();
    let mut found_graph = false;

    while input.stream_position()? < file_len {
        let Some(tag) = try_read_varint_stream(&mut input)? else {
            break;
        };
        let fn_num = (tag >> 3) as u32;
        let wt = (tag & 0x7) as u8;
        if fn_num == 7 && wt == WIRE_LENGTH_DELIMITED {
            found_graph = true;
            let graph_len = read_varint_stream(&mut input)?;
            let graph_end = input.stream_position()? + graph_len;
            while input.stream_position()? < graph_end {
                let gtag = read_varint_stream(&mut input)?;
                let gfn = (gtag >> 3) as u32;
                let gwt = (gtag & 0x7) as u8;
                if gfn == 1 && gwt == WIRE_LENGTH_DELIMITED {
                    let node_len = read_varint_stream(&mut input)? as usize;
                    let node_body = read_exact_vec(&mut input, node_len)?;
                    let (stripped, stripped_any, shape_input) =
                        strip_allow_zero_from_reshape_node(&node_body)?;
                    if stripped_any {
                        analysis.has_allow_zero = true;
                        let old_total = varint_byte_count(node_len as u64) + node_len as i64;
                        let new_total =
                            varint_byte_count(stripped.len() as u64) + stripped.len() as i64;
                        analysis.graph_byte_delta += old_total - new_total;
                    }
                    if let Some(shape) = shape_input {
                        if shape.is_empty() {
                            analysis.has_unsafe_reshape = true;
                        } else {
                            analysis.reshape_shape_inputs.push(shape);
                        }
                    }
                } else if gfn == 5 && gwt == WIRE_LENGTH_DELIMITED {
                    let tensor_len = read_varint_stream(&mut input)?;
                    if tensor_len <= MAX_SHAPE_INITIALIZER_BYTES {
                        let tensor_body = read_exact_vec(&mut input, tensor_len as usize)?;
                        if let Some((init_name, has_zero)) =
                            try_read_int64_initializer(&tensor_body)?
                        {
                            analysis.int64_init_has_zero.insert(init_name, has_zero);
                        }
                    } else {
                        input.seek(SeekFrom::Current(tensor_len as i64))?;
                    }
                } else {
                    skip_field_payload(&mut input, gwt)?;
                }
            }
        } else {
            skip_field_payload(&mut input, wt)?;
        }
    }

    Ok(found_graph.then_some(analysis))
}

struct FieldSpan {
    tag: u64,
    fn_num: u32,
    wt: u8,
    offset: usize,
    len: usize,
}

/// Returns `(maybe_stripped_body, modified, Some(shape_input) if Reshape else None)`.
fn strip_allow_zero_from_reshape_node(
    node_body: &[u8],
) -> io::Result<(Vec<u8>, bool, Option<String>)> {
    let mut op_type = String::new();
    let mut second_input = String::new();
    let mut input_count = 0usize;
    let mut fields = Vec::new();

    let mut pos = 0usize;
    while pos < node_body.len() {
        let tag = read_varint_slice(node_body, &mut pos)?;
        let fn_num = (tag >> 3) as u32;
        let wt = (tag & 0x7) as u8;
        let val_offset = pos;
        let val_len = measure_field_payload(node_body, &mut pos, wt)?;
        fields.push(FieldSpan {
            tag,
            fn_num,
            wt,
            offset: val_offset,
            len: val_len,
        });
        if fn_num == 1 && wt == WIRE_LENGTH_DELIMITED {
            if input_count == 1 {
                second_input = read_delimited_string(node_body, val_offset)?;
            }
            input_count += 1;
        } else if fn_num == 4 && wt == WIRE_LENGTH_DELIMITED {
            op_type = read_delimited_string(node_body, val_offset)?;
        }
    }

    if op_type != "Reshape" {
        return Ok((node_body.to_vec(), false, None));
    }

    let mut omit = vec![false; fields.len()];
    let mut has_allow_zero = false;
    for (idx, f) in fields.iter().enumerate() {
        if f.fn_num == 5 && f.wt == WIRE_LENGTH_DELIMITED {
            let attr_name = read_attribute_name(node_body, f.offset)?;
            if attr_name == "allowzero" {
                omit[idx] = true;
                has_allow_zero = true;
            }
        }
    }

    if !has_allow_zero {
        return Ok((node_body.to_vec(), false, Some(second_input)));
    }

    let mut out = Vec::with_capacity(node_body.len());
    for (idx, f) in fields.iter().enumerate() {
        if omit[idx] {
            continue;
        }
        write_varint_vec(&mut out, f.tag);
        out.extend_from_slice(&node_body[f.offset..f.offset + f.len]);
    }
    Ok((out, true, Some(second_input)))
}

fn read_attribute_name(node_body: &[u8], len_prefix_offset: usize) -> io::Result<String> {
    let mut pos = len_prefix_offset;
    let len = read_varint_slice(node_body, &mut pos)? as usize;
    let end = pos.saturating_add(len).min(node_body.len());
    while pos < end {
        let tag = read_varint_slice(node_body, &mut pos)?;
        let fn_num = (tag >> 3) as u32;
        let wt = (tag & 0x7) as u8;
        if fn_num == 1 && wt == WIRE_LENGTH_DELIMITED {
            return read_delimited_string(node_body, pos);
        }
        let _ = measure_field_payload(node_body, &mut pos, wt)?;
    }
    Ok(String::new())
}

fn try_read_int64_initializer(tensor_body: &[u8]) -> io::Result<Option<(String, bool)>> {
    let mut name = String::new();
    let mut data_type = 0u64;
    let mut raw_data: Option<&[u8]> = None;
    let mut int64_data: Vec<i64> = Vec::new();

    let mut pos = 0usize;
    while pos < tensor_body.len() {
        let tag = read_varint_slice(tensor_body, &mut pos)?;
        let fn_num = (tag >> 3) as u32;
        let wt = (tag & 0x7) as u8;
        match (fn_num, wt) {
            (2, WIRE_VARINT) => data_type = read_varint_slice(tensor_body, &mut pos)?,
            (7, WIRE_VARINT) => int64_data.push(read_varint_slice(tensor_body, &mut pos)? as i64),
            (7, WIRE_LENGTH_DELIMITED) => {
                let len = read_varint_slice(tensor_body, &mut pos)? as usize;
                let end = pos.saturating_add(len).min(tensor_body.len());
                while pos < end {
                    int64_data.push(read_varint_slice(tensor_body, &mut pos)? as i64);
                }
            }
            (8, WIRE_LENGTH_DELIMITED) => {
                name = read_delimited_string(tensor_body, pos)?;
                let _ = measure_field_payload(tensor_body, &mut pos, wt)?;
            }
            (9, WIRE_LENGTH_DELIMITED) => {
                let len = read_varint_slice(tensor_body, &mut pos)? as usize;
                let end = pos.saturating_add(len).min(tensor_body.len());
                raw_data = Some(&tensor_body[pos..end]);
                pos = end;
            }
            _ => {
                let _ = measure_field_payload(tensor_body, &mut pos, wt)?;
            }
        }
    }

    if data_type != TENSOR_DATA_TYPE_INT64 || name.is_empty() {
        return Ok(None);
    }

    let has_zero = if let Some(raw) = raw_data
        && !raw.is_empty()
    {
        if raw.len() % 8 != 0 {
            return Ok(None);
        }
        raw.as_chunks::<8>()
            .0
            .iter()
            .any(|chunk| i64::from_le_bytes(*chunk) == 0)
    } else {
        int64_data.contains(&0)
    };

    Ok(Some((name, has_zero)))
}

fn read_delimited_string(buf: &[u8], len_prefix_offset: usize) -> io::Result<String> {
    let mut pos = len_prefix_offset;
    let len = read_varint_slice(buf, &mut pos)? as usize;
    let end = pos.saturating_add(len).min(buf.len());
    Ok(String::from_utf8_lossy(&buf[pos..end]).into_owned())
}

fn measure_field_payload(buf: &[u8], pos: &mut usize, wire_type: u8) -> io::Result<usize> {
    let start = *pos;
    match wire_type {
        WIRE_VARINT => {
            let _ = read_varint_slice(buf, pos)?;
        }
        WIRE_FIXED64 => {
            *pos = pos.saturating_add(8).min(buf.len());
        }
        WIRE_LENGTH_DELIMITED => {
            let len = read_varint_slice(buf, pos)? as usize;
            *pos = pos.saturating_add(len).min(buf.len());
        }
        WIRE_FIXED32 => {
            *pos = pos.saturating_add(4).min(buf.len());
        }
        other => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unsupported protobuf wire type {other}"),
            ));
        }
    }
    Ok(*pos - start)
}

fn read_varint_slice(buf: &[u8], pos: &mut usize) -> io::Result<u64> {
    let mut result = 0u64;
    let mut shift = 0u32;
    loop {
        let b = *buf.get(*pos).ok_or_else(|| {
            io::Error::new(io::ErrorKind::UnexpectedEof, "truncated varint in protobuf")
        })?;
        *pos += 1;
        result |= u64::from(b & 0x7F) << shift;
        if (b & 0x80) == 0 {
            return Ok(result);
        }
        shift += 7;
        if shift >= 64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "varint overflow",
            ));
        }
    }
}

fn copy_raw_field(
    input: &mut File,
    output: &mut File,
    field_start: u64,
    wire_type: u8,
) -> io::Result<()> {
    skip_field_payload(input, wire_type)?;
    let end = input.stream_position()?;
    let count = end - field_start;
    input.seek(SeekFrom::Start(field_start))?;
    copy_exact(input, output, count)
}

fn skip_field_payload(input: &mut File, wire_type: u8) -> io::Result<()> {
    match wire_type {
        WIRE_VARINT => {
            let _ = read_varint_stream(input)?;
        }
        WIRE_FIXED64 => {
            input.seek(SeekFrom::Current(8))?;
        }
        WIRE_LENGTH_DELIMITED => {
            let len = read_varint_stream(input)?;
            input.seek(SeekFrom::Current(len as i64))?;
        }
        WIRE_FIXED32 => {
            input.seek(SeekFrom::Current(4))?;
        }
        other => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unsupported protobuf wire type {other}"),
            ));
        }
    }
    Ok(())
}

fn copy_exact(input: &mut File, output: &mut File, mut remaining: u64) -> io::Result<()> {
    let mut buf = [0u8; 64 * 1024];
    while remaining > 0 {
        let chunk = (buf.len() as u64).min(remaining) as usize;
        input.read_exact(&mut buf[..chunk])?;
        output.write_all(&buf[..chunk])?;
        remaining -= chunk as u64;
    }
    Ok(())
}

fn read_exact_vec(input: &mut File, count: usize) -> io::Result<Vec<u8>> {
    let mut buf = vec![0u8; count];
    input.read_exact(&mut buf)?;
    Ok(buf)
}

fn try_read_varint_stream(stream: &mut File) -> io::Result<Option<u64>> {
    let mut value = 0u64;
    let mut shift = 0u32;
    let mut byte = [0u8; 1];
    loop {
        let n = stream.read(&mut byte)?;
        if n == 0 {
            if shift == 0 {
                return Ok(None);
            }
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
        }
        let b = byte[0];
        value |= u64::from(b & 0x7F) << shift;
        if (b & 0x80) == 0 {
            return Ok(Some(value));
        }
        shift += 7;
        if shift >= 64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "varint overflow",
            ));
        }
    }
}

fn read_varint_stream(stream: &mut File) -> io::Result<u64> {
    try_read_varint_stream(stream)?.ok_or_else(|| io::Error::from(io::ErrorKind::UnexpectedEof))
}

fn write_varint_stream(stream: &mut File, mut value: u64) -> io::Result<()> {
    while value >= 0x80 {
        stream.write_all(&[((value as u8) & 0x7F) | 0x80])?;
        value >>= 7;
    }
    stream.write_all(&[value as u8])
}

fn write_varint_vec(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push(((value as u8) & 0x7F) | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

fn varint_byte_count(mut value: u64) -> i64 {
    let mut count = 1i64;
    while value >= 0x80 {
        count += 1;
        value >>= 7;
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("seiri-dml-{label}-{nanos}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn pb_field(fn_num: u32, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        write_varint_vec(
            &mut out,
            ((fn_num as u64) << 3) | u64::from(WIRE_LENGTH_DELIMITED),
        );
        write_varint_vec(&mut out, payload.len() as u64);
        out.extend_from_slice(payload);
        out
    }

    fn pb_varint(fn_num: u32, val: u64) -> Vec<u8> {
        let mut out = Vec::new();
        write_varint_vec(&mut out, (fn_num as u64) << 3);
        write_varint_vec(&mut out, val);
        out
    }

    fn make_synthetic_onnx(shape_dims: &[i64], with_allowzero: bool) -> Vec<u8> {
        let mut node = Vec::new();
        node.extend_from_slice(&pb_field(1, b"x"));
        node.extend_from_slice(&pb_field(1, b"target_shape"));
        node.extend_from_slice(&pb_field(2, b"y"));
        node.extend_from_slice(&pb_field(4, b"Reshape"));
        if with_allowzero {
            let mut attr = Vec::new();
            attr.extend_from_slice(&pb_field(1, b"allowzero"));
            attr.extend_from_slice(&pb_varint(3, 1));
            node.extend_from_slice(&pb_field(5, &attr));
        }

        let mut init = Vec::new();
        init.extend_from_slice(&pb_varint(2, TENSOR_DATA_TYPE_INT64));
        init.extend_from_slice(&pb_field(8, b"target_shape"));
        let mut raw = Vec::new();
        for &d in shape_dims {
            raw.extend_from_slice(&d.to_le_bytes());
        }
        init.extend_from_slice(&pb_field(9, &raw));

        let mut graph = Vec::new();
        graph.extend_from_slice(&pb_field(1, &node));
        graph.extend_from_slice(&pb_field(5, &init));

        let mut model = Vec::new();
        model.extend_from_slice(&pb_varint(1, 9)); // ir_version
        model.extend_from_slice(&pb_field(7, &graph));
        model
    }

    #[test]
    fn sanitizer_strips_allowzero_when_shape_initializer_has_no_zeros() {
        let dir = temp_dir("safe");
        let onnx = dir.join("model.onnx");
        fs::write(&onnx, make_synthetic_onnx(&[1, 64], true)).unwrap();

        let dml = try_prepare_dml_model(&onnx).expect("expected sanitized dml copy");
        assert!(dml.is_file());
        // Sanitized model should not need stripping again when re-analyzed.
        assert!(!analyze_graph(&dml).unwrap().unwrap().has_allow_zero);
        assert!(try_prepare_dml_model(&onnx).is_some());

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn sanitizer_refuses_to_strip_allowzero_when_shape_contains_zero() {
        let dir = temp_dir("unsafe-zero");
        let onnx = dir.join("model.onnx");
        fs::write(&onnx, make_synthetic_onnx(&[0, 64], true)).unwrap();

        assert!(try_prepare_dml_model(&onnx).is_none());
        let _ = fs::remove_dir_all(dir);
    }
}
