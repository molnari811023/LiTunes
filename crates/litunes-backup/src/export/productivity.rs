//! Notes, Voice Memos, Calendar, Journal, Books Annotations, and Preview Documents exporters.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;
use chrono::{DateTime, Duration, Utc};
use rusqlite::Connection;
use serde_json::{Value, json};

use crate::util::{
    ExportedFile, apple_datetime, decode_apple_note_zdata, fmt_apple_iso, fmt_apple_ts, has_table,
    html_escape, open_ro, pick, rtf_to_text, safe_filename, table_columns, table_records,
    value_as_f64, value_as_str, write_binary, write_csv, write_json, write_text,
};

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

fn collect_note_attachments(
    con: &Connection,
    db_path: &Path,
    out_dir: &Path,
) -> Result<(HashMap<i64, Vec<Value>>, Vec<ExportedFile>)> {
    let cols = table_columns(con, "ZICCLOUDSYNCINGOBJECT");
    for req in ["ZNOTE", "ZTYPEUTI", "ZMEDIA", "ZIDENTIFIER"] {
        if !cols.contains(req) {
            return Ok((HashMap::new(), Vec::new()));
        }
    }
    let mut stmt = con.prepare(
        "SELECT Z_PK, ZNOTE, ZIDENTIFIER, ZTYPEUTI, ZMEDIA \
         FROM ZICCLOUDSYNCINGOBJECT \
         WHERE ZNOTE IS NOT NULL AND ZTYPEUTI IS NOT NULL AND ZMEDIA IS NOT NULL \
         ORDER BY ZNOTE, Z_PK",
    )?;
    let mut rows = stmt.query([])?;
    let mut media_ids: HashMap<i64, String> = HashMap::new();
    let mut by_note: HashMap<i64, Vec<Value>> = HashMap::new();
    let mut files = Vec::new();
    let mut seen: HashSet<(i64, String)> = HashSet::new();
    let accounts_dir = db_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("Accounts");

    while let Some(row) = rows.next()? {
        let pk: i64 = row.get(0).unwrap_or(0);
        let note_id: i64 = row.get(1).unwrap_or(0);
        let ident = row.get::<_, Option<String>>(2).ok().flatten().unwrap_or_default();
        let uti = row.get::<_, Option<String>>(3).ok().flatten().unwrap_or_default();
        let media_pk: i64 = row.get(4).unwrap_or(0);

        let media_id = if let Some(mid) = media_ids.get(&media_pk) {
            mid.clone()
        } else {
            let fetched = con
                .query_row(
                    "SELECT ZIDENTIFIER FROM ZICCLOUDSYNCINGOBJECT WHERE Z_PK = ?1",
                    [media_pk],
                    |r| r.get::<_, Option<String>>(0),
                )
                .ok()
                .flatten()
                .unwrap_or_default();
            media_ids.insert(media_pk, fetched.clone());
            fetched
        };
        if media_id.is_empty() || !seen.insert((note_id, media_id.clone())) {
            continue;
        }

        if !accounts_dir.is_dir() {
            continue;
        }
        let mut candidates = Vec::new();
        if let Ok(rd) = fs::read_dir(&accounts_dir) {
            for ent in rd.flatten() {
                let mdir = ent.path().join("Media").join(&media_id);
                if mdir.is_dir() {
                    candidates.extend(walk_files(&mdir));
                }
            }
        }
        for src in candidates {
            let src_name = src
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("attachment");
            let safe = safe_filename(src_name, &format!("attachment-{pk}"));
            let idx = by_note.get(&note_id).map(|v| v.len()).unwrap_or(0) + 1;
            let dest = out_dir.join("attachments").join(format!("{note_id}-{idx}-{safe}"));
            let data = fs::read(&src)?;
            let meta = write_binary(&dest, &data)?;
            let rel = dest
                .strip_prefix(out_dir)
                .unwrap_or(&dest)
                .to_string_lossy()
                .replace('\\', "/");
            by_note.entry(note_id).or_default().push(json!({
                "identifier": ident,
                "uti": uti,
                "media_identifier": media_id,
                "filename": src_name,
                "path": dest.display().to_string(),
                "relative_path": rel,
                "bytes": meta.bytes,
            }));
            files.push(meta);
        }
    }
    Ok((by_note, files))
}

pub fn export_notes(
    db_path: &Path,
    out_dir: &Path,
) -> Result<(usize, Vec<String>, Vec<ExportedFile>)> {
    if !db_path.exists() {
        return Ok((0, vec![format!("missing: {}", db_path.display())], vec![]));
    }
    fs::create_dir_all(out_dir)?;
    let con = open_ro(db_path)?;
    let cols = table_columns(&con, "ZICCLOUDSYNCINGOBJECT");
    let snip_expr = if cols.contains("ZSNIPPET") { "o.ZSNIPPET" } else { "''" };
    let mod_expr = if cols.contains("ZMODIFICATIONDATE1") {
        "o.ZMODIFICATIONDATE1"
    } else {
        "0"
    };
    let has_nd = has_table(&con, "ZICNOTEDATA");
    let sql = if has_nd {
        format!(
            "SELECT o.Z_PK, o.ZTITLE1, {snip_expr}, {mod_expr}, nd.ZDATA \
             FROM ZICCLOUDSYNCINGOBJECT o \
             LEFT JOIN ZICNOTEDATA nd ON nd.ZNOTE = o.Z_PK \
             WHERE o.ZTITLE1 IS NOT NULL \
             ORDER BY {mod_expr} DESC"
        )
    } else {
        format!(
            "SELECT o.Z_PK, o.ZTITLE1, {snip_expr}, {mod_expr}, NULL \
             FROM ZICCLOUDSYNCINGOBJECT o \
             WHERE o.ZTITLE1 IS NOT NULL \
             ORDER BY {mod_expr} DESC"
        )
    };

    let mut raw_notes = Vec::new();
    {
        let mut stmt = con.prepare(&sql)?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            raw_notes.push((
                r.get::<_, i64>(0).unwrap_or(0),
                r.get::<_, Option<String>>(1).ok().flatten().unwrap_or_default(),
                r.get::<_, Option<String>>(2).ok().flatten().unwrap_or_default(),
                r.get::<_, Option<f64>>(3).ok().flatten(),
                r.get::<_, Option<Vec<u8>>>(4).ok().flatten(),
            ));
        }
    }
    let (att_by_note, att_files) = collect_note_attachments(&con, db_path, out_dir)?;
    drop(con);

    let mut items = Vec::with_capacity(raw_notes.len());
    let mut txt = String::new();
    for (pk, title, snippet, mod_dt, zdata) in raw_notes {
        let ts = fmt_apple_ts(mod_dt);
        let decoded = decode_apple_note_zdata(zdata.as_deref());
        let body = if !decoded.is_empty() { decoded } else { snippet.clone() };
        let atts = att_by_note.get(&pk).cloned().unwrap_or_default();
        items.push(json!({
            "id": pk,
            "modified": ts,
            "title": title,
            "body": body,
            "snippet": snippet,
            "attachments": atts,
        }));
        txt.push_str(&format!("=== {title} ({ts}) ===\n{body}\n\n"));
    }

    let mut files = vec![
        write_json(&out_dir.join("notes.json"), &items, Some(items.len()))?,
        write_text(&out_dir.join("notes.txt"), &txt, Some("txt"), Some(items.len()))?,
    ];
    files.extend(att_files);
    Ok((items.len(), vec![], files))
}

