//! Shared helpers for pure-Rust iOS backup exporters.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{DateTime, NaiveDateTime, TimeZone, Utc};
use flate2::read::GzDecoder;
use rusqlite::{Connection, OpenFlags, types::ValueRef};
use serde::Serialize;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

pub const APPLE_EPOCH: i64 = 978_307_200; // 2001-01-01T00:00:00Z

#[derive(Debug, Clone, Serialize)]
pub struct ExportedFile {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rows: Option<usize>,
    pub bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

pub fn open_ro(db_path: &Path) -> Result<Connection> {
    Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .with_context(|| format!("opening SQLite database {}", db_path.display()))
}

pub fn has_table(con: &Connection, table: &str) -> bool {
    con.query_row(
        "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1",
        [table],
        |_| Ok(()),
    )
    .is_ok()
}

pub fn table_columns(con: &Connection, table: &str) -> HashSet<String> {
    let mut cols = HashSet::new();
    let sql = format!("PRAGMA table_info({table})");
    if let Ok(mut stmt) = con.prepare(&sql) {
        if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(1)) {
            for col in rows.flatten() {
                cols.insert(col);
            }
        }
    }
    cols
}

pub fn apple_datetime(val: Option<f64>) -> Option<DateTime<Utc>> {
    let mut num = val?;
    if !num.is_finite() || num == 0.0 {
        return None;
    }
    if num.abs() > 1e12 {
        num /= 1e9;
    }
    let total = APPLE_EPOCH as f64 + num;
    let secs = total.trunc() as i64;
    let nanos = ((total.fract().abs()) * 1e9).clamp(0.0, 999_999_999.0) as u32;
    Utc.timestamp_opt(secs, nanos).single()
}

pub fn fmt_apple_ts(val: Option<f64>) -> String {
    apple_datetime(val)
        .map(|dt| dt.format("%Y-%m-%d %H:%M:%S UTC").to_string())
        .unwrap_or_default()
}

pub fn fmt_apple_iso(val: Option<f64>) -> String {
    apple_datetime(val)
        .map(|dt| dt.format("%Y-%m-%dT%H:%M:%S+00:00").to_string())
        .unwrap_or_default()
}

pub fn value_as_f64(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

pub fn value_as_i64(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        Value::Bool(b) => Some(if *b { 1 } else { 0 }),
        _ => None,
    }
}

pub fn value_as_str(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

pub fn value_as_bool(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
        Some(Value::String(s)) => !s.is_empty() && s != "0" && !s.eq_ignore_ascii_case("false"),
        _ => false,
    }
}

