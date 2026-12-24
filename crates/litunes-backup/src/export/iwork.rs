//! Pure-Rust Apple iWork (Pages, Numbers, Keynote) backup exporter.
//!
//! Extracts original `.pages` / `.numbers` / `.key` documents alongside their
//! embedded `preview.jpg` thumbnails, plist metadata (`Properties.plist`,
//! `BuildVersionHistory.plist`), and plain-text content decoded directly from
//! Snappy-framed `.iwa` Protobuf archives without requiring external tools.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde_json::json;
use unicode_normalization::UnicodeNormalization;
use zip::ZipArchive;

use crate::util::{ExportedFile, html_escape, write_binary, write_csv, write_json, write_text};

fn walk_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if let Ok(rd) = fs::read_dir(&dir) {
            for ent in rd.flatten() {
                let p = ent.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.is_file() {
                    out.push(p);
                }
            }
        }
    }
    out.sort();
    out
}

const MAX_SNAPPY_OUT_BYTES: usize = 32 * 1024 * 1024;
const MAX_IWA_ZIP_ENTRY_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Default)]
struct IworkParsed {
    document_uuid: String,
    format_version: String,
    iwork_version: String,
    template: String,
    preview_bytes: Option<Vec<u8>>,
    extracted_text: String,
}

fn read_varint(buf: &[u8], pos: &mut usize) -> Option<u64> {
    let mut val = 0u64;
    let mut shift = 0u32;
    while *pos < buf.len() && shift < 64 {
        let b = buf[*pos];
        *pos += 1;
        val |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Some(val);
        }
        shift += 7;
    }
    None
}

/// Decompress a raw Snappy block (as embedded inside Apple iWork `.iwa` chunks).
fn snappy_decompress(src: &[u8]) -> Option<Vec<u8>> {
    let mut i = 0usize;
    let ulen = read_varint(src, &mut i)? as usize;
    if ulen > MAX_SNAPPY_OUT_BYTES {
        return None;
    }
    let mut out = Vec::with_capacity(ulen.min(256 * 1024));
    while i < src.len() {
        let tag = src[i];
        i += 1;
        let kind = tag & 0x03;
        if kind == 0 {
            let n = (tag >> 2) as usize;
            let len = if n < 60 {
                n + 1
            } else {
                let extra = n - 59;
                if i + extra > src.len() {
                    return None;
                }
                let mut l = 0usize;
                for k in 0..extra {
                    l |= usize::from(src[i + k]) << (8 * k);
                }
                i += extra;
                l.checked_add(1)?
            };
            if i + len > src.len() || out.len().saturating_add(len) > MAX_SNAPPY_OUT_BYTES {
                return None;
            }
            out.extend_from_slice(&src[i..i + len]);
            i += len;
        } else {
            let (len, offset) = match kind {
                1 => {
                    if i >= src.len() {
                        return None;
                    }
                    let len = (((tag >> 2) & 7) as usize) + 4;
                    let offset = (usize::from(tag & 0xe0) << 3) | usize::from(src[i]);
                    i += 1;
                    (len, offset)
                }
                2 => {
                    if i + 2 > src.len() {
                        return None;
                    }
                    let len = ((tag >> 2) as usize) + 1;
                    let offset = usize::from(u16::from_le_bytes([src[i], src[i + 1]]));
                    i += 2;
                    (len, offset)
                }
                _ => {
                    if i + 4 > src.len() {
                        return None;
                    }
                    let len = ((tag >> 2) as usize) + 1;
                    let offset = u32::from_le_bytes([src[i], src[i + 1], src[i + 2], src[i + 3]])
                        as usize;
                    i += 4;
                    (len, offset)
                }
            };
            if offset == 0
                || offset > out.len()
                || out.len().saturating_add(len) > MAX_SNAPPY_OUT_BYTES
            {
                return None;
            }
            for _ in 0..len {
                let b = out[out.len() - offset];
                out.push(b);
            }
        }
    }
    Some(out)
}