pub fn export_voicememos(
    db_path: &Path,
    out_dir: &Path,
) -> Result<(usize, Vec<String>, Vec<ExportedFile>)> {
    if !db_path.exists() {
        return Ok((0, vec![format!("missing: {}", db_path.display())], vec![]));
    }
    fs::create_dir_all(out_dir)?;
    let con = open_ro(db_path)?;
    if !has_table(&con, "ZCLOUDRECORDING") {
        return Ok((
            0,
            vec!["CloudRecordings.db has no ZCLOUDRECORDING table".into()],
            vec![],
        ));
    }
    let cols = table_columns(&con, "ZCLOUDRECORDING");
    let title_expr = ["ZENCRYPTEDTITLE", "ZCUSTOMLABELFORSORTING", "ZCUSTOMLABEL"]
        .into_iter()
        .find(|c| cols.contains(*c))
        .unwrap_or("NULL");
    let trashed_expr = if cols.contains("ZEVICTIONDATE") {
        "ZEVICTIONDATE"
    } else {
        "NULL"
    };

    let sql = format!(
        "SELECT Z_PK, ZPATH, ZDATE, ZDURATION, {title_expr}, {trashed_expr} \
         FROM ZCLOUDRECORDING ORDER BY ZDATE DESC"
    );
    let audio_dir = db_path.parent().unwrap_or_else(|| Path::new("."));
    let mut items = Vec::new();
    let mut csv_rows = Vec::new();
    let mut html_rows = Vec::new();
    let mut missing = 0usize;

    {
        let mut stmt = con.prepare(&sql)?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let pk: i64 = r.get(0).unwrap_or(0);
            let filename = r.get::<_, Option<String>>(1).ok().flatten().unwrap_or_default();
            let recorded = fmt_apple_ts(r.get::<_, Option<f64>>(2).ok().flatten());
            let duration = r.get::<_, Option<f64>>(3).ok().flatten().unwrap_or(0.0);
            let raw_title = r
                .get::<_, Option<String>>(4)
                .ok()
                .flatten()
                .unwrap_or_default()
                .trim()
                .to_string();
            let title = if !raw_title.is_empty() {
                raw_title
            } else if let Some(stem) = Path::new(&filename).file_stem().and_then(|s| s.to_str()) {
                if !stem.is_empty() {
                    stem.to_string()
                } else {
                    "(untitled)".into()
                }
            } else {
                "(untitled)".into()
            };
            let trashed = r.get::<_, Option<f64>>(5).ok().flatten().is_some();
            let present = !filename.is_empty() && audio_dir.join(&filename).is_file();
            if !present {
                missing += 1;
            }
            items.push(json!({
                "id": pk,
                "filename": filename,
                "recorded_at": recorded,
                "duration_sec": duration,
                "title": title,
                "trashed": trashed,
                "file_present": present,
            }));
            csv_rows.push(vec![
                pk.to_string(),
                filename.clone(),
                recorded.clone(),
                format!("{duration:.2}"),
                title.clone(),
                trashed.to_string(),
            ]);
            html_rows.push(format!(
                "<li><strong>{}</strong> - {} ({duration:.1}s) <code>{}</code></li>",
                html_escape(&title),
                html_escape(&recorded),
                html_escape(&filename)
            ));
        }
    }

    let files = vec![
        write_csv(
            &out_dir.join("recordings.csv"),
            &["id", "filename", "recorded_at", "duration_sec", "title", "trashed"],
            &csv_rows,
        )?,
        write_json(&out_dir.join("recordings.json"), &items, Some(items.len()))?,
        write_text(
            &out_dir.join("recordings.html"),
            &format!(
                "<!doctype html><meta charset='utf-8'><title>Voice Memos</title>\n\
                 <h1>Voice Memos ({})</h1>\n<ul>\n{}\n</ul>\n",
                items.len(),
                html_rows.join("\n")
            ),
            Some("html"),
            Some(items.len()),
        )?,
    ];
    let mut warnings = Vec::new();
    if missing > 0 {
        warnings.push(format!("{missing} recording(s) have no extracted audio file"));
    }
    Ok((items.len(), warnings, files))
}

fn ics_escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace(';', "\\;")
        .replace(',', "\\,")
        .replace("\r\n", "\\n")
        .replace('\n', "\\n")
}

fn ics_dt(dt: DateTime<Utc>) -> String {
    dt.format("%Y%m%dT%H%M%SZ").to_string()
}

fn ics_duration(seconds: i64) -> String {
    let sign = if seconds < 0 { "-" } else { "" };
    let total = seconds.unsigned_abs();
    let days = total / 86_400;
    let rem = total % 86_400;
    let hours = rem / 3600;
    let rem = rem % 3600;
    let mins = rem / 60;
    let secs = rem % 60;
    let mut out = format!("{sign}P");
    if days > 0 {
        out.push_str(&format!("{days}D"));
    }
    if hours > 0 || mins > 0 || secs > 0 || days == 0 {
        out.push('T');
        if hours > 0 {
            out.push_str(&format!("{hours}H"));
        }
        if mins > 0 {
            out.push_str(&format!("{mins}M"));
        }
        if secs > 0 {
            out.push_str(&format!("{secs}S"));
        }
        if hours == 0 && mins == 0 && secs == 0 {
            out.push_str("0S");
        }
    }
    out
}

fn rrule_freq(code: i64) -> Option<&'static str> {
    match code {
        1 => Some("DAILY"),
        2 => Some("WEEKLY"),
        3 => Some("MONTHLY"),
        4 => Some("YEARLY"),
        _ => None,
    }
}

fn alarm_action(code: i64) -> &'static str {
    match code {
        1 => "AUDIO",
        2 => "PROCEDURE",
        3 => "EMAIL",
        _ => "DISPLAY",
    }
}

fn partstat_str(code: i64) -> Option<&'static str> {
    match code {
        1 => Some("NEEDS-ACTION"),
        2 => Some("ACCEPTED"),
        3 => Some("DECLINED"),
        4 => Some("TENTATIVE"),
        5 => Some("DELEGATED"),
        6 => Some("COMPLETED"),
        7 => Some("IN-PROCESS"),
        _ => None,
    }
}

fn partrole_str(code: i64) -> Option<&'static str> {
    match code {
        1 => Some("REQ-PARTICIPANT"),
        2 => Some("OPT-PARTICIPANT"),
        3 => Some("CHAIR"),
        4 => Some("NON-PARTICIPANT"),
        _ => None,
    }
}

fn recurrence_specifier(specifier: &str) -> (Vec<String>, Vec<String>) {
    let mut byday = Vec::new();
    let mut bymonth = Vec::new();
    for token in specifier.split(';') {
        let Some((k, v)) = token.split_once('=') else {
            continue;
        };
        let key = k.trim().to_ascii_uppercase();
        for part in v.split(',') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            if key == "D" {
                let norm = part.trim_start_matches('+');
                let days = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"];
                if norm.len() >= 2 && days.contains(&&norm[norm.len() - 2..]) {
                    let prefix = &norm[..norm.len() - 2];
                    if prefix.is_empty()
                        || prefix
                            .trim_start_matches('-')
                            .chars()
                            .all(|c| c.is_ascii_digit())
                    {
                        byday.push(norm.to_string());
                    }
                }
            } else if key == "O" && part.chars().all(|c| c.is_ascii_digit()) {
                bymonth.push(part.to_string());
            }
        }
    }
    (byday, bymonth)
}

