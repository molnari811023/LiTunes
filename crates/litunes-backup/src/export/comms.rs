//! Contacts, Messages (SMS/iMessage), Call History, and WhatsApp exporters.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use anyhow::Result;
use base64::Engine as _;
use serde_json::{Value, json};

use crate::util::{
    ExportedFile, decode_attributed_body, fmt_apple_ts, has_table, html_escape, image_extension,
    is_jpeg, open_ro, resolve_attachment_path, safe_filename, table_columns, vcard_fold,
    write_binary, write_csv, write_json, write_text,
};

pub fn export_contacts(
    db_path: &Path,
    out_dir: &Path,
) -> Result<(usize, Vec<String>, Vec<ExportedFile>)> {
    if !db_path.exists() {
        return Ok((0, vec![format!("missing: {}", db_path.display())], vec![]));
    }
    fs::create_dir_all(out_dir)?;
    let con = open_ro(db_path)?;

    let mut multis: HashMap<i64, (Vec<String>, Vec<String>)> = HashMap::new();
    if let Ok(mut stmt) =
        con.prepare("SELECT record_id, property, value FROM ABMultiValue WHERE value IS NOT NULL")
    {
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let rid: i64 = row.get(0).unwrap_or(0);
            let prop: i64 = row.get(1).unwrap_or(0);
            let val: String = row.get::<_, String>(2).unwrap_or_default().trim().to_string();
            if val.is_empty() {
                continue;
            }
            let entry = multis.entry(rid).or_default();
            if prop == 3 {
                entry.0.push(val);
            } else if prop == 4 {
                entry.1.push(val);
            }
        }
    }

    let mut persons = Vec::new();
    {
        let mut stmt = con.prepare(
            "SELECT ROWID, First, Middle, Last, Organization, JobTitle, Note FROM ABPerson ORDER BY ROWID",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            persons.push((
                r.get::<_, i64>(0).unwrap_or(0),
                r.get::<_, Option<String>>(1).ok().flatten().unwrap_or_default(),
                r.get::<_, Option<String>>(2).ok().flatten().unwrap_or_default(),
                r.get::<_, Option<String>>(3).ok().flatten().unwrap_or_default(),
                r.get::<_, Option<String>>(4).ok().flatten().unwrap_or_default(),
                r.get::<_, Option<String>>(5).ok().flatten().unwrap_or_default(),
                r.get::<_, Option<String>>(6).ok().flatten().unwrap_or_default(),
            ));
        }
    }
    drop(con);

    let images_db = db_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("AddressBookImages.sqlitedb");
    let mut full_images: HashMap<i64, Vec<u8>> = HashMap::new();
    let mut thumbnails: HashMap<i64, Vec<(i64, Vec<u8>)>> = HashMap::new();
    let mut warnings = Vec::new();

    if images_db.exists() {
        if let Ok(icon) = open_ro(&images_db) {
            if has_table(&icon, "ABFullSizeImage") {
                if let Ok(mut stmt) =
                    icon.prepare("SELECT record_id, data FROM ABFullSizeImage WHERE data IS NOT NULL")
                {
                    if let Ok(mut rows) = stmt.query([]) {
                        while let Ok(Some(r)) = rows.next() {
                            if let (Ok(rid), Ok(data)) = (r.get::<_, i64>(0), r.get::<_, Vec<u8>>(1)) {
                                full_images.insert(rid, data);
                            }
                        }
                    }
                }
            }
            if has_table(&icon, "ABThumbnailImage") {
                if let Ok(mut stmt) = icon.prepare(
                    "SELECT record_id, format, data FROM ABThumbnailImage WHERE data IS NOT NULL",
                ) {
                    if let Ok(mut rows) = stmt.query([]) {
                        while let Ok(Some(r)) = rows.next() {
                            if let (Ok(rid), Ok(fmt), Ok(data)) = (
                                r.get::<_, i64>(0),
                                r.get::<_, i64>(1),
                                r.get::<_, Vec<u8>>(2),
                            ) {
                                thumbnails.entry(rid).or_default().push((fmt, data));
                            }
                        }
                    }
                }
            }
        }
    } else if !persons.is_empty() {
        warnings.push("AddressBookImages.sqlitedb not extracted; contact photos are missing".into());
    }

    let mut vcf = String::new();
    let mut csv_rows = Vec::new();
    let mut photo_files = Vec::new();

    for (rid, first, middle, last, org, title, note) in &persons {
        let first = first.trim();
        let middle = middle.trim();
        let last = last.trim();
        let org = org.trim();
        let title = title.trim();
        let note = note.trim();
        let (phones, emails) = multis.get(rid).cloned().unwrap_or_default();

        let fn_parts: Vec<&str> = [first, middle, last]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect();
        let fn_name = if !fn_parts.is_empty() {
            fn_parts.join(" ")
        } else if !org.is_empty() {
            org.to_string()
        } else {
            "Unknown".to_string()
        };

        let mut photo_rel = String::new();
        let thumbs = thumbnails.get(rid);
        let photo_data = full_images.get(rid).map(|v| v.as_slice()).or_else(|| {
            thumbs.and_then(|t| t.iter().max_by_key(|(_, d)| d.len()).map(|(_, d)| d.as_slice()))
        });
        if let Some(pdata) = photo_data {
            let (ext, _) = image_extension(pdata);
            let photo_path = out_dir.join("photos").join(format!("{rid}{ext}"));
            photo_files.push(write_binary(&photo_path, pdata)?);
            photo_rel = format!("photos/{rid}{ext}");
        }

        let embed = thumbs
            .and_then(|t| t.iter().find(|(_, d)| is_jpeg(d)).map(|(_, d)| d.as_slice()))
            .or_else(|| {
                photo_data.filter(|d| is_jpeg(d) || d.starts_with(b"\x89PNG"))
            });

        vcf.push_str("BEGIN:VCARD\nVERSION:3.0\n");
        vcf.push_str(&format!("N:{last};{first};{middle};;\n"));
        vcf.push_str(&format!("FN:{fn_name}\n"));
        if !org.is_empty() {
            vcf.push_str(&format!("ORG:{org}\n"));
        }
        if !title.is_empty() {
            vcf.push_str(&format!("TITLE:{title}\n"));
        }
        for ph in &phones {
            vcf.push_str(&format!("TEL;TYPE=CELL:{ph}\n"));
        }
        for em in &emails {
            vcf.push_str(&format!("EMAIL;TYPE=INTERNET:{em}\n"));
        }
        if !note.is_empty() {
            vcf.push_str(&format!("NOTE:{}\n", note.replace('\n', " ")));
        }
        if !photo_rel.is_empty() {
            vcf.push_str(&format!("X-LITUNES-PHOTO:{photo_rel}\n"));
        }
        if let Some(emb) = embed {
            let encoded = base64::engine::general_purpose::STANDARD.encode(emb);
            vcf.push_str(&vcard_fold(&format!("PHOTO;ENCODING=b;TYPE=JPEG:{encoded}"), 75, 74));
            vcf.push('\n');
        }
        vcf.push_str("END:VCARD\n");

        csv_rows.push(vec![
            first.to_string(),
            middle.to_string(),
            last.to_string(),
            org.to_string(),
            phones.join("; "),
            emails.join("; "),
            note.to_string(),
            photo_rel,
        ]);
    }

    let mut files = vec![
        write_text(&out_dir.join("contacts.vcf"), &vcf, Some("vcf"), Some(persons.len()))?,
        write_csv(
            &out_dir.join("contacts.csv"),
            &[
                "First",
                "Middle",
                "Last",
                "Organization",
                "Phones",
                "Emails",
                "Note",
                "Photo",
            ],
            &csv_rows,
        )?,
    ];
    files.extend(photo_files);
    Ok((persons.len(), warnings, files))
}