enum PbVal<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
    Other,
}

fn parse_pb_fields(buf: &[u8]) -> Vec<(u64, PbVal<'_>)> {
    let mut pos = 0usize;
    let mut out = Vec::new();
    while pos < buf.len() {
        let Some(tag) = read_varint(buf, &mut pos) else {
            break;
        };
        let field_num = tag >> 3;
        let wire_type = tag & 0x07;
        match wire_type {
            0 => {
                let Some(v) = read_varint(buf, &mut pos) else {
                    break;
                };
                out.push((field_num, PbVal::Varint(v)));
            }
            1 => {
                if pos + 8 > buf.len() {
                    break;
                }
                pos += 8;
                out.push((field_num, PbVal::Other));
            }
            2 => {
                let Some(len) = read_varint(buf, &mut pos) else {
                    break;
                };
                let len = len as usize;
                if pos.checked_add(len).is_none_or(|end| end > buf.len()) {
                    break;
                }
                let slice = &buf[pos..pos + len];
                pos += len;
                out.push((field_num, PbVal::Bytes(slice)));
            }
            5 => {
                if pos + 4 > buf.len() {
                    break;
                }
                pos += 4;
                out.push((field_num, PbVal::Other));
            }
            _ => break,
        }
    }
    out
}

/// Decompress an Apple `.iwa` archive and return `(message_type, payload)` pairs.
fn decode_iwa_objects(raw: &[u8]) -> Vec<(u64, Vec<u8>)> {
    let mut pos = 0usize;
    let mut decompressed = Vec::new();
    while pos + 4 <= raw.len() {
        let ctype = raw[pos];
        let clen = usize::from(raw[pos + 1])
            | (usize::from(raw[pos + 2]) << 8)
            | (usize::from(raw[pos + 3]) << 16);
        pos += 4;
        if pos.checked_add(clen).is_none_or(|end| end > raw.len()) {
            break;
        }
        if ctype == 0 {
            if let Some(chunk) = snappy_decompress(&raw[pos..pos + clen]) {
                if decompressed.len().saturating_add(chunk.len()) > MAX_SNAPPY_OUT_BYTES {
                    break;
                }
                decompressed.extend_from_slice(&chunk);
            }
        }
        pos += clen;
    }

    let mut objs = Vec::new();
    let mut p = 0usize;
    while p < decompressed.len() {
        let Some(hlen) = read_varint(&decompressed, &mut p) else {
            break;
        };
        let hlen = hlen as usize;
        if p.checked_add(hlen)
            .is_none_or(|end| end > decompressed.len())
        {
            break;
        }
        let hdr_slice = &decompressed[p..p + hlen];
        p += hlen;

        // Collect (mtype, mlen) from TSP.ArchiveInfo.message_infos (field 2)
        let mut infos = Vec::new();
        for (fn_num, val) in parse_pb_fields(hdr_slice) {
            if fn_num == 2 {
                if let PbVal::Bytes(mi_bytes) = val {
                    let mut mtype = 0u64;
                    let mut mlen = 0usize;
                    for (mfn, mval) in parse_pb_fields(mi_bytes) {
                        if let PbVal::Varint(v) = mval {
                            if mfn == 1 {
                                mtype = v;
                            } else if mfn == 3 {
                                mlen = v as usize;
                            }
                        }
                    }
                    infos.push((mtype, mlen));
                }
            }
        }

        for (mtype, mlen) in infos {
            if p.checked_add(mlen)
                .is_none_or(|end| end > decompressed.len())
            {
                return objs;
            }
            objs.push((mtype, decompressed[p..p + mlen].to_vec()));
            p += mlen;
        }
    }
    objs
}

fn clean_iwork_text(raw: &str) -> String {
    raw.replace('\u{FFFC}', "")
        .replace('\u{FFFD}', "")
        .replace('\r', "\n")
        .trim()
        .to_string()
}