fn recurrence_to_rrule(
    frequency: i64,
    interval: i64,
    count: i64,
    end_date: Option<f64>,
    cached_end_date: Option<f64>,
    specifier: &str,
    all_day: bool,
) -> String {
    let Some(freq) = rrule_freq(frequency) else {
        return String::new();
    };
    let mut parts = vec![format!("FREQ={freq}")];
    if interval > 1 {
        parts.push(format!("INTERVAL={interval}"));
    }
    let until = apple_datetime(end_date).or_else(|| apple_datetime(cached_end_date));
    if count > 0 {
        parts.push(format!("COUNT={count}"));
    } else if let Some(u) = until {
        let formatted = if all_day {
            u.format("%Y%m%d").to_string()
        } else {
            ics_dt(u)
        };
        parts.push(format!("UNTIL={formatted}"));
    }
    let (byday, bymonth) = recurrence_specifier(specifier);
    if !byday.is_empty() {
        parts.push(format!("BYDAY={}", byday.join(",")));
    }
    if !bymonth.is_empty() {
        parts.push(format!("BYMONTH={}", bymonth.join(",")));
    }
    parts.join(";")
}

pub fn export_calendar(
    db_path: &Path,
    out_dir: &Path,
) -> Result<(usize, Vec<String>, Vec<ExportedFile>)> {
    if !db_path.exists() {
        return Ok((0, vec![format!("missing: {}", db_path.display())], vec![]));
    }
    fs::create_dir_all(out_dir)?;
    let mut warnings = Vec::new();
    let con = open_ro(db_path)?;

    let mut calendars: HashMap<i64, String> = HashMap::new();
    if let Ok(mut stmt) = con.prepare("SELECT ROWID, title FROM Calendar") {
        if let Ok(mut rows) = stmt.query([]) {
            while let Ok(Some(r)) = rows.next() {
                calendars.insert(
                    r.get(0).unwrap_or(0),
                    r.get::<_, Option<String>>(1).ok().flatten().unwrap_or_default(),
                );
            }
        }
    }

    let mut locations: HashMap<i64, (String, String)> = HashMap::new();
    if let Ok(mut stmt) = con.prepare("SELECT ROWID, title, address FROM Location") {
        if let Ok(mut rows) = stmt.query([]) {
            while let Ok(Some(r)) = rows.next() {
                locations.insert(
                    r.get(0).unwrap_or(0),
                    (
                        r.get::<_, Option<String>>(1).ok().flatten().unwrap_or_default(),
                        r.get::<_, Option<String>>(2).ok().flatten().unwrap_or_default(),
                    ),
                );
            }
        }
    }

    let cols = table_columns(&con, "CalendarItem");
    let desc_expr = if cols.contains("description") { "description" } else { "''" };
    let url_expr = if cols.contains("url") { "url" } else { "''" };
    let uuid_expr = if cols.contains("UUID") { "UUID" } else { "''" };
    let loc_expr = if cols.contains("location_id") { "location_id" } else { "0" };
    let conf_expr = if cols.contains("conference_url") { "conference_url" } else { "''" };

    let sql = format!(
        "SELECT ROWID, summary, start_date, end_date, all_day, calendar_id, \
         {uuid_expr}, {desc_expr}, {url_expr}, {loc_expr}, {conf_expr} \
         FROM CalendarItem \
         WHERE start_date IS NOT NULL AND summary IS NOT NULL AND summary <> '' \
         ORDER BY start_date"
    );

    let mut raw_events = Vec::new();
    {
        let mut stmt = con.prepare(&sql)?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            raw_events.push((
                r.get::<_, i64>(0).unwrap_or(0),
                r.get::<_, Option<String>>(1).ok().flatten().unwrap_or_default(),
                r.get::<_, Option<f64>>(2).ok().flatten(),
                r.get::<_, Option<f64>>(3).ok().flatten(),
                r.get::<_, Option<i64>>(4).ok().flatten().unwrap_or(0) != 0,
                r.get::<_, Option<i64>>(5).ok().flatten().unwrap_or(0),
                r.get::<_, Option<String>>(6).ok().flatten().unwrap_or_default(),
                r.get::<_, Option<String>>(7).ok().flatten().unwrap_or_default(),
                r.get::<_, Option<String>>(8).ok().flatten().unwrap_or_default(),
                r.get::<_, Option<i64>>(9).ok().flatten().unwrap_or(0),
                r.get::<_, Option<String>>(10).ok().flatten().unwrap_or_default(),
            ));
        }
    }

    // Recurrences
    let mut recurrences: HashMap<i64, Vec<BTreeMap<String, Value>>> = HashMap::new();
    for rec in table_records(&con, "Recurrence") {
        let oid = rec.get("owner_id").and_then(|v| v.as_i64()).unwrap_or(0);
        recurrences.entry(oid).or_default().push(rec);
    }

    // Alarms
    let mut alarms: HashMap<i64, Vec<BTreeMap<String, Value>>> = HashMap::new();
    for al in table_records(&con, "Alarm") {
        if al.get("disabled").and_then(|v| v.as_i64()).unwrap_or(0) != 0 {
            continue;
        }
        let oid = al
            .get("calendaritem_owner_id")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        alarms.entry(oid).or_default().push(al);
    }

    // Attachments
    let mut attachments: HashMap<i64, Vec<(String, String, Option<i64>, String, String, String)>> =
        HashMap::new();
    if has_table(&con, "Attachment") && has_table(&con, "AttachmentFile") {
        if let Ok(mut stmt) = con.prepare(
            "SELECT a.owner_id, f.filename, f.local_path, f.file_size, f.url, f.format, f.UUID \
             FROM Attachment a LEFT JOIN AttachmentFile f ON f.ROWID = a.file_id \
             ORDER BY a.owner_id, a.ROWID",
        ) {
            if let Ok(mut rows) = stmt.query([]) {
                while let Ok(Some(r)) = rows.next() {
                    let oid = r.get::<_, Option<i64>>(0).ok().flatten().unwrap_or(0);
                    attachments.entry(oid).or_default().push((
                        r.get::<_, Option<String>>(1).ok().flatten().unwrap_or_default(),
                        r.get::<_, Option<String>>(2).ok().flatten().unwrap_or_default(),
                        r.get::<_, Option<i64>>(3).ok().flatten(),
                        r.get::<_, Option<String>>(4).ok().flatten().unwrap_or_default(),
                        r.get::<_, Option<String>>(5).ok().flatten().unwrap_or_default(),
                        r.get::<_, Option<String>>(6).ok().flatten().unwrap_or_default(),
                    ));
                }
            }
        }
    }

    // Participants
    let mut participants: HashMap<i64, Vec<(String, String, bool, i64, i64, i64)>> = HashMap::new();
    if has_table(&con, "Participant") {
        if let Ok(mut stmt) = con.prepare(
            "SELECT owner_id, email, phone_number, is_self, status, role, type \
             FROM Participant ORDER BY owner_id, ROWID",
        ) {
            if let Ok(mut rows) = stmt.query([]) {
                while let Ok(Some(r)) = rows.next() {
                    let oid = r.get::<_, Option<i64>>(0).ok().flatten().unwrap_or(0);
                    participants.entry(oid).or_default().push((
                        r.get::<_, Option<String>>(1).ok().flatten().unwrap_or_default(),
                        r.get::<_, Option<String>>(2).ok().flatten().unwrap_or_default(),
                        r.get::<_, Option<i64>>(3).ok().flatten().unwrap_or(0) != 0,
                        r.get::<_, Option<i64>>(4).ok().flatten().unwrap_or(0),
                        r.get::<_, Option<i64>>(5).ok().flatten().unwrap_or(0),
                        r.get::<_, Option<i64>>(6).ok().flatten().unwrap_or(0),
                    ));
                }
            }
        }
    }

    // Exception dates
    let mut exdates_map: HashMap<i64, Vec<f64>> = HashMap::new();
    if has_table(&con, "ExceptionDate") {
        if let Ok(mut stmt) =
            con.prepare("SELECT owner_id, date FROM ExceptionDate ORDER BY owner_id, date")
        {
            if let Ok(mut rows) = stmt.query([]) {
                while let Ok(Some(r)) = rows.next() {
                    let oid = r.get::<_, Option<i64>>(0).ok().flatten().unwrap_or(0);
                    if let Ok(Some(d)) = r.get::<_, Option<f64>>(1) {
                        exdates_map.entry(oid).or_default().push(d);
                    }
                }
            }
        }
    }
    drop(con);

    let db_parent = db_path.parent().unwrap_or_else(|| Path::new("."));
    let now = ics_dt(Utc::now());
    let mut ics_lines = vec![
        "BEGIN:VCALENDAR".to_string(),
        "VERSION:2.0".to_string(),
        "PRODID:-//LiTunes//Calendar Export//EN".to_string(),
        "CALSCALE:GREGORIAN".to_string(),
    ];
    let mut items = Vec::new();
    let mut csv_rows = Vec::new();

    for (owner_id, title, start_raw, end_raw, all_day, cal_id, uuid_raw, desc, url, loc_id, conf_url)
        in raw_events
    {
        let Some(start) = apple_datetime(start_raw) else {
            continue;
        };
        let end = apple_datetime(end_raw);
        let (loc_t, loc_a) = locations.get(&loc_id).cloned().unwrap_or_default();
        let location = [loc_t.as_str(), loc_a.as_str()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        let uid = if !uuid_raw.is_empty() {
            uuid_raw
        } else {
            format!("litunes-event-{owner_id}")
        };
        let calendar = calendars.get(&cal_id).cloned().unwrap_or_default();

        let mut rrules = Vec::new();
        let mut rec_entries = Vec::new();
        for rec in recurrences.get(&owner_id).map(|v| v.as_slice()).unwrap_or(&[]) {
            let freq = rec.get("frequency").and_then(|v| v.as_i64()).unwrap_or(0);
            let interval = rec.get("interval").and_then(|v| v.as_i64()).unwrap_or(1);
            let count = rec.get("count").and_then(|v| v.as_i64()).unwrap_or(0);
            let ed = value_as_f64(rec.get("end_date"));
            let ced = value_as_f64(rec.get("cached_end_date"));
            let spec = value_as_str(rec.get("specifier"));
            let rrule = recurrence_to_rrule(freq, interval, count, ed, ced, &spec, all_day);
            if rrule.is_empty() {
                continue;
            }
            rrules.push(rrule.clone());
            rec_entries.push(json!({
                "frequency": rrule_freq(freq).unwrap_or(""),
                "interval": interval,
                "count": count,
                "until": fmt_apple_iso(ed),
                "specifier": spec,
                "rrule": rrule,
                "uuid": value_as_str(rec.get("UUID")),
            }));
        }

        let mut alarm_entries = Vec::new();
        let mut alarm_blocks = Vec::new();
        let mut alarm_csv_parts = Vec::new();
        for al in alarms.get(&owner_id).map(|v| v.as_slice()).unwrap_or(&[]) {
            let atype = al.get("type").and_then(|v| v.as_i64()).unwrap_or(0);
            let action = alarm_action(atype);
            let trig_dt = apple_datetime(value_as_f64(al.get("trigger_date")));
            let rel_sec = al.get("trigger_interval").and_then(|v| v.as_i64()).unwrap_or(0);
            let prox = al.get("proximity").and_then(|v| v.as_i64()).unwrap_or(0);
            let email = value_as_str(al.get("email_address"));
            let trig_str = trig_dt
                .map(ics_dt)
                .unwrap_or_else(|| ics_duration(rel_sec));

            alarm_blocks.push("BEGIN:VALARM".to_string());
            alarm_blocks.push(format!("ACTION:{action}"));
            if let Some(td) = trig_dt {
                alarm_blocks.push(format!("TRIGGER;VALUE=DATE-TIME:{}", ics_dt(td)));
            } else {
                alarm_blocks.push(format!("TRIGGER:{}", ics_duration(rel_sec)));
            }
            alarm_blocks.push(format!("DESCRIPTION:{}", ics_escape(&title)));
            if action == "EMAIL" {
                alarm_blocks.push(format!("SUMMARY:{}", ics_escape(&title)));
                if !email.is_empty() {
                    alarm_blocks.push(format!("ATTENDEE:mailto:{email}"));
                }
            }
            if prox != 0 {
                alarm_blocks.push(format!(
                    "X-APPLE-PROXIMITY:{}",
                    if prox == 1 { "ENTER" } else { "LEAVE" }
                ));
            }
            alarm_blocks.push("END:VALARM".to_string());

            alarm_csv_parts.push(format!("{action}:{trig_str}"));
            alarm_entries.push(json!({
                "action": action,
                "type": atype,
                "relative_seconds": rel_sec,
                "absolute": fmt_apple_iso(value_as_f64(al.get("trigger_date"))),
                "proximity": prox,
                "default": al.get("default_alarm").and_then(|v| v.as_i64()).unwrap_or(0) != 0,
                "disabled": al.get("disabled").and_then(|v| v.as_i64()).unwrap_or(0) != 0,
                "email": email,
                "trigger": trig_str,
            }));
        }

        let mut att_entries = Vec::new();
        let mut att_lines = Vec::new();
        let mut att_names = Vec::new();
        for (fname, lpath, mut fsize, aurl, afmt, auuid) in
            attachments.get(&owner_id).cloned().unwrap_or_default()
        {
            let mut exported_path = String::new();
            let mut missing = true;
            if !lpath.is_empty() {
                let src = db_parent.join(&lpath);
                if src.is_file() {
                    let dest = out_dir
                        .join("attachments")
                        .join(format!("{owner_id}-{}", safe_filename(&fname, "attachment")));
                    if let Ok(data) = fs::read(&src) {
                        let _ = write_binary(&dest, &data);
                        exported_path = format!(
                            "attachments/{owner_id}-{}",
                            safe_filename(&fname, "attachment")
                        );
                        missing = false;
                        if fsize.unwrap_or(0) == 0 {
                            fsize = Some(data.len() as i64);
                        }
                    }
                }
            }
            if missing {
                let label = if !fname.is_empty() { &fname } else { &lpath };
                warnings.push(format!("attachment not present in backup: {label}"));
            }
            let param_name = fname.replace('"', "");
            if !aurl.is_empty() {
                att_lines.push(format!("ATTACH;FILENAME=\"{param_name}\":{aurl}"));
            } else if !exported_path.is_empty() {
                att_lines.push(format!("ATTACH;FILENAME=\"{param_name}\":{exported_path}"));
            } else {
                att_lines.push(format!(
                    "X-LITUNES-ATTACHMENT;FILENAME=\"{param_name}\":missing"
                ));
            }
            att_names.push(fname.clone());
            att_entries.push(json!({
                "filename": fname,
                "local_path": lpath,
                "size": fsize,
                "url": aurl,
                "format": afmt,
                "uuid": auuid,
                "exported_path": exported_path,
                "missing": missing,
            }));
        }

        let mut attendee_entries = Vec::new();
        let mut attendee_lines = Vec::new();
        let mut attendee_csv = Vec::new();
        for (email, phone, is_self, status, role, ptype) in
            participants.get(&owner_id).cloned().unwrap_or_default()
        {
            if email.is_empty() && phone.is_empty() {
                continue;
            }
            let mut params = Vec::new();
            if !email.is_empty() {
                params.push(format!("CN={email}"));
            }
            if let Some(ps) = partstat_str(status) {
                params.push(format!("PARTSTAT={ps}"));
            }
            if let Some(pr) = partrole_str(role) {
                params.push(format!("ROLE={pr}"));
            }
            let target = if !email.is_empty() {
                format!("mailto:{email}")
            } else {
                format!("tel:{phone}")
            };
            if params.is_empty() {
                attendee_lines.push(format!("ATTENDEE:{target}"));
            } else {
                attendee_lines.push(format!("ATTENDEE;{}:{target}", params.join(";")));
            }
            attendee_csv.push(if !email.is_empty() {
                email.clone()
            } else {
                phone.clone()
            });
            attendee_entries.push(json!({
                "email": email,
                "phone": phone,
                "is_self": is_self,
                "status": status,
                "role": role,
                "type": ptype,
            }));
        }

        ics_lines.push("BEGIN:VEVENT".to_string());
        ics_lines.push(format!("UID:{uid}"));
        ics_lines.push(format!("DTSTAMP:{now}"));
        if all_day {
            ics_lines.push(format!("DTSTART;VALUE=DATE:{}", start.format("%Y%m%d")));
            let excl_end = end.unwrap_or(start) + Duration::days(1);
            ics_lines.push(format!("DTEND;VALUE=DATE:{}", excl_end.format("%Y%m%d")));
        } else {
            ics_lines.push(format!("DTSTART:{}", ics_dt(start)));
            if let Some(e) = end {
                ics_lines.push(format!("DTEND:{}", ics_dt(e)));
            }
        }
        ics_lines.push(format!("SUMMARY:{}", ics_escape(&title)));
        if !calendar.is_empty() {
            ics_lines.push(format!("CATEGORIES:{}", ics_escape(&calendar)));
        }
        if !location.is_empty() {
            ics_lines.push(format!("LOCATION:{}", ics_escape(&location)));
        }
        if !desc.is_empty() {
            ics_lines.push(format!("DESCRIPTION:{}", ics_escape(&desc)));
        }
        if !url.is_empty() {
            ics_lines.push(format!("URL:{}", ics_escape(&url)));
        }
        if !conf_url.is_empty() {
            ics_lines.push(format!("X-LITUNES-CONFERENCE-URL:{}", ics_escape(&conf_url)));
        }
        ics_lines.extend(attendee_lines);
        ics_lines.extend(att_lines);
        for rr in &rrules {
            ics_lines.push(format!("RRULE:{rr}"));
        }
        if let Some(exlist) = exdates_map.get(&owner_id) {
            let vals: Vec<String> = exlist
                .iter()
                .filter_map(|&d| apple_datetime(Some(d)))
                .map(|dt| {
                    if all_day {
                        dt.format("%Y%m%d").to_string()
                    } else {
                        ics_dt(dt)
                    }
                })
                .collect();
            if !vals.is_empty() {
                if all_day {
                    ics_lines.push(format!("EXDATE;VALUE=DATE:{}", vals.join(",")));
                } else {
                    ics_lines.push(format!("EXDATE:{}", vals.join(",")));
                }
            }
        }
        ics_lines.extend(alarm_blocks);
        ics_lines.push("END:VEVENT".to_string());

        let start_iso = fmt_apple_iso(start_raw);
        let end_iso = fmt_apple_iso(end_raw);
        items.push(json!({
            "id": owner_id,
            "start": start_iso,
            "end": end_iso,
            "all_day": all_day,
            "calendar": calendar,
            "summary": title,
            "location": location,
            "description": desc,
            "url": url,
            "conference_url": conf_url,
            "uuid": uid,
            "recurrence": rec_entries,
            "alarms": alarm_entries,
            "attachments": att_entries,
            "attendees": attendee_entries,
        }));
        csv_rows.push(vec![
            owner_id.to_string(),
            start_iso,
            end_iso,
            all_day.to_string(),
            calendar,
            title,
            location,
            url,
            desc,
            uid,
            rrules.join(";"),
            alarm_csv_parts.join(";"),
            att_names.join(";"),
            attendee_csv.join(";"),
            conf_url,
        ]);
    }
    ics_lines.push("END:VCALENDAR".to_string());

    let files = vec![
        write_text(
            &out_dir.join("calendar.ics"),
            &(ics_lines.join("\r\n") + "\r\n"),
            Some("ics"),
            Some(items.len()),
        )?,
        write_json(
            &out_dir.join("events.json"),
            &json!({
                "schema": "litunes.calendar.events",
                "count": items.len(),
                "events": items,
            }),
            Some(items.len()),
        )?,
        write_csv(
            &out_dir.join("events.csv"),
            &[
                "id",
                "start",
                "end",
                "all_day",
                "calendar",
                "summary",
                "location",
                "url",
                "description",
                "uuid",
                "recurrence",
                "alarms",
                "attachments",
                "attendees",
                "conference_url",
            ],
            &csv_rows,
        )?,
    ];
    Ok((items.len(), warnings, files))
}