#[derive(Clone)]
struct SmsAttachment {
    id: i64,
    filename: String,
    name: String,
    mime_type: String,
    uti: String,
    size: Option<i64>,
    is_outgoing: bool,
    transfer_state: Option<i64>,
}

pub fn export_messages(
    db_path: &Path,
    out_dir: &Path,
) -> Result<(usize, Vec<String>, Vec<ExportedFile>)> {
    if !db_path.exists() {
        return Ok((0, vec![format!("missing: {}", db_path.display())], vec![]));
    }
    fs::create_dir_all(out_dir)?;
    let con = open_ro(db_path)?;
    let msg_cols = table_columns(&con, "message");
    let chat_cols = table_columns(&con, "chat");

    let msg_col = |name: &str, alias: &str| {
        if msg_cols.contains(name) {
            format!("m.{name} AS {alias}")
        } else {
            format!("NULL AS {alias}")
        }
    };
    let display_expr = if chat_cols.contains("display_name") {
        "NULLIF(c.display_name, '')"
    } else {
        "NULL"
    };

    let sql = format!(
        "SELECT m.ROWID AS ROWID, {}, {}, {}, {}, {}, {}, {}, {}, {}, \
         COALESCE({display_expr}, c.chat_identifier, h.id, 'unknown') AS peer \
         FROM message m \
         LEFT JOIN chat_message_join cmj ON cmj.message_id = m.ROWID \
         LEFT JOIN chat c ON c.ROWID = cmj.chat_id \
         LEFT JOIN handle h ON h.ROWID = m.handle_id \
         GROUP BY m.ROWID \
         ORDER BY m.date ASC",
        msg_col("text", "text"),
        msg_col("attributedBody", "attributed_body"),
        msg_col("is_from_me", "is_from_me"),
        msg_col("service", "service"),
        msg_col("date", "date"),
        msg_col("is_read", "is_read"),
        msg_col("date_read", "date_read"),
        msg_col("subject", "subject"),
        msg_col("guid", "guid"),
    );

    let mut raw_msgs = Vec::new();
    {
        let mut stmt = con.prepare(&sql)?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            raw_msgs.push((
                r.get::<_, i64>(0).unwrap_or(0),
                r.get::<_, Option<String>>(1).ok().flatten(),
                r.get::<_, Option<Vec<u8>>>(2).ok().flatten(),
                r.get::<_, Option<i64>>(3).ok().flatten().unwrap_or(0),
                r.get::<_, Option<String>>(4).ok().flatten().unwrap_or_default(),
                r.get::<_, Option<f64>>(5).ok().flatten(),
                r.get::<_, Option<i64>>(6).ok().flatten(),
                r.get::<_, Option<f64>>(7).ok().flatten(),
                r.get::<_, Option<String>>(8).ok().flatten(),
                r.get::<_, Option<String>>(9).ok().flatten(),
                r.get::<_, Option<String>>(10)
                    .ok()
                    .flatten()
                    .unwrap_or_else(|| "unknown".into()),
            ));
        }
    }

    let mut att_by_msg: HashMap<i64, Vec<SmsAttachment>> = HashMap::new();
    if has_table(&con, "attachment") && has_table(&con, "message_attachment_join") {
        let att_cols = table_columns(&con, "attachment");
        let att_col = |name: &str| {
            if att_cols.contains(name) {
                format!("a.{name}")
            } else {
                format!("NULL AS {name}")
            }
        };
        let asql = format!(
            "SELECT maj.message_id, a.ROWID, {}, {}, {}, {}, {}, {}, {} \
             FROM message_attachment_join maj \
             JOIN attachment a ON a.ROWID = maj.attachment_id \
             ORDER BY maj.message_id, a.ROWID",
            att_col("filename"),
            att_col("transfer_name"),
            att_col("mime_type"),
            att_col("uti"),
            att_col("total_bytes"),
            att_col("is_outgoing"),
            att_col("transfer_state"),
        );
        if let Ok(mut stmt) = con.prepare(&asql) {
            if let Ok(mut rows) = stmt.query([]) {
                while let Ok(Some(r)) = rows.next() {
                    let mid: i64 = r.get(0).unwrap_or(0);
                    let aid: i64 = r.get(1).unwrap_or(0);
                    let raw_fn = r.get::<_, Option<String>>(2).ok().flatten().unwrap_or_default();
                    let tname = r.get::<_, Option<String>>(3).ok().flatten().unwrap_or_default();
                    let name = if !tname.is_empty() {
                        tname
                    } else if let Some(bn) = Path::new(&raw_fn).file_name().and_then(|s| s.to_str())
                    {
                        bn.to_string()
                    } else {
                        format!("attachment-{aid}")
                    };
                    att_by_msg.entry(mid).or_default().push(SmsAttachment {
                        id: aid,
                        filename: raw_fn,
                        name,
                        mime_type: r.get::<_, Option<String>>(4).ok().flatten().unwrap_or_default(),
                        uti: r.get::<_, Option<String>>(5).ok().flatten().unwrap_or_default(),
                        size: r.get::<_, Option<i64>>(6).ok().flatten().filter(|&v| v != 0),
                        is_outgoing: r.get::<_, Option<i64>>(7).ok().flatten().unwrap_or(0) != 0,
                        transfer_state: r.get::<_, Option<i64>>(8).ok().flatten(),
                    });
                }
            }
        }
    }
    drop(con);

    let db_parent = db_path.parent().unwrap_or_else(|| Path::new("."));
    let mut items = Vec::with_capacity(raw_msgs.len());
    let mut txt = String::new();
    let mut att_files = Vec::new();
    let mut att_csv = Vec::new();
    let mut msg_csv = Vec::new();
    let mut missing_attachments = 0usize;

    for (rowid, mut text, attr_body, is_from_me, service, date, is_read_raw, date_read_raw, subject, guid, peer) in
        raw_msgs
    {
        let ts = fmt_apple_ts(date);
        let date_read = fmt_apple_ts(date_read_raw);
        let is_read = is_read_raw.map(|v| v != 0);
        let mut text_source = "text";
        if text.is_none() {
            if let Some(blob) = attr_body.as_deref() {
                if let Some(decoded) = decode_attributed_body(blob) {
                    text = Some(decoded);
                    text_source = "attributedBody";
                }
            }
        }
        let direction = if is_from_me != 0 { "Me" } else { peer.as_str() };

        let mut att_json = Vec::new();
        let mut att_notes = Vec::new();
        for (idx, att) in att_by_msg
            .get(&rowid)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
            .iter()
            .enumerate()
        {
            let source = resolve_attachment_path(&att.filename, db_parent);
            let mut exported_path = String::new();
            let mut size = att.size;
            let missing = source.is_none();
            if let Some(src) = source {
                if let Ok(data) = fs::read(&src) {
                    let fname = format!("{}-{}-{}", rowid, idx + 1, safe_filename(&att.name, "attachment"));
                    let dest = out_dir.join("attachments").join(&fname);
                    att_files.push(write_binary(&dest, &data)?);
                    exported_path = format!("attachments/{fname}");
                    if size.is_none() {
                        size = Some(data.len() as i64);
                    }
                }
            } else {
                missing_attachments += 1;
            }
            att_notes.push(format!(
                "[melléklet: {}{}]",
                att.name,
                if missing { " (hiányzik)" } else { "" }
            ));
            att_csv.push(vec![
                rowid.to_string(),
                ts.clone(),
                direction.to_string(),
                att.name.clone(),
                if !att.mime_type.is_empty() {
                    att.mime_type.clone()
                } else {
                    att.uti.clone()
                },
                size.map(|v| v.to_string()).unwrap_or_default(),
                exported_path.clone(),
                missing.to_string(),
            ]);
            att_json.push(json!({
                "id": att.id,
                "filename": att.filename,
                "name": att.name,
                "mime_type": att.mime_type,
                "uti": att.uti,
                "size": size,
                "is_outgoing": att.is_outgoing,
                "transfer_state": att.transfer_state,
                "exported_path": exported_path,
                "missing": missing,
            }));
        }

        let att_note = att_notes.join(" ");
        let body = if let Some(ref t) = text {
            if att_note.is_empty() {
                t.clone()
            } else {
                format!("{t}  {att_note}")
            }
        } else if !att_note.is_empty() {
            att_note
        } else {
            "<non-text/attachment>".to_string()
        };

        let unread = if is_from_me == 0 && is_read == Some(false) {
            " [unread]"
        } else {
            ""
        };

        items.push(json!({
            "id": rowid,
            "timestamp": ts,
            "peer": peer,
            "is_from_me": is_from_me != 0,
            "service": service,
            "text": text,
            "text_source": text_source,
            "subject": subject,
            "guid": guid,
            "is_read": is_read,
            "date_read": date_read,
            "attachments": att_json,
        }));
        msg_csv.push(vec![
            rowid.to_string(),
            ts.clone(),
            direction.to_string(),
            service.clone(),
            is_read.map(|b| b.to_string()).unwrap_or_default(),
            date_read,
            body.clone(),
            att_json.len().to_string(),
        ]);
        txt.push_str(&format!("[{ts}] ({service}) {direction}: {body}{unread}\n"));
    }

    let mut files = vec![
        write_json(&out_dir.join("messages.json"), &items, Some(items.len()))?,
        write_text(&out_dir.join("messages.txt"), &txt, Some("txt"), Some(items.len()))?,
        write_csv(
            &out_dir.join("messages.csv"),
            &[
                "id",
                "timestamp",
                "direction",
                "service",
                "is_read",
                "date_read",
                "text",
                "attachments",
            ],
            &msg_csv,
        )?,
    ];
    let mut warnings = Vec::new();
    if !att_csv.is_empty() {
        files.push(write_csv(
            &out_dir.join("attachments.csv"),
            &[
                "message_id",
                "timestamp",
                "peer",
                "name",
                "mime_type",
                "size",
                "exported_path",
                "missing",
            ],
            &att_csv,
        )?);
    }
    if missing_attachments > 0 {
        warnings.push(format!(
            "{missing_attachments} attachment file(s) were not found in the extracted SMS tree"
        ));
    }
    match export_recovered_messages(db_path, out_dir) {
        Ok(rec_files) => files.extend(rec_files),
        Err(e) => warnings.push(format!("recovered messages scan skipped: {e:#}")),
    }
    files.extend(att_files);
    Ok((items.len(), warnings, files))
}