/// Convert a SQLite cell into JSON-friendly `serde_json::Value`.
pub fn sql_cell_to_value(cell: ValueRef<'_>) -> Value {
    match cell {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => Value::from(i),
        ValueRef::Real(f) => Value::from(f),
        ValueRef::Text(t) => Value::String(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(b) => {
            if b.starts_with(b"bplist00") {
                if let Ok(pv) = plist::from_bytes::<plist::Value>(b) {
                    return plist_to_json(&pv);
                }
            }
            match std::str::from_utf8(b) {
                Ok(s) => Value::String(s.to_string()),
                Err(_) => Value::String(hex::encode(b)),
            }
        }
    }
}

pub fn plist_to_json(v: &plist::Value) -> Value {
    match v {
        plist::Value::Array(arr) => Value::Array(arr.iter().map(plist_to_json).collect()),
        plist::Value::Dictionary(dict) => {
            let mut map = Map::new();
            for (k, val) in dict {
                map.insert(k.clone(), plist_to_json(val));
            }
            Value::Object(map)
        }
        plist::Value::Boolean(b) => Value::Bool(*b),
        plist::Value::Data(d) => match std::str::from_utf8(d) {
            Ok(s) => Value::String(s.to_string()),
            Err(_) => Value::String(hex::encode(d)),
        },
        plist::Value::Date(d) => {
            let st: std::time::SystemTime = (*d).into();
            let dt: DateTime<Utc> = st.into();
            Value::String(dt.format("%Y-%m-%d %H:%M:%S").to_string())
        }
        plist::Value::Real(f) => Value::from(*f),
        plist::Value::Integer(i) => {
            if let Some(n) = i.as_signed() {
                Value::from(n)
            } else if let Some(u) = i.as_unsigned() {
                Value::from(u)
            } else {
                Value::Null
            }
        }
        plist::Value::String(s) => Value::String(s.clone()),
        plist::Value::Uid(u) => Value::from(u.get()),
        _ => Value::Null,
    }
}

pub fn table_records(con: &Connection, table: &str) -> Vec<BTreeMap<String, Value>> {
    if !has_table(con, table) {
        return Vec::new();
    }
    let cols = table_columns(con, table);
    let order = if cols.contains("Z_PK") {
        " ORDER BY Z_PK"
    } else {
        ""
    };
    let sql = format!("SELECT * FROM {table}{order}");
    let Ok(mut stmt) = con.prepare(&sql) else {
        return Vec::new();
    };
    let col_names: Vec<String> = stmt.column_names().iter().map(|s| (*s).to_string()).collect();
    let mut out = Vec::new();
    let Ok(mut rows) = stmt.query([]) else {
        return out;
    };
    while let Ok(Some(row)) = rows.next() {
        let mut map = BTreeMap::new();
        for (i, name) in col_names.iter().enumerate() {
            if let Ok(vr) = row.get_ref(i) {
                map.insert(name.clone(), sql_cell_to_value(vr));
            }
        }
        out.push(map);
    }
    out
}

pub fn pick<'a>(rec: &'a BTreeMap<String, Value>, names: &[&str]) -> Option<&'a Value> {
    for &n in names {
        if let Some(v) = rec.get(n) {
            if !v.is_null() {
                return Some(v);
            }
        }
    }
    None
}

pub fn csv_escape(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
    }
}

pub fn write_text(
    path: &Path,
    text: &str,
    fmt: Option<&str>,
    rows: Option<usize>,
) -> Result<ExportedFile> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, text.as_bytes()).with_context(|| format!("writing {}", path.display()))?;
    let bytes = text.len() as u64;
    let format = fmt
        .map(str::to_string)
        .or_else(|| path.extension().and_then(|e| e.to_str()).map(str::to_string));
    Ok(ExportedFile {
        path: path.display().to_string(),
        format,
        rows,
        bytes,
        sha256: None,
    })
}

/// Guard CSV cells against spreadsheet formula injection (`=`, `+`, `-`, `@`, `\t`, `\r`)
/// while leaving pure signed numbers (e.g. GPS coordinates like `-12.345`) untouched.
pub fn sanitize_csv_cell(s: &str) -> std::borrow::Cow<'_, str> {
    let Some(first) = s.chars().next() else {
        return std::borrow::Cow::Borrowed(s);
    };
    let risky = matches!(first, '=' | '+' | '-' | '@' | '\t' | '\r');
    if !risky {
        return std::borrow::Cow::Borrowed(s);
    }
    if (first == '-' || first == '+') && s.trim().parse::<f64>().is_ok() {
        return std::borrow::Cow::Borrowed(s);
    }
    std::borrow::Cow::Owned(format!("'{s}"))
}

pub fn write_csv(path: &Path, header: &[&str], rows: &[Vec<String>]) -> Result<ExportedFile> {
    let mut buf = String::new();
    buf.push_str(
        &header
            .iter()
            .map(|h| csv_escape(h))
            .collect::<Vec<_>>()
            .join(","),
    );
    buf.push_str("\r\n");
    for row in rows {
        buf.push_str(
            &row.iter()
                .map(|c| csv_escape(&sanitize_csv_cell(c)))
                .collect::<Vec<_>>()
                .join(","),
        );
        buf.push_str("\r\n");
    }
    write_text(path, &buf, Some("csv"), Some(rows.len()))
}

pub fn write_json<T: Serialize>(
    path: &Path,
    data: &T,
    rows: Option<usize>,
) -> Result<ExportedFile> {
    let text = serde_json::to_string_pretty(data)?;
    write_text(path, &text, Some("json"), rows)
}