fn parse_journal_metadata(raw: Option<&[u8]>) -> Value {
    let Some(bytes) = raw else {
        return Value::Object(Default::default());
    };
    let text = String::from_utf8_lossy(bytes);
    let Some(idx) = text.find('{') else {
        return Value::Object(Default::default());
    };
    serde_json::from_str(&text[idx..]).unwrap_or_else(|_| Value::Object(Default::default()))
}

fn extract_journal_locations(meta: &Value) -> Vec<Value> {
    fn visit(obj: &Value, found: &mut Vec<Value>) {
        match obj {
            Value::Object(map) => {
                let lat = map.get("lat").or_else(|| map.get("latitude"));
                let lon = map.get("lon").or_else(|| map.get("longitude"));
                let place = map
                    .get("placeName")
                    .or_else(|| map.get("place_name"))
                    .and_then(|v| v.as_str());
                let ptype = map
                    .get("typeOfPlace")
                    .or_else(|| map.get("type_of_place"))
                    .and_then(|v| v.as_str());
                if lat.is_some() || lon.is_some() || place.is_some() || ptype.is_some() {
                    let mut loc = serde_json::Map::new();
                    if let Some(v) = lat {
                        loc.insert("lat".into(), v.clone());
                    }
                    if let Some(v) = lon {
                        loc.insert("lon".into(), v.clone());
                    }
                    if let Some(p) = place {
                        if !p.is_empty() {
                            loc.insert("place_name".into(), Value::String(p.to_string()));
                        }
                    }
                    if let Some(pt) = ptype {
                        if !pt.is_empty() {
                            loc.insert("type_of_place".into(), Value::String(pt.to_string()));
                        }
                    }
                    let val = Value::Object(loc);
                    if !val.as_object().map(|m| m.is_empty()).unwrap_or(true)
                        && !found.contains(&val)
                    {
                        found.push(val);
                    }
                }
                for v in map.values() {
                    visit(v, found);
                }
            }
            Value::Array(arr) => {
                for item in arr {
                    visit(item, found);
                }
            }
            _ => {}
        }
    }
    let mut found = Vec::new();
    visit(meta, &mut found);
    found
}

