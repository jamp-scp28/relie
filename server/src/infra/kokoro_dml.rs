//! Rewrites `kokoro-v1.0.onnx` into a DirectML-compatible copy, once, next to the original.
//!
//! DirectML rejects the model's depthwise 1-D `ConvTranspose` nodes (group > 1, `output_padding` = 1):
//! the first run fails with E_INVALIDARG at `/encoder/F0.1/pool/ConvTranspose`. Each such node becomes
//! an equivalent 2-D one, with `output_padding` folded into the end pad:
//!
//! `Unsqueeze(x, [2])`, `Unsqueeze(w, [2])` → `ConvTranspose` (kernel `[1, k]`, pads `[0, pb, 0, pe - op]`)
//! → `Squeeze(y, [2])`.
//!
//! Trimming `op` less from the end of the full transposed output selects exactly the same samples as
//! `pads = [pb, pe]` + `output_padding = op`, so on CPU the rewritten model's output is bit-identical.
//!
//! The ONNX protobuf is edited at the wire level: only `GraphProto.node` entries that need the rewrite are
//! decoded; everything else (including ~300 MB of weights) is copied through untouched.
use std::io::Write;
use std::path::{Path, PathBuf};

/// Bump when the rewrite changes so stale copies are regenerated.
const REWRITE_VERSION: u32 = 1;

/// Returns the DirectML-compatible copy of `src`, creating it if it's missing or older than `src`.
pub fn ensure_dml_model(src: &Path) -> Result<PathBuf, String> {
    let stem = src.file_stem().and_then(|s| s.to_str()).unwrap_or("model");
    let dst = src.with_file_name(format!("{stem}.dml-v{REWRITE_VERSION}.onnx"));
    let src_mtime = std::fs::metadata(src).and_then(|m| m.modified()).ok();
    let dst_mtime = std::fs::metadata(&dst).and_then(|m| m.modified()).ok();
    if let (Some(s), Some(d)) = (src_mtime, dst_mtime) {
        if d >= s {
            return Ok(dst);
        }
    }
    let data = std::fs::read(src).map_err(|e| format!("Read {}: {e}", src.display()))?;
    let (segments, rewritten) = rewrite_model(&data)?;
    if rewritten == 0 {
        // Nothing DirectML chokes on: use the original as is.
        return Ok(src.to_path_buf());
    }
    let tmp = dst.with_extension("onnx.tmp");
    {
        let file = std::fs::File::create(&tmp).map_err(|e| format!("Create {}: {e}", tmp.display()))?;
        let mut w = std::io::BufWriter::with_capacity(1 << 20, file);
        for seg in &segments {
            let bytes = match seg {
                Seg::Raw(r) => &data[r.clone()],
                Seg::Owned(v) => v.as_slice(),
            };
            w.write_all(bytes).map_err(|e| format!("Write {}: {e}", tmp.display()))?;
        }
        w.flush().map_err(|e| format!("Write {}: {e}", tmp.display()))?;
    }
    std::fs::rename(&tmp, &dst).map_err(|e| format!("Rename {}: {e}", dst.display()))?;
    Ok(dst)
}

enum Seg {
    Raw(std::ops::Range<usize>),
    Owned(Vec<u8>),
}

fn read_varint(buf: &[u8], pos: &mut usize) -> Result<u64, String> {
    let mut v = 0u64;
    for shift in (0..64).step_by(7) {
        let b = *buf.get(*pos).ok_or("ONNX protobuf: truncated varint")?;
        *pos += 1;
        v |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Ok(v);
        }
    }
    Err("ONNX protobuf: varint too long".into())
}

/// One field: (field number, wire type, payload range for length-delimited fields / varint value).
struct Field {
    num: u64,
    wire: u8,
    start: usize,
    end: usize,
    payload: std::ops::Range<usize>,
    varint: u64,
}