/// Scan `sms.db` for iOS 16+ "Recently Deleted" (`chat_recoverable_message_join`)
/// and orphaned messages (`message` rows not referenced in `chat_message_join`).
fn export_recovered_messages(db_path: &Path, out_dir: &Path) -> Result<Vec<ExportedFile>> {
    let con = open_ro(db_path)?;
    if !has_table(&con, "message") {
        return Ok(Vec::new());
    }
    let mcols = table_columns(&con, "message");
    let has_attr = mcols.contains("attributedBody");
    let attr_sel = if has_attr { "m.attributedBody" } else { "NULL" };
    let has_rec_table = has_table(&con, "chat_recoverable_message_join");
    let has_cmj = has_table(&con, "chat_message_join");
    let has_chat = has_table(&con, "chat");

    let mut recovered_json = Vec::new();
    let mut recovered_csv = Vec::new();
    let mut recovered_txt = String::new();
    let mut seen_ids = std::collections::HashSet::<i64>::new();

    if has_rec_table {
        let rcols = table_columns(&con, "chat_recoverable_message_join");
        let del_sel = if rcols.contains("delete_date") {
            "r.delete_date"
        } else {
            "NULL"
        };
        let chat_join = if has_chat {
            "LEFT JOIN chat c ON c.ROWID = r.chat_id"
        } else {
            ""
        };
        let chat_sel = if has_chat {
            "COALESCE(c.chat_identifier, h.id, '')"
        } else {
            "COALESCE(h.id, '')"
        };
        let sql = format!(
            "SELECT m.ROWID, m.text, {attr_sel}, COALESCE(m.is_from_me, 0),
                    COALESCE(m.service, ''), m.date, {del_sel}, {chat_sel}
             FROM chat_recoverable_message_join r
             JOIN message m ON m.ROWID = r.message_id
             LEFT JOIN handle h ON h.ROWID = m.handle_id
             {chat_join}
             ORDER BY m.date ASC, m.ROWID ASC"
        );
        if let Ok(mut stmt) = con.prepare(&sql)
            && let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<Vec<u8>>>(2)?,
                    r.get::<_, i64>(3).unwrap_or(0),
                    r.get::<_, String>(4).unwrap_or_default(),
                    r.get::<_, Option<f64>>(5).ok().flatten(),
                    r.get::<_, Option<f64>>(6).ok().flatten(),
                    r.get::<_, String>(7).unwrap_or_default(),
                ))
            })
        {
            for row in rows.flatten() {
                let (rowid, mut text, attr_body, is_from_me, service, date, del_date, peer) = row;
                seen_ids.insert(rowid);
                if text.is_none()
                    && let Some(blob) = attr_body.as_deref()
                {
                    text = decode_attributed_body(blob);
                }
                let body = text.unwrap_or_else(|| "<non-text/attachment>".to_string());
                let ts = fmt_apple_ts(date);
                let deleted_at = fmt_apple_ts(del_date);
                let direction = if is_from_me != 0 { "Me" } else { peer.as_str() };
                recovered_json.push(json!({
                    "id": rowid,
                    "source": "recently_deleted",
                    "timestamp": ts,
                    "deleted_at": deleted_at,
                    "peer": peer,
                    "is_from_me": is_from_me != 0,
                    "service": service,
                    "text": body,
                }));
                recovered_csv.push(vec![
                    rowid.to_string(),
                    "recently_deleted".to_string(),
                    ts.clone(),
                    deleted_at.clone(),
                    direction.to_string(),
                    service.clone(),
                    body.clone(),
                ]);
                recovered_txt.push_str(&format!(
                    "[{ts}] [DELETED {deleted_at}] ({service}) {direction}: {body}\n"
                ));
            }
        }
    }

    if has_cmj {
        let sql = format!(
            "SELECT m.ROWID, m.text, {attr_sel}, COALESCE(m.is_from_me, 0),
                    COALESCE(m.service, ''), m.date, COALESCE(h.id, '')
             FROM message m
             LEFT JOIN chat_message_join cmj ON cmj.message_id = m.ROWID
             LEFT JOIN handle h ON h.ROWID = m.handle_id
             WHERE cmj.message_id IS NULL
             ORDER BY m.date ASC, m.ROWID ASC"
        );
        if let Ok(mut stmt) = con.prepare(&sql)
            && let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<Vec<u8>>>(2)?,
                    r.get::<_, i64>(3).unwrap_or(0),
                    r.get::<_, String>(4).unwrap_or_default(),
                    r.get::<_, Option<f64>>(5).ok().flatten(),
                    r.get::<_, String>(6).unwrap_or_default(),
                ))
            })
        {
            for row in rows.flatten() {
                let (rowid, mut text, attr_body, is_from_me, service, date, peer) = row;
                if !seen_ids.insert(rowid) {
                    continue;
                }
                if text.is_none()
                    && let Some(blob) = attr_body.as_deref()
                {
                    text = decode_attributed_body(blob);
                }
                let Some(body) = text.filter(|t| !t.trim().is_empty()) else {
                    continue;
                };
                let ts = fmt_apple_ts(date);
                let direction = if is_from_me != 0 { "Me" } else { peer.as_str() };
                recovered_json.push(json!({
                    "id": rowid,
                    "source": "orphaned",
                    "timestamp": ts,
                    "deleted_at": "",
                    "peer": peer,
                    "is_from_me": is_from_me != 0,
                    "service": service,
                    "text": body,
                }));
                recovered_csv.push(vec![
                    rowid.to_string(),
                    "orphaned".to_string(),
                    ts.clone(),
                    String::new(),
                    direction.to_string(),
                    service.clone(),
                    body.clone(),
                ]);
                recovered_txt.push_str(&format!(
                    "[{ts}] [ORPHANED] ({service}) {direction}: {body}\n"
                ));
            }
        }
    }

    if recovered_json.is_empty() {
        return Ok(Vec::new());
    }

    let mut html = String::from(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <title>Recovered Messages (LiTunes)</title>\
         <style>body{font-family:system-ui,sans-serif;max-width:820px;margin:24px auto;padding:0 16px;background:#f7f7f9;color:#1d1d1f}\
         .msg{margin:10px 0;padding:10px 14px;border-radius:14px;max-width:78%;line-height:1.4}\
         .me{background:#007aff;color:#fff;margin-left:auto}\
         .them{background:#e5e5ea;color:#1d1d1f;margin-right:auto}\
         .meta{font-size:12px;opacity:.72;margin-bottom:4px}</style></head><body>\
         <h1>Recovered Messages</h1>",
    );
    for row in &recovered_csv {
        let source = &row[1];
        let ts = &row[2];
        let del = &row[3];
        let dir = &row[4];
        let svc = &row[5];
        let body = &row[6];
        let cls = if dir == "Me" { "msg me" } else { "msg them" };
        let del_tag = if del.is_empty() {
            String::new()
        } else {
            format!(" · deleted {del}")
        };
        html.push_str(&format!(
            "<div class=\"{cls}\"><div class=\"meta\">{} · {} ({}){}</div><div>{}</div></div>\n",
            html_escape(dir),
            html_escape(ts),
            html_escape(svc),
            html_escape(&format!(" · {source}{del_tag}")),
            html_escape(body).replace('\n', "<br>"),
        ));
    }
    html.push_str("</body></html>\n");

    Ok(vec![
        write_json(
            &out_dir.join("recovered_messages.json"),
            &recovered_json,
            Some(recovered_json.len()),
        )?,
        write_text(
            &out_dir.join("recovered_messages.txt"),
            &recovered_txt,
            Some("txt"),
            Some(recovered_json.len()),
        )?,
        write_text(
            &out_dir.join("recovered_messages.html"),
            &html,
            Some("html"),
            Some(recovered_json.len()),
        )?,
        write_csv(
            &out_dir.join("recovered_messages.csv"),
            &[
                "id",
                "source",
                "timestamp",
                "deleted_at",
                "direction",
                "service",
                "text",
            ],
            &recovered_csv,
        )?,
    ])
}

pub fn export_calls(
    db_path: &Path,
    out_dir: &Path,
) -> Result<(usize, Vec<String>, Vec<ExportedFile>)> {
    if !db_path.exists() {
        return Ok((0, vec![format!("missing: {}", db_path.display())], vec![]));
    }
    fs::create_dir_all(out_dir)?;
    let con = open_ro(db_path)?;
    let cols = table_columns(&con, "ZCALLRECORD");
    let addr_expr = if cols.contains("ZADDRESS") { "ZADDRESS" } else { "''" };
    let dur_expr = if cols.contains("ZDURATION") { "ZDURATION" } else { "0" };
    let date_expr = if cols.contains("ZDATE") { "ZDATE" } else { "0" };
    let ans_expr = if cols.contains("ZANSWERED") { "ZANSWERED" } else { "0" };
    let orig_expr = if cols.contains("ZORIGINATED") { "ZORIGINATED" } else { "0" };

    let sql = format!(
        "SELECT Z_PK, {addr_expr}, {date_expr}, {dur_expr}, {ans_expr}, {orig_expr} \
         FROM ZCALLRECORD ORDER BY {date_expr} DESC"
    );
    let mut items = Vec::new();
    let mut csv_rows = Vec::new();
    {
        let mut stmt = con.prepare(&sql)?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let pk: i64 = r.get(0).unwrap_or(0);
            let addr = r.get::<_, Option<String>>(1).ok().flatten().unwrap_or_default();
            let ts = fmt_apple_ts(r.get::<_, Option<f64>>(2).ok().flatten());
            let dur = r.get::<_, Option<f64>>(3).ok().flatten().unwrap_or(0.0);
            let ans = r.get::<_, Option<i64>>(4).ok().flatten().unwrap_or(0) != 0;
            let orig = r.get::<_, Option<i64>>(5).ok().flatten().unwrap_or(0) != 0;
            let direction = if orig { "Outgoing" } else { "Incoming" };
            items.push(json!({
                "id": pk,
                "timestamp": ts,
                "address": addr,
                "direction": direction,
                "answered": ans,
                "duration_sec": dur,
            }));
            csv_rows.push(vec![
                pk.to_string(),
                ts,
                addr,
                direction.to_string(),
                ans.to_string(),
                dur.to_string(),
            ]);
        }
    }

    let files = vec![
        write_csv(
            &out_dir.join("calls.csv"),
            &["ID", "Timestamp", "Address", "Direction", "Answered", "DurationSec"],
            &csv_rows,
        )?,
        write_json(&out_dir.join("calls.json"), &items, Some(items.len()))?,
    ];
    Ok((items.len(), vec![], files))
}

pub fn export_whatsapp(
    db_path: &Path,
    out_dir: &Path,
) -> Result<(usize, Vec<String>, Vec<ExportedFile>)> {
    if !db_path.exists() {
        return Ok((0, vec![format!("missing: {}", db_path.display())], vec![]));
    }
    fs::create_dir_all(out_dir)?;
    let con = open_ro(db_path)?;
    let mut warnings = Vec::new();

    let mut chats: HashMap<i64, (String, String)> = HashMap::new();
    let mut chat_rows = Vec::new();
    if has_table(&con, "ZWACHATSESSION") {
        let mut stmt = con.prepare(
            "SELECT Z_PK, ZCONTACTJID, ZPARTNERNAME, ZLASTMESSAGEDATE, ZARCHIVED, ZMESSAGECOUNTER \
             FROM ZWACHATSESSION ORDER BY ZLASTMESSAGEDATE DESC",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let pk: i64 = r.get(0).unwrap_or(0);
            let jid = r.get::<_, Option<String>>(1).ok().flatten().unwrap_or_default();
            let name = r.get::<_, Option<String>>(2).ok().flatten().unwrap_or_default();
            let last_dt = fmt_apple_ts(r.get::<_, Option<f64>>(3).ok().flatten());
            let archived = r.get::<_, Option<i64>>(4).ok().flatten().unwrap_or(0) != 0;
            let count = r.get::<_, Option<i64>>(5).ok().flatten().unwrap_or(0);
            chats.insert(pk, (jid.clone(), name.clone()));
            chat_rows.push(vec![
                pk.to_string(),
                jid,
                name,
                last_dt,
                archived.to_string(),
                count.to_string(),
            ]);
        }
    } else {
        warnings.push("ChatStorage.sqlite has no ZWACHATSESSION table".into());
    }

    let mut media_rows = Vec::new();
    let mut media_exported: HashMap<i64, String> = HashMap::new();
    let mut attachment_count = 0usize;
    if has_table(&con, "ZWAMEDIAITEM") {
        let cols = table_columns(&con, "ZWAMEDIAITEM");
        let path_expr = if cols.contains("ZMEDIALOCALPATH") { "ZMEDIALOCALPATH" } else { "''" };
        let url_expr = if cols.contains("ZMEDIAURL") { "ZMEDIAURL" } else { "''" };
        let mime_expr = if cols.contains("ZMIMETYPE") { "ZMIMETYPE" } else { "''" };
        let title_expr = if cols.contains("ZTITLE") { "ZTITLE" } else { "''" };
        let size_expr = if cols.contains("ZFILESIZE") { "ZFILESIZE" } else { "0" };

        let base_root = db_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .canonicalize()
            .unwrap_or_else(|_| db_path.parent().unwrap_or_else(|| Path::new(".")).to_path_buf());
        let attach_dir = out_dir.join("attachments");

        let sql = format!(
            "SELECT Z_PK, {path_expr}, {url_expr}, {mime_expr}, {title_expr}, {size_expr} \
             FROM ZWAMEDIAITEM ORDER BY Z_PK"
        );
        if let Ok(mut stmt) = con.prepare(&sql) {
            if let Ok(mut rows) = stmt.query([]) {
                while let Ok(Some(r)) = rows.next() {
                    let pk: i64 = r.get(0).unwrap_or(0);
                    let local_path = r.get::<_, Option<String>>(1).ok().flatten().unwrap_or_default().trim().to_string();
                    let url = r.get::<_, Option<String>>(2).ok().flatten().unwrap_or_default().trim().to_string();
                    let mime = r.get::<_, Option<String>>(3).ok().flatten().unwrap_or_default().trim().to_string();
                    let title = r.get::<_, Option<String>>(4).ok().flatten().unwrap_or_default().trim().to_string();
                    let size = r.get::<_, Option<i64>>(5).ok().flatten().unwrap_or(0);
                    if local_path.is_empty() && url.is_empty() && mime.is_empty() && title.is_empty() && size == 0 {
                        continue;
                    }
                    let mut exported_rel = String::new();
                    if !local_path.is_empty() {
                        let cand = base_root.join(local_path.trim_start_matches('/'));
                        if let Ok(canon) = cand.canonicalize() {
                            if canon.starts_with(&base_root) && canon.is_file() {
                                fs::create_dir_all(&attach_dir)?;
                                let fname = canon
                                    .file_name()
                                    .and_then(|s| s.to_str())
                                    .unwrap_or("media");
                                let safe_name = format!("{pk}_{fname}");
                                let dst = attach_dir.join(&safe_name);
                                if fs::copy(&canon, &dst).is_ok() {
                                    exported_rel = format!("attachments/{safe_name}");
                                    media_exported.insert(pk, exported_rel.clone());
                                    attachment_count += 1;
                                }
                            }
                        }
                    }
                    media_rows.push(vec![
                        pk.to_string(),
                        local_path,
                        exported_rel,
                        url,
                        mime,
                        size.to_string(),
                        title,
                    ]);
                }
            }
        }
    }

    let mut message_rows = Vec::new();
    let mut messages: Vec<Value> = Vec::new();
    if has_table(&con, "ZWAMESSAGE") {
        let cols = table_columns(&con, "ZWAMESSAGE");
        let media_expr = if cols.contains("ZMEDIAITEM") { "ZMEDIAITEM" } else { "NULL" };
        let text_expr = if cols.contains("ZTEXT") { "ZTEXT" } else { "''" };
        let sql = format!(
            "SELECT Z_PK, ZISFROMME, {text_expr}, ZMESSAGEDATE, ZFROMJID, ZTOJID, ZCHATSESSION, {media_expr} \
             FROM ZWAMESSAGE ORDER BY ZMESSAGEDATE"
        );
        let mut stmt = con.prepare(&sql)?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let pk: i64 = r.get(0).unwrap_or(0);
            let is_from_me = r.get::<_, Option<i64>>(1).ok().flatten().unwrap_or(0) != 0;
            let text = r.get::<_, Option<String>>(2).ok().flatten();
            let ts = fmt_apple_ts(r.get::<_, Option<f64>>(3).ok().flatten());
            let from_jid = r.get::<_, Option<String>>(4).ok().flatten();
            let to_jid = r.get::<_, Option<String>>(5).ok().flatten();
            let chat_id = r.get::<_, Option<i64>>(6).ok().flatten().unwrap_or(0);
            let media_item = r.get::<_, Option<i64>>(7).ok().flatten();

            let (jid, name) = chats.get(&chat_id).cloned().unwrap_or_default();
            let exported_file = media_item
                .and_then(|id| media_exported.get(&id).cloned())
                .unwrap_or_default();

            message_rows.push(vec![
                pk.to_string(),
                name.clone(),
                jid,
                ts.clone(),
                is_from_me.to_string(),
                text.clone().unwrap_or_default(),
                media_item.map(|v| v.to_string()).unwrap_or_default(),
                exported_file.clone(),
            ]);

            let mut obj = json!({
                "id": pk,
                "chat": name,
                "timestamp": ts,
                "is_from_me": is_from_me,
                "from_jid": from_jid,
                "to_jid": to_jid,
                "text": text,
                "media_item": media_item,
            });
            if !exported_file.is_empty() {
                if let Some(m) = obj.as_object_mut() {
                    m.insert("attachment".into(), Value::String(exported_file));
                }
            }
            messages.push(obj);
        }
    } else {
        warnings.push("ChatStorage.sqlite has no ZWAMESSAGE table".into());
    }

    if attachment_count > 0 {
        warnings.push(format!("copied {attachment_count} attachment(s) to attachments/"));
    }

    let files = vec![
        write_csv(
            &out_dir.join("chats.csv"),
            &["id", "jid", "name", "last_message_at", "archived", "message_count"],
            &chat_rows,
        )?,
        write_csv(
            &out_dir.join("messages.csv"),
            &[
                "id",
                "chat",
                "jid",
                "timestamp",
                "is_from_me",
                "text",
                "media_item",
                "attachment",
            ],
            &message_rows,
        )?,
        write_json(&out_dir.join("messages.json"), &messages, Some(messages.len()))?,
        write_csv(
            &out_dir.join("media.csv"),
            &["id", "local_path", "exported_file", "url", "mime_type", "size", "title"],
            &media_rows,
        )?,
    ];
    Ok((messages.len(), warnings, files))
}