fn extract_journal_reflection(meta: &Value) -> String {
    let Some(map) = meta.as_object() else {
        return String::new();
    };
    for key in ["prompt", "reflectionPrompt", "promptText", "reflection", "text"] {
        if let Some(val) = map.get(key).and_then(|v| v.as_str()) {
            let trimmed = val.trim();
            if trimmed.is_empty() {
                continue;
            }
            let decoded = if trimmed.starts_with("{\\rtf") {
                rtf_to_text(trimmed)
            } else {
                trimmed.to_string()
            };
            if !decoded.is_empty() {
                return decoded;
            }
        }
    }
    String::new()
}

pub fn export_journal(
    db_path: &Path,
    out_dir: &Path,
) -> Result<(usize, Vec<String>, Vec<ExportedFile>)> {
    if !db_path.exists() {
        return Ok((0, vec![format!("missing: {}", db_path.display())], vec![]));
    }
    fs::create_dir_all(out_dir)?;
    let con = open_ro(db_path)?;
    if !has_table(&con, "ZJOURNALENTRYMO") {
        return Ok((
            0,
            vec!["moments.sqlite has no ZJOURNALENTRYMO table".into()],
            vec![],
        ));
    }
    let cols = table_columns(&con, "ZJOURNALENTRYMO");
    let title_expr = if cols.contains("ZTITLE") { "ZTITLE" } else { "NULL" };
    let flag_expr = if cols.contains("ZFLAGGED") { "ZFLAGGED" } else { "0" };
    let draft_expr = if cols.contains("ZISDRAFT") { "ZISDRAFT" } else { "0" };
    let del_expr = if cols.contains("ZRECENTLYDELETED") {
        "ZRECENTLYDELETED"
    } else {
        "0"
    };

    let sql = format!(
        "SELECT Z_PK, {title_expr}, ZTEXT, ZENTRYDATE, {flag_expr}, {draft_expr}, {del_expr} \
         FROM ZJOURNALENTRYMO ORDER BY ZENTRYDATE"
    );
    let mut raw_entries = Vec::new();
    {
        let mut stmt = con.prepare(&sql)?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let title_str = match r.get_ref(1) {
                Ok(rusqlite::types::ValueRef::Text(b)) => String::from_utf8_lossy(b).into_owned(),
                Ok(rusqlite::types::ValueRef::Blob(b)) => String::from_utf8_lossy(b).into_owned(),
                _ => String::new(),
            };
            let text_str = match r.get_ref(2) {
                Ok(rusqlite::types::ValueRef::Text(b)) => String::from_utf8_lossy(b).into_owned(),
                Ok(rusqlite::types::ValueRef::Blob(b)) => String::from_utf8_lossy(b).into_owned(),
                _ => String::new(),
            };
            raw_entries.push((
                r.get::<_, i64>(0).unwrap_or(0),
                title_str,
                text_str,
                r.get::<_, Option<f64>>(3).ok().flatten(),
                r.get::<_, Option<i64>>(4).ok().flatten().unwrap_or(0) != 0,
                r.get::<_, Option<i64>>(5).ok().flatten().unwrap_or(0) != 0,
                r.get::<_, Option<i64>>(6).ok().flatten().unwrap_or(0) != 0,
            ));
        }
    }

    let mut file_att_by_asset: HashMap<i64, Vec<(String, String)>> = HashMap::new();
    if has_table(&con, "ZJOURNALENTRYASSETFILEATTACHMENTMO") {
        let fcols = table_columns(&con, "ZJOURNALENTRYASSETFILEATTACHMENTMO");
        let acol = if fcols.contains("ZASSET") { "ZASSET" } else { "NULL" };
        let pcol = if fcols.contains("ZFILEPATH") { "ZFILEPATH" } else { "NULL" };
        let ncol = if fcols.contains("ZNAME") { "ZNAME" } else { "NULL" };
        if let Ok(mut stmt) = con.prepare(&format!(
            "SELECT {acol}, {pcol}, {ncol} FROM ZJOURNALENTRYASSETFILEATTACHMENTMO"
        )) {
            if let Ok(mut rows) = stmt.query([]) {
                while let Ok(Some(r)) = rows.next() {
                    if let Ok(Some(apk)) = r.get::<_, Option<i64>>(0) {
                        file_att_by_asset.entry(apk).or_default().push((
                            r.get::<_, Option<String>>(1).ok().flatten().unwrap_or_default(),
                            r.get::<_, Option<String>>(2).ok().flatten().unwrap_or_default(),
                        ));
                    }
                }
            }
        }
    }

    let attachments_src = db_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("Attachments");
    let mut copied_by_rel: HashMap<String, String> = HashMap::new();
    let mut copied_by_name: HashMap<String, String> = HashMap::new();
    let mut attachment_count = 0usize;
    if attachments_src.is_dir() {
        for src in walk_files(&attachments_src) {
            let rel = src.strip_prefix(&attachments_src).unwrap_or(&src);
            let rel_posix = rel.to_string_lossy().replace('\\', "/");
            let dest = out_dir.join("attachments").join(rel);
            if let Some(p) = dest.parent() {
                fs::create_dir_all(p)?;
            }
            fs::copy(&src, &dest)?;
            let rel_out = format!("attachments/{rel_posix}");
            copied_by_rel.insert(rel_posix.clone(), rel_out.clone());
            copied_by_rel.insert(format!("Attachments/{rel_posix}"), rel_out.clone());
            copied_by_rel.insert(format!("Library/Attachments/{rel_posix}"), rel_out.clone());
            if let Some(name) = src.file_name().and_then(|s| s.to_str()) {
                copied_by_name.insert(name.to_string(), rel_out);
            }
            attachment_count += 1;
        }
    }

    let mut assets_by_entry: HashMap<i64, Vec<Value>> = HashMap::new();
    if has_table(&con, "ZJOURNALENTRYASSETMO") {
        let acols = table_columns(&con, "ZJOURNALENTRYASSETMO");
        let ecol = if acols.contains("ZENTRY") { "ZENTRY" } else { "NULL" };
        let tcol = if acols.contains("ZASSETTYPE") { "ZASSETTYPE" } else { "NULL" };
        let ccol = if acols.contains("ZCONTENTTYPE") { "ZCONTENTTYPE" } else { "NULL" };
        let mcol = if acols.contains("ZASSETMETADATA") { "ZASSETMETADATA" } else { "NULL" };
        let atcol = if acols.contains("ZTITLE") { "ZTITLE" } else { "NULL" };
        let fcol = if acols.contains("ZFILEATTACHMENT") { "ZFILEATTACHMENT" } else { "NULL" };
        let asql = format!(
            "SELECT Z_PK, {ecol}, {tcol}, {ccol}, {mcol}, {atcol}, {fcol} \
             FROM ZJOURNALENTRYASSETMO ORDER BY Z_PK"
        );
        if let Ok(mut stmt) = con.prepare(&asql) {
            if let Ok(mut rows) = stmt.query([]) {
                while let Ok(Some(ar)) = rows.next() {
                    let Ok(Some(epk)) = ar.get::<_, Option<i64>>(1) else {
                        continue;
                    };
                    let apk: i64 = ar.get(0).unwrap_or(0);
                    let atype = ar
                        .get::<_, Option<String>>(2)
                        .ok()
                        .flatten()
                        .unwrap_or_else(|| "unknown".into());
                    let ctype = ar.get::<_, Option<String>>(3).ok().flatten();
                    let meta_bytes = match ar.get_ref(4) {
                        Ok(rusqlite::types::ValueRef::Blob(b)) => Some(b.to_vec()),
                        Ok(rusqlite::types::ValueRef::Text(b)) => Some(b.to_vec()),
                        _ => None,
                    };
                    let meta = parse_journal_metadata(meta_bytes.as_deref());
                    let locations = extract_journal_locations(&meta);
                    let reflection = extract_journal_reflection(&meta);
                    let atitle_raw = ar.get::<_, Option<String>>(5).ok().flatten().unwrap_or_default();
                    let atitle = if atitle_raw.is_empty() {
                        String::new()
                    } else {
                        rtf_to_text(&atitle_raw)
                    };
                    let fatt = ar.get::<_, Option<String>>(6).ok().flatten();

                    let mut raw_files = file_att_by_asset.get(&apk).cloned().unwrap_or_default();
                    if let Some(fa) = fatt.filter(|s| !s.is_empty()) {
                        let nm = Path::new(&fa)
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("")
                            .to_string();
                        raw_files.push((fa, nm));
                    }

                    let mut asset_files = Vec::new();
                    for (raw_p, fname_raw) in raw_files {
                        let raw_p = raw_p.trim_start_matches('/').to_string();
                        let fname = if !fname_raw.is_empty() {
                            fname_raw
                        } else {
                            Path::new(&raw_p)
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("")
                                .to_string()
                        };
                        let resolved = copied_by_rel
                            .get(&raw_p)
                            .or_else(|| copied_by_name.get(&fname))
                            .cloned();
                        let mut fm = serde_json::Map::new();
                        if !fname.is_empty() {
                            fm.insert("name".into(), Value::String(fname));
                        }
                        if !raw_p.is_empty() {
                            fm.insert("source_path".into(), Value::String(raw_p));
                        }
                        if let Some(res) = resolved {
                            fm.insert("exported_path".into(), Value::String(res));
                        }
                        if !fm.is_empty() {
                            asset_files.push(Value::Object(fm));
                        }
                    }

                    let mut obj = serde_json::Map::new();
                    obj.insert("id".into(), Value::from(apk));
                    obj.insert("type".into(), Value::String(atype));
                    if let Some(ct) = ctype.filter(|s| !s.is_empty()) {
                        obj.insert("content_type".into(), Value::String(ct));
                    }
                    if !atitle.is_empty() {
                        obj.insert("title".into(), Value::String(atitle));
                    }
                    if !locations.is_empty() {
                        obj.insert("locations".into(), Value::Array(locations));
                    }
                    if !reflection.is_empty() {
                        obj.insert("reflection".into(), Value::String(reflection));
                    }
                    if !asset_files.is_empty() {
                        obj.insert("files".into(), Value::Array(asset_files));
                    }
                    if !meta.as_object().map(|m| m.is_empty()).unwrap_or(true) {
                        obj.insert("metadata".into(), meta);
                    }
                    assets_by_entry.entry(epk).or_default().push(Value::Object(obj));
                }
            }
        }
    }
    drop(con);

    let mut items = Vec::new();
    let mut md_lines = vec!["# Apple Journal export".to_string(), String::new()];
    for (pk, raw_title, raw_text, entry_date, flagged, draft, deleted) in raw_entries {
        let decoded_title = rtf_to_text(&raw_title);
        let title = if decoded_title.is_empty() {
            "(untitled)".to_string()
        } else {
            decoded_title
        };
        let body = rtf_to_text(&raw_text);
        let when = fmt_apple_ts(entry_date);
        let entry_assets = assets_by_entry.get(&pk).cloned().unwrap_or_default();

        let mut item = json!({
            "id": pk,
            "date": when,
            "title": title,
            "text": body,
            "flagged": flagged,
            "draft": draft,
            "deleted": deleted,
        });
        if !entry_assets.is_empty() {
            if let Some(m) = item.as_object_mut() {
                m.insert("assets".into(), Value::Array(entry_assets.clone()));
            }
        }
        items.push(item);

        md_lines.push(format!("## {title}"));
        md_lines.push(String::new());
        md_lines.push(format!("*{when}*"));
        md_lines.push(String::new());
        if !body.is_empty() {
            md_lines.push(body);
            md_lines.push(String::new());
        }
        for asset in &entry_assets {
            if let Some(refl) = asset.get("reflection").and_then(|v| v.as_str()) {
                md_lines.push(format!("> **Reflection:** {refl}"));
                md_lines.push(String::new());
            }
            if let Some(locs) = asset.get("locations").and_then(|v| v.as_array()) {
                for loc in locs {
                    let mut parts = Vec::new();
                    if let Some(pn) = loc.get("place_name").and_then(|v| v.as_str()) {
                        parts.push(pn.to_string());
                    }
                    if let Some(pt) = loc.get("type_of_place").and_then(|v| v.as_str()) {
                        parts.push(format!("({pt})"));
                    }
                    if let (Some(la), Some(lo)) = (loc.get("lat"), loc.get("lon")) {
                        parts.push(format!("[{la}, {lo}]"));
                    }
                    if !parts.is_empty() {
                        md_lines.push(format!("- Location: {}", parts.join(" ")));
                    }
                }
            }
            if let Some(files) = asset.get("files").and_then(|v| v.as_array()) {
                for f in files {
                    let rel_p = f
                        .get("exported_path")
                        .or_else(|| f.get("source_path"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    if rel_p.is_empty() {
                        continue;
                    }
                    let fname = f
                        .get("name")
                        .and_then(|v| v.as_str())
                        .or_else(|| Path::new(rel_p).file_name().and_then(|s| s.to_str()))
                        .unwrap_or("attachment");
                    let ext = Path::new(rel_p)
                        .extension()
                        .and_then(|e| e.to_str())
                        .map(|s| s.to_ascii_lowercase())
                        .unwrap_or_default();
                    if matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "heic" | "webp" | "gif") {
                        md_lines.push(format!("![{fname}]({rel_p})"));
                    } else {
                        md_lines.push(format!("- Attachment: [{fname}]({rel_p})"));
                    }
                }
            }
        }
        if !entry_assets.is_empty() {
            md_lines.push(String::new());
        }
        md_lines.push("---".to_string());
        md_lines.push(String::new());
    }

    let files = vec![
        write_json(&out_dir.join("journal.json"), &items, Some(items.len()))?,
        write_text(
            &out_dir.join("journal.md"),
            &md_lines.join("\n"),
            Some("md"),
            Some(items.len()),
        )?,
    ];
    let mut warnings = Vec::new();
    if attachment_count > 0 {
        warnings.push(format!("copied {attachment_count} attachment(s) to attachments/"));
    }
    Ok((items.len(), warnings, files))
}