pub fn write_binary(path: &Path, data: &[u8]) -> Result<ExportedFile> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, data).with_context(|| format!("writing {}", path.display()))?;
    let sha = hex::encode(Sha256::digest(data));
    Ok(ExportedFile {
        path: path.display().to_string(),
        format: path.extension().and_then(|e| e.to_str()).map(str::to_string),
        rows: None,
        bytes: data.len() as u64,
        sha256: Some(sha),
    })
}

pub fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#x27;")
}

pub fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn image_extension(data: &[u8]) -> (&'static str, &'static str) {
    if data.starts_with(b"\xff\xd8\xff") {
        return (".jpg", "image/jpeg");
    }
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        return (".png", "image/png");
    }
    if data.len() >= 12 && &data[4..8] == b"ftyp" {
        let brand = &data[8..12];
        if matches!(
            brand,
            b"heic" | b"heix" | b"hevc" | b"hevx" | b"mif1" | b"msf1" | b"heim" | b"heis"
        ) {
            return (".heic", "image/heic");
        }
        if matches!(brand, b"avif" | b"avis") {
            return (".avif", "image/avif");
        }
    }
    if data.starts_with(b"GIF8") {
        return (".gif", "image/gif");
    }
    if data.starts_with(b"BM") {
        return (".bmp", "image/bmp");
    }
    (".img", "application/octet-stream")
}

pub fn is_jpeg(data: &[u8]) -> bool {
    data.starts_with(b"\xff\xd8\xff")
}

pub fn vcard_fold(line: &str, first: usize, rest: usize) -> String {
    if line.len() <= first {
        return line.to_string();
    }
    let mut chunks = Vec::new();
    let bytes = line.as_bytes();
    let mut idx = first.min(bytes.len());
    while !line.is_char_boundary(idx) && idx > 0 {
        idx -= 1;
    }
    chunks.push(line[..idx].to_string());
    let mut rem = &line[idx..];
    while !rem.is_empty() {
        let mut take = rest.min(rem.len());
        while !rem.is_char_boundary(take) && take > 0 {
            take -= 1;
        }
        if take == 0 {
            take = rem.chars().next().map(char::len_utf8).unwrap_or(rem.len());
        }
        chunks.push(format!(" {}", &rem[..take]));
        rem = &rem[take..];
    }
    chunks.join("\n")
}

pub fn safe_filename(name: &str, fallback: &str) -> String {
    let base = Path::new(name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(name);
    let mut out = String::with_capacity(base.len());
    let mut last_us = false;
    for ch in base.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
            out.push(ch);
            last_us = false;
        } else if !last_us {
            out.push('_');
            last_us = true;
        }
    }
    let trimmed = out.trim_matches(|c| c == '.' || c == '_');
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