fn push_unique_text(out: &mut Vec<String>, seen: &mut HashSet<String>, raw: &str) {
    let cleaned = clean_iwork_text(raw);
    if cleaned.is_empty() || !cleaned.chars().any(|c| c.is_alphanumeric()) {
        return;
    }
    if seen.insert(cleaned.clone()) {
        out.push(cleaned);
    }
}

fn read_zip_entry_limited<R: Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
) -> Option<Vec<u8>> {
    let mut entry = archive.by_name(name).ok()?;
    if entry.size() > MAX_IWA_ZIP_ENTRY_BYTES {
        return None;
    }
    let mut buf = Vec::with_capacity(entry.size() as usize);
    entry.read_to_end(&mut buf).ok()?;
    Some(buf)
}

fn inspect_iwork_zip(path: &Path, ext: &str) -> Option<IworkParsed> {
    let file = File::open(path).ok()?;
    let mut archive = ZipArchive::new(file).ok()?;
    let mut parsed = IworkParsed::default();

    // 1. Metadata/DocumentIdentifier
    if let Some(bytes) = read_zip_entry_limited(&mut archive, "Metadata/DocumentIdentifier") {
        if let Ok(s) = std::str::from_utf8(&bytes) {
            parsed.document_uuid = s.trim().to_string();
        }
    }

    // 2. Metadata/Properties.plist
    if let Some(bytes) = read_zip_entry_limited(&mut archive, "Metadata/Properties.plist") {
        if let Ok(plist::Value::Dictionary(dict)) = plist::from_bytes::<plist::Value>(&bytes) {
            if let Some(s) = dict.get("fileFormatVersion").and_then(|v| v.as_string()) {
                parsed.format_version = s.to_string();
            }
            if parsed.document_uuid.is_empty() {
                if let Some(s) = dict.get("documentUUID").and_then(|v| v.as_string()) {
                    parsed.document_uuid = s.to_string();
                }
            }
        }
    }

    // 3. Metadata/BuildVersionHistory.plist
    if let Some(bytes) = read_zip_entry_limited(&mut archive, "Metadata/BuildVersionHistory.plist")
    {
        if let Ok(plist::Value::Array(arr)) = plist::from_bytes::<plist::Value>(&bytes) {
            for item in &arr {
                if let Some(s) = item.as_string() {
                    if let Some(tpl) = s.strip_prefix("Template:") {
                        parsed.template = tpl.trim().to_string();
                    } else if parsed.iwork_version.is_empty() {
                        parsed.iwork_version = s.trim().to_string();
                    }
                }
            }
            if parsed.iwork_version.is_empty() {
                if let Some(last) = arr.last().and_then(|v| v.as_string()) {
                    parsed.iwork_version = last.trim().to_string();
                }
            }
        }
    }

    // 4. Embedded preview image
    for candidate in ["preview.jpg", "preview-web.jpg", "preview-micro.jpg"] {
        if let Some(bytes) = read_zip_entry_limited(&mut archive, candidate) {
            if !bytes.is_empty() {
                parsed.preview_bytes = Some(bytes);
                break;
            }
        }
    }

    // 5. Text extraction from .iwa archives (skipping stylesheets & template slide masters)
    let mut iwa_names: Vec<String> = (0..archive.len())
        .filter_map(|i| archive.by_index(i).ok().map(|f| f.name().to_string()))
        .filter(|name| {
            name.ends_with(".iwa")
                && !name.contains("Stylesheet")
                && !name.contains("TemplateSlide")
                && !name.contains("Metadata")
                && !name.contains("AnnotationAuthor")
        })
        .collect();
    iwa_names.sort();

    let mut text_chunks = Vec::new();
    let mut seen = HashSet::new();
    for name in iwa_names {
        let Some(raw) = read_zip_entry_limited(&mut archive, &name) else {
            continue;
        };
        for (mtype, payload) in decode_iwa_objects(&raw) {
            match mtype {
                // TSWP.StorageArchive (Pages / Keynote / Numbers rich text storage)
                2001 => {
                    for (fn_num, val) in parse_pb_fields(&payload) {
                        if fn_num == 3 {
                            if let PbVal::Bytes(b) = val {
                                if let Ok(s) = std::str::from_utf8(b) {
                                    push_unique_text(&mut text_chunks, &mut seen, s);
                                }
                            }
                        }
                    }
                }
                // TN.SheetArchive (Numbers sheet title)
                2 if ext == "numbers" => {
                    for (fn_num, val) in parse_pb_fields(&payload) {
                        if fn_num == 1 {
                            if let PbVal::Bytes(b) = val {
                                if let Ok(s) = std::str::from_utf8(b) {
                                    push_unique_text(&mut text_chunks, &mut seen, s);
                                }
                            }
                        }
                    }
                }
                // TST.TableModelArchive (Numbers table title)
                6001 => {
                    for (fn_num, val) in parse_pb_fields(&payload) {
                        if fn_num == 8 {
                            if let PbVal::Bytes(b) = val {
                                if let Ok(s) = std::str::from_utf8(b) {
                                    push_unique_text(&mut text_chunks, &mut seen, s);
                                }
                            }
                        }
                    }
                }
                // TST.TableDataList (Numbers string table entries)
                6005 => {
                    for (fn_num, val) in parse_pb_fields(&payload) {
                        if fn_num == 3 {
                            if let PbVal::Bytes(entry_bytes) = val {
                                for (efn, eval) in parse_pb_fields(entry_bytes) {
                                    if efn == 3 {
                                        if let PbVal::Bytes(sbytes) = eval {
                                            if let Ok(s) = std::str::from_utf8(sbytes) {
                                                push_unique_text(&mut text_chunks, &mut seen, s);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    parsed.extracted_text = text_chunks.join("\n\n");
    Some(parsed)
}

fn detect_iwork_app(bucket: &str, ext: &str) -> &'static str {
    match ext {
        "pages" => "Pages",
        "numbers" => "Numbers",
        "key" => "Keynote",
        _ => {
            if bucket.contains("Pages") {
                "Pages"
            } else if bucket.contains("Numbers") {
                "Numbers"
            } else if bucket.contains("Keynote") {
                "Keynote"
            } else {
                "iWork"
            }
        }
    }
}

fn unique_safe_stem(used: &mut HashSet<String>, base: &str) -> String {
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect::<String>()
        .trim()
        .to_string();
    let stem = if cleaned.is_empty() {
        "document".to_string()
    } else {
        cleaned
    };
    if used.insert(stem.to_lowercase()) {
        return stem;
    }
    let mut idx = 2usize;
    loop {
        let candidate = format!("{stem}_{idx}");
        if used.insert(candidate.to_lowercase()) {
            return candidate;
        }
        idx += 1;
    }
}

pub fn export_iwork(
    extract_dir: &Path,
    out_dir: &Path,
) -> Result<(usize, Vec<String>, Vec<ExportedFile>)> {
    if !extract_dir.is_dir() {
        return Ok((0, vec![], vec![]));
    }
    let src_files = walk_files(extract_dir);
    if src_files.is_empty() {
        return Ok((0, vec![], vec![]));
    }
    fs::create_dir_all(out_dir)?;

    let mut records = Vec::new();
    let mut csv_rows = Vec::new();
    let mut written = Vec::new();
    let mut used_stems = HashSet::new();
    let mut md = String::from("# Apple iWork Documents (Pages / Numbers / Keynote)\n\n");
    let mut html_cards = String::new();

    for src in src_files {
        let rel = src.strip_prefix(extract_dir).unwrap_or(&src);
        let rel_posix = rel.to_string_lossy().replace('\\', "/");
        let source_bucket = rel
            .components()
            .next()
            .filter(|_| rel.components().count() > 1)
            .map(|c| c.as_os_str().to_string_lossy().to_string())
            .unwrap_or_else(|| "iWork".to_string());

        let dst = out_dir.join("files").join(rel);
        if let Some(p) = dst.parent() {
            fs::create_dir_all(p)?;
        }
        fs::copy(&src, &dst)?;
        let size = fs::metadata(&dst)?.len();

        let fname: String = src
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .nfc()
            .collect();
        let stem_raw: String = src
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&fname)
            .nfc()
            .collect();
        let ext = src
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        let app = detect_iwork_app(&source_bucket, &ext);
        let safe_stem = unique_safe_stem(&mut used_stems, &stem_raw);

        written.push(ExportedFile {
            path: dst.display().to_string(),
            format: if ext.is_empty() { None } else { Some(ext.clone()) },
            rows: None,
            bytes: size,
            sha256: None,
        });

        let parsed = if matches!(ext.as_str(), "pages" | "numbers" | "key") {
            inspect_iwork_zip(&src, &ext).unwrap_or_default()
        } else {
            IworkParsed::default()
        };

        let preview_rel = if let Some(ref jpg) = parsed.preview_bytes {
            let rel_path = format!("previews/{safe_stem}.jpg");
            let p = out_dir.join(&rel_path);
            written.push(write_binary(&p, jpg)?);
            rel_path
        } else {
            String::new()
        };

        let text_rel = if !parsed.extracted_text.is_empty() {
            let rel_path = format!("text/{safe_stem}.txt");
            let p = out_dir.join(&rel_path);
            written.push(write_text(&p, &parsed.extracted_text, Some("txt"), None)?);
            rel_path
        } else {
            String::new()
        };

        let file_rel = format!("files/{rel_posix}");

        csv_rows.push(vec![
            app.to_string(),
            source_bucket.clone(),
            fname.clone(),
            ext.clone(),
            size.to_string(),
            parsed.format_version.clone(),
            parsed.iwork_version.clone(),
            parsed.template.clone(),
            preview_rel.clone(),
            parsed.extracted_text.chars().count().to_string(),
        ]);

        records.push(json!({
            "app": app,
            "source": source_bucket,
            "title": stem_raw,
            "filename": fname,
            "relative_path": file_rel,
            "extension": ext,
            "size_bytes": size,
            "document_uuid": parsed.document_uuid,
            "format_version": parsed.format_version,
            "iwork_version": parsed.iwork_version,
            "template": parsed.template,
            "preview_image": preview_rel,
            "text_file": text_rel,
            "text": parsed.extracted_text,
        }));

        // Markdown entry
        md.push_str(&format!("## [{app}] {fname}\n\n"));
        md.push_str(&format!(
            "- **Source:** `{source_bucket}` | **Size:** `{size} B` | **File:** `{file_rel}`\n"
        ));
        if !parsed.format_version.is_empty() || !parsed.iwork_version.is_empty() {
            md.push_str(&format!(
                "- **Version:** `{}` (`{}`)\n",
                parsed.format_version, parsed.iwork_version
            ));
        }
        if !parsed.template.is_empty() {
            md.push_str(&format!("- **Template:** `{}`\n", parsed.template));
        }
        if !preview_rel.is_empty() {
            md.push_str(&format!("- **Preview:** `{preview_rel}`\n"));
        }
        if !parsed.extracted_text.is_empty() {
            md.push_str("\n```\n");
            md.push_str(&parsed.extracted_text);
            md.push_str("\n```\n");
        }
        md.push('\n');

        // HTML card
        let badge_color = match app {
            "Pages" => "#f59e0b",
            "Numbers" => "#22c55e",
            "Keynote" => "#3b82f6",
            _ => "#94a3b8",
        };
        let preview_html = if !preview_rel.is_empty() {
            format!(
                r#"<div class="thumb"><img src="{}" alt="{}"></div>"#,
                html_escape(&preview_rel),
                html_escape(&fname)
            )
        } else {
            r#"<div class="thumb empty">No preview</div>"#.to_string()
        };
        let excerpt: String = parsed.extracted_text.chars().take(600).collect();
        let text_block = if excerpt.is_empty() {
            String::new()
        } else {
            format!(r#"<pre class="excerpt">{}</pre>"#, html_escape(&excerpt))
        };
        let text_link = if !text_rel.is_empty() {
            format!(
                r#" · <a href="{}">Text (.txt)</a>"#,
                html_escape(&text_rel)
            )
        } else {
            String::new()
        };
        html_cards.push_str(&format!(
            r#"<article class="card">
  {preview_html}
  <div class="meta">
    <div class="top"><span class="badge" style="background:{badge_color}">{app}</span><span class="src">{}</span></div>
    <h2>{}</h2>
    <p class="info">{size} B · {} {}</p>
    <p class="links"><a href="{}">Original (.{})</a>{text_link}</p>
    {text_block}
  </div>
</article>
"#,
            html_escape(&source_bucket),
            html_escape(&fname),
            html_escape(&parsed.format_version),
            html_escape(&parsed.template),
            html_escape(&file_rel),
            html_escape(&ext),
        ));
    }

    written.push(write_csv(
        &out_dir.join("iwork.csv"),
        &[
            "app",
            "source",
            "filename",
            "extension",
            "size_bytes",
            "format_version",
            "iwork_version",
            "template",
            "preview_image",
            "text_chars",
        ],
        &csv_rows,
    )?);
    written.push(write_json(
        &out_dir.join("iwork.json"),
        &records,
        Some(records.len()),
    )?);
    written.push(write_text(
        &out_dir.join("iwork.md"),
        &md,
        Some("md"),
        Some(records.len()),
    )?);

    let html = format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>LiTunes — Apple iWork Export ({count} documents)</title>
<style>
  body {{ font-family: system-ui, -apple-system, sans-serif; background: #14181e; color: #eff0f1; margin: 0; padding: 24px; }}
  h1 {{ margin: 0 0 18px; font-size: 22px; }}
  .grid {{ display: grid; grid-template-columns: repeat(auto-fill, minmax(360px, 1fr)); gap: 18px; }}
  .card {{ background: #1e232a; border: 1px solid #31363b; border-radius: 10px; overflow: hidden; display: flex; flex-direction: column; }}
  .thumb {{ background: #0f1318; height: 220px; display: flex; align-items: center; justify-content: center; overflow: hidden; border-bottom: 1px solid #31363b; }}
  .thumb img {{ max-width: 100%; max-height: 100%; object-fit: contain; }}
  .thumb.empty {{ color: #6c7a89; font-size: 13px; }}
  .meta {{ padding: 14px; display: flex; flex-direction: column; gap: 6px; }}
  .top {{ display: flex; align-items: center; justify-content: space-between; font-size: 12px; }}
  .badge {{ color: #0b0e12; font-weight: 700; padding: 2px 8px; border-radius: 999px; }}
  .src {{ color: #95a5a6; }}
  h2 {{ margin: 4px 0 0; font-size: 16px; word-break: break-word; }}
  .info {{ margin: 0; color: #95a5a6; font-size: 12px; }}
  .links {{ margin: 2px 0 0; font-size: 13px; }}
  .links a {{ color: #3daee9; text-decoration: none; }}
  .links a:hover {{ text-decoration: underline; }}
  .excerpt {{ margin: 8px 0 0; padding: 10px; background: #14181e; border-radius: 6px; font-size: 12px; line-height: 1.45; white-space: pre-wrap; max-height: 180px; overflow: auto; color: #dce3ea; }}
</style>
</head>
<body>
<h1>Apple iWork Documents ({count})</h1>
<div class="grid">
{html_cards}
</div>
</body>
</html>
"#,
        count = records.len(),
    );
    written.push(write_text(
        &out_dir.join("iwork.html"),
        &html,
        Some("html"),
        Some(records.len()),
    )?);

    Ok((records.len(), vec![], written))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    fn encode_varint(mut v: u64, out: &mut Vec<u8>) {
        loop {
            let mut b = (v & 0x7f) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            out.push(b);
            if v == 0 {
                break;
            }
        }
    }

    fn snappy_literal_block(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        encode_varint(data.len() as u64, &mut out);
        assert!(data.len() <= 60);
        out.push(((data.len() as u8 - 1) << 2) | 0);
        out.extend_from_slice(data);
        out
    }

    #[test]
    fn snappy_decompresses_literal_and_copy() {
        // "ABCABCABC" -> literal "ABC" + copy-1 len=6 offset=3
        let mut compressed = Vec::new();
        encode_varint(9, &mut compressed);
        compressed.push((2 << 2) | 0); // literal len 3
        compressed.extend_from_slice(b"ABC");
        // copy-1: len = 6 -> (6-4)=2 -> bits 4..2 = 010, offset=3 -> byte 3
        compressed.push((2 << 2) | 1);
        compressed.push(3);
        assert_eq!(snappy_decompress(&compressed).as_deref(), Some(&b"ABCABCABC"[..]));
    }

    #[test]
    fn export_iwork_extracts_preview_metadata_and_text() {
        let tmp = std::env::temp_dir().join(format!("litunes_iwork_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let in_dir = tmp.join("extracted/Pages");
        let out_dir = tmp.join("exported");
        fs::create_dir_all(&in_dir).unwrap();

        // Build minimal TSWP.StorageArchive (mtype=2001, field 3 = UTF-8 text)
        let text = "Árvíztűrő tükörfúrógép";
        let mut payload = Vec::new();
        payload.push((3 << 3) | 2);
        encode_varint(text.len() as u64, &mut payload);
        payload.extend_from_slice(text.as_bytes());

        // MessageInfo: field 1 = 2001, field 3 = payload.len()
        let mut mi = Vec::new();
        mi.push(1 << 3);
        encode_varint(2001, &mut mi);
        mi.push(3 << 3);
        encode_varint(payload.len() as u64, &mut mi);

        // ArchiveInfo: field 2 = mi
        let mut hdr = Vec::new();
        hdr.push((2 << 3) | 2);
        encode_varint(mi.len() as u64, &mut hdr);
        hdr.extend_from_slice(&mi);

        let mut raw_stream = Vec::new();
        encode_varint(hdr.len() as u64, &mut raw_stream);
        raw_stream.extend_from_slice(&hdr);
        raw_stream.extend_from_slice(&payload);

        let snappy = snappy_literal_block(&raw_stream);
        let mut iwa = vec![
            0x00,
            (snappy.len() & 0xff) as u8,
            ((snappy.len() >> 8) & 0xff) as u8,
            ((snappy.len() >> 16) & 0xff) as u8,
        ];
        iwa.extend_from_slice(&snappy);

        let pages_path = in_dir.join("Teszt.pages");
        let f = File::create(&pages_path).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        let opts = SimpleFileOptions::default();
        zw.start_file("Index/Document.iwa", opts).unwrap();
        zw.write_all(&iwa).unwrap();
        zw.start_file("Metadata/DocumentIdentifier", opts).unwrap();
        zw.write_all(b"11111111-2222-3333-4444-555555555555").unwrap();
        zw.start_file("preview.jpg", opts).unwrap();
        zw.write_all(b"\xff\xd8\xff\xe0FAKEJPEG").unwrap();
        zw.finish().unwrap();

        let (count, warnings, files) = export_iwork(&tmp.join("extracted"), &out_dir).unwrap();
        assert_eq!(count, 1);
        assert!(warnings.is_empty());
        assert!(!files.is_empty());
        assert!(out_dir.join("previews/Teszt.jpg").is_file());
        assert_eq!(
            fs::read_to_string(out_dir.join("text/Teszt.txt")).unwrap(),
            text
        );
        let json_str = fs::read_to_string(out_dir.join("iwork.json")).unwrap();
        assert!(json_str.contains(text));
        assert!(json_str.contains("11111111-2222-3333-4444-555555555555"));
        assert!(out_dir.join("iwork.html").is_file());
        assert!(out_dir.join("iwork.md").is_file());
        assert!(out_dir.join("iwork.csv").is_file());

        let _ = fs::remove_dir_all(&tmp);
    }
}