pub fn export_books_annotations(
    extract_dir: &Path,
    out_dir: &Path,
) -> Result<(usize, Vec<String>, Vec<ExportedFile>)> {
    if !extract_dir.exists() {
        return Ok((0, vec![format!("missing: {}", extract_dir.display())], vec![]));
    }
    let mut ann_dbs = Vec::new();
    let mut lib_dbs = Vec::new();
    if let Ok(rd) = fs::read_dir(extract_dir) {
        for ent in rd.flatten() {
            let p = ent.path();
            if p.extension().and_then(|e| e.to_str()) != Some("sqlite") {
                continue;
            }
            let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if name.starts_with("AEAnnotation") {
                ann_dbs.push(p);
            } else if name.starts_with("BKLibrary") {
                lib_dbs.push(p);
            }
        }
    }
    ann_dbs.sort();
    lib_dbs.sort();
    if ann_dbs.is_empty() {
        return Ok((0, vec!["no AEAnnotation*.sqlite extracted".into()], vec![]));
    }

    let mut assets: HashMap<String, (String, String)> = HashMap::new();
    let mut library_csv = Vec::new();
    for db in &lib_dbs {
        if let Ok(con) = open_ro(db) {
            for rec in table_records(&con, "ZBKLIBRARYASSET") {
                let asset_id = value_as_str(pick(&rec, &["ZASSETID", "ZASSETID1"]));
                let title = value_as_str(pick(&rec, &["ZTITLE", "ZTITLE1"]));
                let author = value_as_str(pick(&rec, &["ZAUTHOR", "ZAUTHOR1"]));
                if !asset_id.is_empty() {
                    assets.insert(asset_id.clone(), (title.clone(), author.clone()));
                }
                library_csv.push(vec![
                    title,
                    author,
                    value_as_str(rec.get("ZREADINGPROGRESS")),
                    value_as_str(rec.get("ZCONTENTTYPE")),
                    value_as_str(rec.get("ZPATH")),
                    asset_id,
                ]);
            }
        }
    }

    fs::create_dir_all(out_dir)?;
    let mut items = Vec::new();
    let mut csv_rows = Vec::new();
    let mut warnings = Vec::new();

    for db in &ann_dbs {
        let con = open_ro(db)?;
        if !has_table(&con, "ZAEANNOTATION") {
            let nm = db.file_name().and_then(|s| s.to_str()).unwrap_or("db");
            warnings.push(format!("{nm}: no ZAEANNOTATION table"));
            continue;
        }
        for rec in table_records(&con, "ZAEANNOTATION") {
            let asset_id = value_as_str(rec.get("ZANNOTATIONASSETID"));
            let selected = value_as_str(rec.get("ZANNOTATIONSELECTEDTEXT")).trim().to_string();
            let note = value_as_str(rec.get("ZANNOTATIONNOTE")).trim().to_string();
            let kind = if !selected.is_empty() {
                "highlight"
            } else if !note.is_empty() {
                "note"
            } else {
                "bookmark"
            };
            let (title, author) = assets.get(&asset_id).cloned().unwrap_or_default();
            let created_at = fmt_apple_iso(value_as_f64(rec.get("ZANNOTATIONCREATIONDATE")));
            let modified_at = fmt_apple_iso(value_as_f64(rec.get("ZANNOTATIONMODIFICATIONDATE")));
            let style = value_as_str(rec.get("ZANNOTATIONSTYLE"));
            let location = value_as_str(rec.get("ZANNOTATIONLOCATION"));
            let uuid = value_as_str(rec.get("ZANNOTATIONUUID"));

            csv_rows.push(vec![
                kind.to_string(),
                title.clone(),
                author.clone(),
                selected.clone(),
                note.clone(),
                style.clone(),
                created_at.clone(),
                modified_at.clone(),
                location.clone(),
                asset_id.clone(),
                uuid.clone(),
            ]);
            items.push(json!({
                "kind": kind,
                "book_title": title,
                "book_author": author,
                "selected_text": selected,
                "note": note,
                "representative_text": rec.get("ZANNOTATIONREPRESENTATIVETEXT"),
                "style": rec.get("ZANNOTATIONSTYLE"),
                "created_at": created_at,
                "modified_at": modified_at,
                "location": location,
                "asset_id": asset_id,
                "uuid": uuid,
            }));
        }
    }

    let mut by_book: BTreeMap<(String, String), Vec<&Value>> = BTreeMap::new();
    for item in &items {
        let bt = item
            .get("book_title")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("(ismeretlen könyv)")
            .to_string();
        let ba = item
            .get("book_author")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        by_book.entry((bt, ba)).or_default().push(item);
    }

    let mut md = vec!["# Apple Books kiemelések".to_string(), String::new()];
    for ((title, author), entries) in by_book {
        md.push(format!("## {title}"));
        if !author.is_empty() {
            md.push(format!("*{author}*"));
        }
        md.push(String::new());
        for entry in entries {
            let sel = entry.get("selected_text").and_then(|v| v.as_str()).unwrap_or("");
            let nt = entry.get("note").and_then(|v| v.as_str()).unwrap_or("");
            if !sel.is_empty() {
                md.push(format!("> {sel}"));
                md.push(String::new());
            }
            if !nt.is_empty() {
                md.push(format!("**Jegyzet:** {nt}"));
                md.push(String::new());
            }
            if sel.is_empty() && nt.is_empty() {
                md.push("_(könyvjelző)_".to_string());
                md.push(String::new());
            }
            let created = entry.get("created_at").and_then(|v| v.as_str()).unwrap_or("");
            let mut meta = format!("_{created}_");
            if let Some(st) = entry.get("style").filter(|v| !v.is_null()) {
                let s = value_as_str(Some(st));
                if !s.is_empty() {
                    meta.push_str(&format!(" · style={s}"));
                }
            }
            if let Some(loc) = entry.get("location").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                meta.push_str(&format!(" · `{loc}`"));
            }
            md.push(meta);
            md.push(String::new());
        }
    }

    let mut files = vec![
        write_json(
            &out_dir.join("annotations.json"),
            &json!({
                "schema": "litunes.books.annotations",
                "count": items.len(),
                "annotations": items,
            }),
            Some(items.len()),
        )?,
        write_csv(
            &out_dir.join("highlights.csv"),
            &[
                "kind",
                "book_title",
                "book_author",
                "selected_text",
                "note",
                "style",
                "created_at",
                "modified_at",
                "location",
                "asset_id",
                "uuid",
            ],
            &csv_rows,
        )?,
        write_text(
            &out_dir.join("highlights.md"),
            &(md.join("\n").trim_end().to_string() + "\n"),
            Some("md"),
            Some(items.len()),
        )?,
    ];
    if !library_csv.is_empty() {
        files.push(write_csv(
            &out_dir.join("library.csv"),
            &["title", "author", "reading_progress", "content_type", "path", "asset_id"],
            &library_csv,
        )?);
    }
    if lib_dbs.is_empty() {
        warnings.push("BKLibrary-*.sqlite not extracted; book titles/authors are empty".into());
    }
    Ok((items.len(), warnings, files))
}