fn next_field(buf: &[u8], pos: &mut usize) -> Result<Field, String> {
    let start = *pos;
    let tag = read_varint(buf, pos)?;
    let (num, wire) = (tag >> 3, (tag & 7) as u8);
    let mut varint = 0;
    let payload = match wire {
        0 => {
            varint = read_varint(buf, pos)?;
            *pos..*pos
        }
        1 => {
            *pos += 8;
            *pos - 8..*pos
        }
        2 => {
            let len = read_varint(buf, pos)? as usize;
            let s = *pos;
            *pos = pos.checked_add(len).ok_or("ONNX protobuf: bad length")?;
            s..*pos
        }
        5 => {
            *pos += 4;
            *pos - 4..*pos
        }
        w => return Err(format!("ONNX protobuf: unsupported wire type {w}")),
    };
    if *pos > buf.len() {
        return Err("ONNX protobuf: field past end of buffer".into());
    }
    Ok(Field { num, wire, start, end: *pos, payload, varint })
}

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}

fn put_tag(out: &mut Vec<u8>, num: u64, wire: u8) {
    put_varint(out, (num << 3) | u64::from(wire));
}

fn put_bytes(out: &mut Vec<u8>, num: u64, bytes: &[u8]) {
    put_tag(out, num, 2);
    put_varint(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

/// Splits the model into segments with rewritten graph nodes; returns how many nodes were rewritten.
fn rewrite_model(data: &[u8]) -> Result<(Vec<Seg>, usize), String> {
    let mut segs = Vec::new();
    let mut rewritten = 0;
    let mut pos = 0;
    while pos < data.len() {
        let f = next_field(data, &mut pos)?;
        // ModelProto.graph = 7
        if f.num == 7 && f.wire == 2 {
            let (graph_segs, n) = rewrite_graph(data, f.payload.clone())?;
            rewritten += n;
            let len: usize = graph_segs.iter().map(seg_len).sum();
            let mut hdr = Vec::new();
            put_tag(&mut hdr, 7, 2);
            put_varint(&mut hdr, len as u64);
            segs.push(Seg::Owned(hdr));
            segs.extend(graph_segs);
        } else {
            segs.push(Seg::Raw(f.start..f.end));
        }
    }
    Ok((segs, rewritten))
}

fn seg_len(s: &Seg) -> usize {
    match s {
        Seg::Raw(r) => r.len(),
        Seg::Owned(v) => v.len(),
    }
}

fn rewrite_graph(data: &[u8], range: std::ops::Range<usize>) -> Result<(Vec<Seg>, usize), String> {
    let mut segs = Vec::new();
    let mut rewritten = 0;
    let mut pos = range.start;
    let end = range.end;
    while pos < end {
        let f = next_field(&data[..end], &mut pos)?;
        // GraphProto.node = 1
        if f.num == 1 && f.wire == 2 {
            let node = parse_node(&data[f.payload.clone()])?;
            if let Some(replacement) = rewrite_node(&node) {
                let mut out = Vec::new();
                for n in replacement {
                    put_bytes(&mut out, 1, &n);
                }
                segs.push(Seg::Owned(out));
                rewritten += 1;
                continue;
            }
        }
        segs.push(Seg::Raw(f.start..f.end));
    }
    Ok((segs, rewritten))
}

#[derive(Default)]
struct Node {
    inputs: Vec<String>,
    outputs: Vec<String>,
    name: String,
    op_type: String,
    domain: String,
    ints: Vec<(String, Vec<i64>)>,
    other_attrs: usize,
}

impl Node {
    fn attr(&self, name: &str) -> Option<&[i64]> {
        self.ints.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_slice())
    }
}

fn utf8(b: &[u8]) -> Result<String, String> {
    String::from_utf8(b.to_vec()).map_err(|_| "ONNX protobuf: non-UTF-8 string".to_string())
}

fn parse_node(buf: &[u8]) -> Result<Node, String> {
    let mut n = Node::default();
    let mut pos = 0;
    while pos < buf.len() {
        let f = next_field(buf, &mut pos)?;
        let p = &buf[f.payload.clone()];
        match (f.num, f.wire) {
            (1, 2) => n.inputs.push(utf8(p)?),
            (2, 2) => n.outputs.push(utf8(p)?),
            (3, 2) => n.name = utf8(p)?,
            (4, 2) => n.op_type = utf8(p)?,
            (7, 2) => n.domain = utf8(p)?,
            (5, 2) => match parse_attr(p)? {
                Attr::Int(a) => n.ints.push(a),
                Attr::Ignorable => {}
                Attr::Other => n.other_attrs += 1,
            },
            _ => {}
        }
    }
    Ok(n)
}

enum Attr {
    Int((String, Vec<i64>)),
    Ignorable,
    Other,
}

/// Parses an AttributeProto holding `i` (INT) or `ints` (INTS), or an ignorable default like `auto_pad = "NOTSET"`.
fn parse_attr(buf: &[u8]) -> Result<Attr, String> {
    let mut name = String::new();
    let mut vals = Vec::new();
    let mut str_val: Option<&[u8]> = None;
    let mut kind = 0u64;
    let mut pos = 0;
    while pos < buf.len() {
        let f = next_field(buf, &mut pos)?;
        match (f.num, f.wire) {
            (1, 2) => name = utf8(&buf[f.payload.clone()])?,
            (3, 0) => vals.push(f.varint as i64),
            (4, 2) => str_val = Some(&buf[f.payload.clone()]),
            (8, 0) => vals.push(f.varint as i64),
            (8, 2) => {
                let mut p = f.payload.start;
                while p < f.payload.end {
                    vals.push(read_varint(&buf[..f.payload.end], &mut p)? as i64);
                }
            }
            (20, 0) => kind = f.varint,
            _ => {}
        }
    }
    // AttributeType INT = 2, STRING = 3, INTS = 7
    if kind == 2 || kind == 7 {
        Ok(Attr::Int((name, vals)))
    } else if kind == 3 && name == "auto_pad" && str_val == Some(b"NOTSET") {
        Ok(Attr::Ignorable)
    } else {
        Ok(Attr::Other)
    }
}

fn enc_ints_attr(name: &str, vals: &[i64]) -> Vec<u8> {
    let mut a = Vec::new();
    put_bytes(&mut a, 1, name.as_bytes());
    let mut packed = Vec::new();
    for &v in vals {
        put_varint(&mut packed, v as u64);
    }
    put_bytes(&mut a, 8, &packed);
    put_tag(&mut a, 20, 0);
    put_varint(&mut a, 7);
    a
}

fn enc_int_attr(name: &str, v: i64) -> Vec<u8> {
    let mut a = Vec::new();
    put_bytes(&mut a, 1, name.as_bytes());
    put_tag(&mut a, 3, 0);
    put_varint(&mut a, v as u64);
    put_tag(&mut a, 20, 0);
    put_varint(&mut a, 2);
    a
}

fn enc_node(op: &str, name: &str, inputs: &[&str], outputs: &[&str], attrs: &[Vec<u8>]) -> Vec<u8> {
    let mut n = Vec::new();
    for i in inputs {
        put_bytes(&mut n, 1, i.as_bytes());
    }
    for o in outputs {
        put_bytes(&mut n, 2, o.as_bytes());
    }
    put_bytes(&mut n, 3, name.as_bytes());
    put_bytes(&mut n, 4, op.as_bytes());
    for a in attrs {
        put_bytes(&mut n, 5, a);
    }
    n
}

/// `Constant` node producing the int64 tensor `[2]` (shape `[1]`).
fn enc_axes_const(name: &str, output: &str) -> Vec<u8> {
    let mut t = Vec::new();
    put_tag(&mut t, 1, 0); // dims
    put_varint(&mut t, 1);
    put_tag(&mut t, 2, 0); // data_type INT64 = 7
    put_varint(&mut t, 7);
    put_bytes(&mut t, 9, &2i64.to_le_bytes()); // raw_data
    let mut a = Vec::new();
    put_bytes(&mut a, 1, b"value");
    put_bytes(&mut a, 5, &t);
    put_tag(&mut a, 20, 0); // TENSOR = 4
    put_varint(&mut a, 4);
    enc_node("Constant", name, &[], &[output], &[a])
}

/// Replacement nodes for a depthwise 1-D ConvTranspose, or `None` if the node is left alone.
fn rewrite_node(n: &Node) -> Option<Vec<Vec<u8>>> {
    if n.op_type != "ConvTranspose" || !n.domain.is_empty() || n.other_attrs > 0 {
        return None;
    }
    if n.attr("group").and_then(|g| g.first().copied()).unwrap_or(1) <= 1 {
        return None;
    }
    let k = match n.attr("kernel_shape")? {
        [k] => *k,
        _ => return None,
    };
    let known = ["group", "kernel_shape", "strides", "dilations", "pads", "output_padding"];
    if n.ints.iter().any(|(name, _)| !known.contains(&name.as_str())) {
        return None;
    }
    let one = |name: &str, default: i64| match n.attr(name) {
        None => Some(default),
        Some([v]) => Some(*v),
        Some(_) => None,
    };
    let stride = one("strides", 1)?;
    let dilation = one("dilations", 1)?;
    let out_pad = one("output_padding", 0)?;
    let (pb, pe) = match n.attr("pads") {
        None => (0, 0),
        Some([b, e]) => (*b, *e),
        Some(_) => return None,
    };
    // output_padding extends the end; trimming less from the end selects the same samples.
    if pe < out_pad || n.inputs.len() < 2 || n.outputs.len() != 1 {
        return None;
    }
    let group = n.attr("group")?[0];
    let base = &n.name;
    let axes = format!("{base}_dml_axes");
    let x4 = format!("{base}_dml_x4");
    let w4 = format!("{base}_dml_w4");
    let y4 = format!("{base}_dml_y4");
    let mut conv_inputs: Vec<&str> = vec![&x4, &w4];
    conv_inputs.extend(n.inputs[2..].iter().map(String::as_str));
    Some(vec![
        enc_axes_const(&format!("{base}_dml_axes_const"), &axes),
        enc_node("Unsqueeze", &format!("{base}_dml_unsq_x"), &[&n.inputs[0], &axes], &[&x4], &[]),
        enc_node("Unsqueeze", &format!("{base}_dml_unsq_w"), &[&n.inputs[1], &axes], &[&w4], &[]),
        enc_node(
            "ConvTranspose",
            &format!("{base}_dml_2d"),
            &conv_inputs,
            &[&y4],
            &[
                enc_ints_attr("dilations", &[1, dilation]),
                enc_int_attr("group", group),
                enc_ints_attr("kernel_shape", &[1, k]),
                enc_ints_attr("pads", &[0, pb, 0, pe - out_pad]),
                enc_ints_attr("strides", &[1, stride]),
            ],
        ),
        enc_node("Squeeze", &format!("{base}_dml_sq"), &[&y4, &axes], &[&n.outputs[0]], &[]),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conv_node(group: i64, out_pad: i64) -> Vec<u8> {
        enc_node(
            "ConvTranspose",
            "/enc/pool/ConvTranspose",
            &["x", "w", "b"],
            &["y"],
            &[
                enc_ints_attr("dilations", &[1]),
                enc_int_attr("group", group),
                enc_ints_attr("kernel_shape", &[3]),
                enc_ints_attr("output_padding", &[out_pad]),
                enc_ints_attr("pads", &[1, 1]),
                enc_ints_attr("strides", &[2]),
            ],
        )
    }

    #[test]
    fn rewrites_depthwise_conv_transpose_only() {
        let dw = parse_node(&conv_node(512, 1)).unwrap();
        let out = rewrite_node(&dw).expect("depthwise node is rewritten");
        assert_eq!(out.len(), 5);
        let conv = parse_node(&out[3]).unwrap();
        assert_eq!(conv.op_type, "ConvTranspose");
        assert_eq!(conv.inputs, ["/enc/pool/ConvTranspose_dml_x4", "/enc/pool/ConvTranspose_dml_w4", "b"]);
        assert_eq!(conv.attr("pads"), Some(&[0, 1, 0, 0][..]));
        assert_eq!(conv.attr("kernel_shape"), Some(&[1, 3][..]));
        assert_eq!(conv.attr("strides"), Some(&[1, 2][..]));
        assert_eq!(conv.attr("group"), Some(&[512][..]));
        assert!(conv.attr("output_padding").is_none());
        assert_eq!(parse_node(&out[4]).unwrap().outputs, ["y"]);

        assert!(rewrite_node(&parse_node(&conv_node(1, 1)).unwrap()).is_none());

        // FP16 ONNX models include `auto_pad = "NOTSET"` on ConvTranspose; it must still rewrite.
        let mut auto_pad = Vec::new();
        put_bytes(&mut auto_pad, 1, b"auto_pad");
        put_bytes(&mut auto_pad, 4, b"NOTSET");
        put_tag(&mut auto_pad, 20, 0);
        put_varint(&mut auto_pad, 3);
        let with_autopad = enc_node(
            "ConvTranspose",
            "/enc/pool/ConvTranspose",
            &["x", "w", "b"],
            &["y"],
            &[
                auto_pad,
                enc_ints_attr("dilations", &[1]),
                enc_int_attr("group", 512),
                enc_ints_attr("kernel_shape", &[3]),
                enc_ints_attr("output_padding", &[1]),
                enc_ints_attr("pads", &[1, 1]),
                enc_ints_attr("strides", &[2]),
            ],
        );
        assert!(rewrite_node(&parse_node(&with_autopad).unwrap()).is_some());
    }

    #[test]
    fn graph_rewrite_keeps_other_fields_and_fixes_lengths() {
        let mut graph = Vec::new();
        put_bytes(&mut graph, 1, &enc_node("Relu", "r", &["a"], &["x"], &[]));
        put_bytes(&mut graph, 1, &conv_node(4, 1));
        put_bytes(&mut graph, 2, b"graph-name");
        let mut model = Vec::new();
        put_tag(&mut model, 1, 0);
        put_varint(&mut model, 9); // ir_version
        put_bytes(&mut model, 7, &graph);

        let (segs, n) = rewrite_model(&model).unwrap();
        assert_eq!(n, 1);
        let mut out = Vec::new();
        for s in &segs {
            match s {
                Seg::Raw(r) => out.extend_from_slice(&model[r.clone()]),
                Seg::Owned(v) => out.extend_from_slice(v),
            }
        }
        // Re-parse: ir_version, then a graph with Relu + 5 replacement nodes + name.
        let mut pos = 0;
        let ir = next_field(&out, &mut pos).unwrap();
        assert_eq!((ir.num, ir.varint), (1, 9));
        let g = next_field(&out, &mut pos).unwrap();
        assert_eq!(pos, out.len());
        let mut gp = g.payload.start;
        let mut ops = Vec::new();
        let mut name = None;
        while gp < g.payload.end {
            let f = next_field(&out[..g.payload.end], &mut gp).unwrap();
            match f.num {
                1 => ops.push(parse_node(&out[f.payload]).unwrap().op_type),
                2 => name = Some(out[f.payload].to_vec()),
                _ => {}
            }
        }
        assert_eq!(ops, ["Relu", "Constant", "Unsqueeze", "Unsqueeze", "ConvTranspose", "Squeeze"]);
        assert_eq!(name.as_deref(), Some(&b"graph-name"[..]));
    }
}