fn safe_join_under_base(base: &Path, rel: &str) -> Option<PathBuf> {
    use std::path::Component;
    if rel.is_empty() || rel.contains('\0') {
        return None;
    }
    let mut out = base.to_path_buf();
    let mut has_normal = false;
    for comp in Path::new(rel).components() {
        match comp {
            Component::Normal(seg) => {
                out.push(seg);
                has_normal = true;
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
            Component::CurDir => {}
        }
    }
    if has_normal { Some(out) } else { None }
}

pub fn resolve_attachment_path(raw: &str, base: &Path) -> Option<PathBuf> {
    if raw.is_empty() {
        return None;
    }
    let canon_base = base.canonicalize().ok()?;
    let normalized = raw.replace('\\', "/");
    let normalized = normalized.trim();
    let mut candidates = Vec::new();
    let marker = "Library/SMS/";
    if let Some(idx) = normalized.find(marker)
        && let Some(p) = safe_join_under_base(&canon_base, &normalized[idx + marker.len()..])
    {
        candidates.push(p);
    }
    if let Some(bn) = Path::new(normalized).file_name().and_then(|s| s.to_str())
        && !bn.is_empty()
        && bn != "."
        && bn != ".."
    {
        candidates.push(canon_base.join("Attachments").join(bn));
        candidates.push(canon_base.join(bn));
    }
    if !normalized.starts_with('/')
        && !normalized.starts_with('~')
        && let Some(p) = safe_join_under_base(&canon_base, normalized)
    {
        candidates.push(p);
    }
    candidates.into_iter().find_map(|p| {
        let canon = p.canonicalize().ok()?;
        if canon.starts_with(&canon_base) && canon.is_file() {
            Some(canon)
        } else {
            None
        }
    })
}

/// Extract UTF-8 text from an iOS `message.attributedBody` typedstream blob.
/// Strips U+FFFC / U+FFFD attachment/app placeholder characters (per `imessage-exporter`).
pub fn decode_attributed_body(blob: &[u8]) -> Option<String> {
    let marker = b"NSString";
    let idx = blob.windows(marker.len()).position(|w| w == marker)?;
    let mut pos = idx + marker.len() + 5;
    if pos >= blob.len() {
        return None;
    }
    let first = blob[pos];
    pos += 1;
    let length: usize = if first < 0x80 {
        first as usize
    } else if first == 0x81 && pos + 2 <= blob.len() {
        let n = u16::from_le_bytes([blob[pos], blob[pos + 1]]) as usize;
        pos += 2;
        n
    } else if first == 0x82 && pos + 3 <= blob.len() {
        let n = u32::from_le_bytes([blob[pos], blob[pos + 1], blob[pos + 2], 0]) as usize;
        pos += 3;
        n
    } else if first == 0x83 && pos + 4 <= blob.len() {
        let n =
            u32::from_le_bytes([blob[pos], blob[pos + 1], blob[pos + 2], blob[pos + 3]]) as usize;
        pos += 4;
        n
    } else {
        return None;
    };
    if length == 0 || pos + length > blob.len() {
        return None;
    }
    let raw = String::from_utf8_lossy(&blob[pos..pos + length]);
    let cleaned = raw
        .trim_matches('\0')
        .replace(['\u{FFFC}', '\u{FFFD}'], "")
        .trim()
        .to_string();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

fn read_pb_varint(buf: &[u8], mut pos: usize) -> Option<(u64, usize)> {
    let mut val = 0u64;
    let mut shift = 0u32;
    while pos < buf.len() && shift < 64 {
        let b = buf[pos];
        pos += 1;
        val |= ((b & 0x7F) as u64) << shift;
        if b & 0x80 == 0 {
            return Some((val, pos));
        }
        shift += 7;
    }
    None
}

fn pb_iter_fields(buf: &[u8]) -> Vec<(u64, u8, &[u8])> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < buf.len() {
        let Some((tag, next)) = read_pb_varint(buf, pos) else {
            break;
        };
        pos = next;
        let field_num = tag >> 3;
        let wire_type = (tag & 0x07) as u8;
        match wire_type {
            0 => {
                let Some((_, n)) = read_pb_varint(buf, pos) else {
                    break;
                };
                out.push((field_num, wire_type, &buf[pos..n]));
                pos = n;
            }
            1 => {
                if pos + 8 > buf.len() {
                    break;
                }
                out.push((field_num, wire_type, &buf[pos..pos + 8]));
                pos += 8;
            }
            2 => {
                let Some((len, n)) = read_pb_varint(buf, pos) else {
                    break;
                };
                let len = len as usize;
                if n + len > buf.len() {
                    break;
                }
                out.push((field_num, wire_type, &buf[n..n + len]));
                pos = n + len;
            }
            5 => {
                if pos + 4 > buf.len() {
                    break;
                }
                out.push((field_num, wire_type, &buf[pos..pos + 4]));
                pos += 4;
            }
            _ => break,
        }
    }
    out
}

/// Decode Apple Notes gzipped `NoteStoreProto` (`ZICNOTEDATA.ZDATA`) into plain UTF-8 text.
pub fn decode_apple_note_zdata(zdata: Option<&[u8]>) -> String {
    let Some(bytes) = zdata else {
        return String::new();
    };
    if bytes.is_empty() {
        return String::new();
    }
    let mut dec = GzDecoder::new(bytes);
    let mut raw = Vec::new();
    if dec.read_to_end(&mut raw).is_err() {
        return String::new();
    }
    for (fn1, wt1, v1) in pb_iter_fields(&raw) {
        if fn1 == 2 && wt1 == 2 {
            for (fn2, wt2, v2) in pb_iter_fields(v1) {
                if fn2 == 3 && wt2 == 2 {
                    for (fn3, wt3, v3) in pb_iter_fields(v2) {
                        if fn3 == 2 && wt3 == 2 {
                            return String::from_utf8_lossy(v3).trim().to_string();
                        }
                    }
                }
            }
        }
    }
    String::new()
}

const RTF_SKIP_DESTINATIONS: &[&str] = &[
    "fonttbl",
    "colortbl",
    "expandedcolortbl",
    "stylesheet",
    "info",
    "pict",
    "object",
    "header",
    "footer",
    "listtable",
    "listoverridetable",
    "generator",
    "themedata",
    "colorschememapping",
    "latentstyles",
    "datastore",
    "xmlnstbl",
];

fn cp1252_byte_to_char(b: u8) -> char {
    match b {
        0x80 => '€',
        0x82 => '‚',
        0x83 => 'ƒ',
        0x84 => '„',
        0x85 => '…',
        0x86 => '†',
        0x87 => '‡',
        0x88 => 'ˆ',
        0x89 => '‰',
        0x8A => 'Š',
        0x8B => '‹',
        0x8C => 'Œ',
        0x8E => 'Ž',
        0x91 => '‘',
        0x92 => '’',
        0x93 => '“',
        0x94 => '”',
        0x95 => '•',
        0x96 => '–',
        0x97 => '—',
        0x98 => '˜',
        0x99 => '™',
        0x9A => 'š',
        0x9B => '›',
        0x9C => 'œ',
        0x9E => 'ž',
        0x9F => 'Ÿ',
        other => other as char,
    }
}

/// Decode the small RTF subset written by Apple Journal and Notes.
pub fn rtf_to_text(raw: &str) -> String {
    if raw.is_empty() {
        return String::new();
    }
    let bytes = raw.as_bytes();
    let len = bytes.len();
    let mut out = String::new();
    let mut depths: Vec<bool> = Vec::new();
    let mut skip_depth: Option<usize> = None;
    let mut i = 0;

    while i < len {
        let b = bytes[i];
        if b == b'{' {
            i += 1;
            let mut skip = false;
            if i + 1 < len && bytes[i] == b'\\' && bytes[i + 1] == b'*' {
                skip = true;
                i += 2;
            }
            if i < len && bytes[i] == b'\\' {
                let mut j = i + 1;
                while j < len && bytes[j].is_ascii_alphabetic() {
                    j += 1;
                }
                if j > i + 1 {
                    let word = &raw[i + 1..j];
                    if RTF_SKIP_DESTINATIONS.contains(&word) {
                        skip = true;
                    }
                }
            }
            depths.push(skip);
            if skip && skip_depth.is_none() {
                skip_depth = Some(depths.len());
            }
            continue;
        }
        if b == b'}' {
            if !depths.is_empty() {
                if skip_depth == Some(depths.len()) {
                    skip_depth = None;
                }
                depths.pop();
            }
            i += 1;
            continue;
        }
        if b == b'\\' {
            if i + 1 >= len {
                i += 1;
                continue;
            }
            let nxt = bytes[i + 1];
            if matches!(nxt, b'\\' | b'{' | b'}') {
                if skip_depth.is_none() {
                    out.push(nxt as char);
                }
                i += 2;
                continue;
            }
            if nxt == b'\'' && i + 3 < len {
                if let Ok(hex_val) = u8::from_str_radix(&raw[i + 2..i + 4], 16) {
                    if skip_depth.is_none() {
                        out.push(cp1252_byte_to_char(hex_val));
                    }
                }
                i += 4;
                continue;
            }
            if nxt.is_ascii_alphabetic() {
                let mut j = i + 1;
                while j < len && bytes[j].is_ascii_alphabetic() {
                    j += 1;
                }
                let word = &raw[i + 1..j];
                let num_start = j;
                if j < len && bytes[j] == b'-' {
                    j += 1;
                }
                while j < len && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                let num_str = &raw[num_start..j];
                if j < len && bytes[j] == b' ' {
                    j += 1;
                }
                i = j;
                if skip_depth.is_none() {
                    if word == "par" || word == "line" {
                        out.push('\n');
                    } else if word == "tab" {
                        out.push('\t');
                    } else if word == "u" && !num_str.is_empty() {
                        if let Ok(n) = num_str.parse::<i32>() {
                            let code = n.rem_euclid(65536) as u32;
                            if let Some(ch) = char::from_u32(code) {
                                out.push(ch);
                            }
                            if i < len && !matches!(bytes[i], b'\\' | b'{' | b'}') {
                                i += 1;
                            }
                        }
                    }
                }
                continue;
            }
            i += 2;
            continue;
        }
        if skip_depth.is_none() {
            // Preserve UTF-8 multi-byte chars if present
            let ch = raw[i..].chars().next().unwrap_or(b as char);
            out.push(ch);
            i += ch.len_utf8();
        } else {
            i += 1;
        }
    }

    let cleaned = out.replace('\r', "");
    // Collapse 3+ consecutive newlines into 2
    let mut collapsed = String::with_capacity(cleaned.len());
    let mut nl_run = 0usize;
    for ch in cleaned.chars() {
        if ch == '\n' {
            nl_run += 1;
            if nl_run <= 2 {
                collapsed.push('\n');
            }
        } else {
            nl_run = 0;
            collapsed.push(ch);
        }
    }
    collapsed.trim().to_string()
}

pub fn parse_plist_date_str(v: &plist::Value) -> (String, i64) {
    if let plist::Value::Date(d) = v {
        let st: std::time::SystemTime = (*d).into();
        let dt: DateTime<Utc> = st.into();
        return (dt.format("%Y-%m-%d %H:%M:%S").to_string(), dt.timestamp());
    }
    if let plist::Value::String(s) = v {
        if let Ok(ndt) = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S") {
            let dt = Utc.from_utc_datetime(&ndt);
            return (s.clone(), dt.timestamp());
        }
    }
    (String::new(), 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_timestamp_handles_seconds_and_nanos() {
        assert_eq!(fmt_apple_ts(Some(0.0)), "");
        assert_eq!(fmt_apple_ts(Some(725_760_000.0)), "2024-01-01 00:00:00 UTC");
        assert_eq!(
            fmt_apple_iso(Some(725_760_000_000_000_000.0)),
            "2024-01-01T00:00:00+00:00"
        );
    }

    #[test]
    fn attributed_body_decodes_and_strips_placeholder() {
        let mut blob = Vec::new();
        blob.extend_from_slice(b"streamtyped\x00NSString\x01\x94\x84\x01+");
        let msg = "Szia \u{FFFC}világ!";
        blob.push(msg.len() as u8);
        blob.extend_from_slice(msg.as_bytes());
        assert_eq!(decode_attributed_body(&blob).as_deref(), Some("Szia világ!"));
    }

    #[test]
    fn rtf_decoder_strips_fonttbl_and_keeps_unicode() {
        let rtf = r#"{\rtf1\ansi{\fonttbl\f0 Helvetica;}{\*\expandedcolortbl;;}Hello\par \u225?rv\u237?zt\u369?r\u337?}"#;
        assert_eq!(rtf_to_text(rtf), "Hello\nárvíztűrő");
    }

    #[test]
    fn vcard_folding_respects_widths() {
        let folded = vcard_fold(&"A".repeat(160), 75, 74);
        let lines: Vec<&str> = folded.lines().collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].len(), 75);
        assert!(lines[1].starts_with(' '));
        assert_eq!(lines[1].len(), 75);
    }

    #[test]
    fn sanitize_csv_cell_guards_formulas_and_preserves_signed_numbers() {
        assert_eq!(sanitize_csv_cell("=HYPERLINK(\"x\")"), "'=HYPERLINK(\"x\")");
        assert_eq!(sanitize_csv_cell("+cmd|' /C calc'!A0"), "'+cmd|' /C calc'!A0");
        assert_eq!(sanitize_csv_cell("@SUM(1,2)"), "'@SUM(1,2)");
        assert_eq!(sanitize_csv_cell("-2+3"), "'-2+3");
        assert_eq!(sanitize_csv_cell("-12.345"), "-12.345");
        assert_eq!(sanitize_csv_cell("+42"), "+42");
        assert_eq!(sanitize_csv_cell("Normal text"), "Normal text");
    }
}