pub fn export_preview_documents(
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

    for src in src_files {
        let rel = src.strip_prefix(extract_dir).unwrap_or(&src);
        let rel_posix = rel.to_string_lossy().replace('\\', "/");
        let source_bucket = rel
            .components()
            .next()
            .filter(|_| rel.components().count() > 1)
            .map(|c| c.as_os_str().to_string_lossy().to_string())
            .unwrap_or_else(|| "Preview".to_string());
        let dst = out_dir.join(rel);
        if let Some(p) = dst.parent() {
            fs::create_dir_all(p)?;
        }
        fs::copy(&src, &dst)?;
        let size = fs::metadata(&dst)?.len();
        let fname = src
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let ext = src
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();

        csv_rows.push(vec![
            source_bucket.clone(),
            rel_posix.clone(),
            fname.clone(),
            ext.clone(),
            size.to_string(),
        ]);
        records.push(json!({
            "source": source_bucket,
            "relative_path": rel_posix,
            "filename": fname,
            "extension": ext,
            "size_bytes": size,
        }));
        written.push(ExportedFile {
            path: dst.display().to_string(),
            format: if ext.is_empty() { None } else { Some(ext) },
            rows: None,
            bytes: size,
            sha256: None,
        });
    }

    written.push(write_csv(
        &out_dir.join("index.csv"),
        &["source", "relative_path", "filename", "extension", "size_bytes"],
        &csv_rows,
    )?);
    written.push(write_json(
        &out_dir.join("index.json"),
        &records,
        Some(records.len()),
    )?);

    Ok((records.len(), vec![], written))
}
