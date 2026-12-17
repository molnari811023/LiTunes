//! Safari (Bookmarks, Reading List, History, Open Tabs) and HealthKit exporters.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::Path;

use anyhow::Result;
use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use crate::util::{
    ExportedFile, apple_datetime, fmt_apple_iso, fmt_apple_ts, has_table, html_escape, open_ro,
    parse_plist_date_str, pick, table_records, value_as_bool, value_as_f64, value_as_i64,
    value_as_str, write_csv, write_json, write_text, xml_escape,
};

const READING_LIST_SPECIAL_ID: i64 = 3;
const READING_LIST_TITLE: &str = "com.apple.ReadingList";

#[derive(Clone)]
struct BookmarkRow {
    id: i64,
    parent: Option<i64>,
    title: String,
    url: String,
    order_index: i64,
    special_id: Option<i64>,
    deleted: bool,
    extra: Option<Vec<u8>>,
}

fn parse_extra_attrs(blob: Option<&[u8]>) -> plist::Dictionary {
    let Some(bytes) = blob else {
        return plist::Dictionary::new();
    };
    let Ok(val) = plist::from_bytes::<plist::Value>(bytes) else {
        return plist::Dictionary::new();
    };
    let Some(dict) = val.as_dictionary() else {
        return plist::Dictionary::new();
    };
    if dict.len() == 1 {
        if let Some((_, inner)) = dict.iter().next() {
            if let Some(idict) = inner.as_dictionary() {
                return idict.clone();
            }
        }
    }
    dict.clone()
}

pub fn export_safari(
    db_path: &Path,
    out_dir: &Path,
) -> Result<(usize, Vec<String>, Vec<ExportedFile>)> {
    if !db_path.exists() {
        return Ok((0, vec![format!("missing: {}", db_path.display())], vec![]));
    }
    fs::create_dir_all(out_dir)?;
    let con = open_ro(db_path)?;

    let mut rows: HashMap<i64, BookmarkRow> = HashMap::new();
    {
        let mut stmt = con.prepare(
            "SELECT id, parent, title, url, order_index, special_id, deleted, extra_attributes FROM bookmarks",
        )?;
        let mut q = stmt.query([])?;
        while let Some(r) = q.next()? {
            let id: i64 = r.get(0).unwrap_or(0);
            rows.insert(
                id,
                BookmarkRow {
                    id,
                    parent: r.get(1).ok(),
                    title: r.get::<_, Option<String>>(2).ok().flatten().unwrap_or_default(),
                    url: r.get::<_, Option<String>>(3).ok().flatten().unwrap_or_default(),
                    order_index: r.get::<_, Option<i64>>(4).ok().flatten().unwrap_or(0),
                    special_id: r.get(5).ok(),
                    deleted: r.get::<_, Option<i64>>(6).ok().flatten().unwrap_or(0) != 0,
                    extra: r.get::<_, Option<Vec<u8>>>(7).ok().flatten(),
                },
            );
        }
    }
    drop(con);

    let folder_path = |row: &BookmarkRow| -> String {
        let mut parts = Vec::new();
        let mut seen = HashSet::new();
        let mut cur = row;
        while seen.insert(cur.id) {
            if let Some(pid) = cur.parent {
                if let Some(p) = rows.get(&pid) {
                    cur = p;
                    if cur.id == 0 && cur.title == "Root" {
                        break;
                    }
                    if !cur.title.is_empty() {
                        parts.push(cur.title.clone());
                    }
                    continue;
                }
            }
            break;
        }
        parts.reverse();
        parts.join(" / ")
    };

    let mut rl_ids: HashSet<i64> = rows
        .values()
        .filter(|r| r.special_id == Some(READING_LIST_SPECIAL_ID) || r.title == READING_LIST_TITLE)
        .map(|r| r.id)
        .collect();
    let mut stack: Vec<i64> = rl_ids.iter().copied().collect();
    while let Some(rid) = stack.pop() {
        for r in rows.values() {
            if r.parent == Some(rid) && rl_ids.insert(r.id) && r.url.is_empty() {
                stack.push(r.id);
            }
        }
    }

    fn render(
        items: Vec<&BookmarkRow>,
        all: &HashMap<i64, BookmarkRow>,
        indent: usize,
        excluded: &HashSet<i64>,
    ) -> Vec<String> {
        let pad = "    ".repeat(indent);
        let mut sorted = items;
        sorted.sort_by_key(|x| (x.order_index, x.id));
        let mut lines = Vec::new();
        for r in sorted {
            if excluded.contains(&r.id) || r.deleted {
                continue;
            }
            let attrs = parse_extra_attrs(r.extra.as_deref());
            let title = html_escape(&r.title);
            if r.url.is_empty() {
                if r.id == 0 || matches!(r.special_id, Some(0) | Some(6)) {
                    continue;
                }
                lines.push(format!("{pad}<DT><H3>{title}</H3>"));
                lines.push(format!("{pad}<DL><p>"));
                let children: Vec<&BookmarkRow> =
                    all.values().filter(|c| c.parent == Some(r.id)).collect();
                lines.extend(render(children, all, indent + 1, excluded));
                lines.push(format!("{pad}</DL><p>"));
            } else {
                let url = html_escape(&r.url);
                let ts = attrs
                    .get("DateAdded")
                    .map(parse_plist_date_str)
                    .map(|(_, t)| t)
                    .unwrap_or(0);
                let add = if ts != 0 {
                    format!(" ADD_DATE=\"{ts}\"")
                } else {
                    String::new()
                };
                lines.push(format!("{pad}<DT><A HREF=\"{url}\"{add}>{title}</A>"));
            }
        }
        lines
    }

    let top: Vec<&BookmarkRow> = rows
        .values()
        .filter(|r| r.parent == Some(0) && r.id != 0)
        .collect();
    let body = render(top, &rows, 1, &rl_ids);
    let mut html_lines = vec![
        "<!DOCTYPE NETSCAPE-Bookmark-file-1>".to_string(),
        "<META HTTP-EQUIV=\"Content-Type\" CONTENT=\"text/html; charset=UTF-8\">".to_string(),
        "<TITLE>Bookmarks</TITLE>".to_string(),
        "<H1>Bookmarks</H1>".to_string(),
        "<DL><p>".to_string(),
    ];
    html_lines.extend(body);
    html_lines.push("</DL><p>".to_string());
    html_lines.push(String::new());
    let bookmarks_html = html_lines.join("\n");

    let mut normal: Vec<&BookmarkRow> = rows
        .values()
        .filter(|r| !r.url.is_empty() && !rl_ids.contains(&r.id) && !r.deleted)
        .collect();
    normal.sort_by_key(|x| (folder_path(x), x.id));
    let mut bookmark_csv = Vec::new();
    for r in &normal {
        let attrs = parse_extra_attrs(r.extra.as_deref());
        let date_added = attrs
            .get("DateAdded")
            .map(parse_plist_date_str)
            .map(|(s, _)| s)
            .unwrap_or_default();
        let preview = attrs
            .get("PreviewText")
            .and_then(|v| v.as_string())
            .unwrap_or("")
            .to_string();
        bookmark_csv.push(vec![
            folder_path(r),
            r.title.clone(),
            r.url.clone(),
            date_added,
            preview,
        ]);
    }

    let mut rl_rows: Vec<&BookmarkRow> = rows
        .values()
        .filter(|r| rl_ids.contains(&r.id) && !r.url.is_empty())
        .collect();
    rl_rows.sort_by_key(|x| x.id);
    let mut reading_csv = Vec::new();
    let mut reading_items = Vec::new();
    for r in &rl_rows {
        let attrs = parse_extra_attrs(r.extra.as_deref());
        let date_added = attrs
            .get("DateAdded")
            .map(parse_plist_date_str)
            .map(|(s, _)| s)
            .unwrap_or_default();
        let date_fetched = attrs
            .get("DateLastFetched")
            .map(parse_plist_date_str)
            .map(|(s, _)| s)
            .unwrap_or_default();
        let preview = attrs
            .get("PreviewText")
            .and_then(|v| v.as_string())
            .unwrap_or("")
            .to_string();
        reading_csv.push(vec![
            r.title.clone(),
            r.url.clone(),
            date_added.clone(),
            date_fetched,
            preview,
        ]);
        reading_items.push(format!(
            "<li><a href=\"{}\">{}</a> <small>{}</small></li>",
            html_escape(&r.url),
            html_escape(&r.title),
            date_added
        ));
    }

    let files = vec![
        write_text(
            &out_dir.join("bookmarks.html"),
            &bookmarks_html,
            Some("html"),
            Some(normal.len()),
        )?,
        write_csv(
            &out_dir.join("bookmarks.csv"),
            &["folder", "title", "url", "date_added", "preview"],
            &bookmark_csv,
        )?,
        write_csv(
            &out_dir.join("reading_list.csv"),
            &["title", "url", "date_added", "date_last_fetched", "preview"],
            &reading_csv,
        )?,
        write_text(
            &out_dir.join("reading_list.html"),
            &format!(
                "<!doctype html><meta charset='utf-8'><title>Reading List</title>\n\
                 <h1>Reading List ({})</h1>\n<ul>\n{}\n</ul>\n",
                rl_rows.len(),
                reading_items.join("\n")
            ),
            Some("html"),
            Some(rl_rows.len()),
        )?,
    ];
    Ok((normal.len(), vec![], files))
}

pub fn export_safari_history(
    db_path: &Path,
    out_dir: &Path,
) -> Result<(usize, Vec<String>, Vec<ExportedFile>)> {
    if !db_path.exists() {
        return Ok((0, vec![format!("missing: {}", db_path.display())], vec![]));
    }
    fs::create_dir_all(out_dir)?;
    let con = open_ro(db_path)?;
    let mut csv_rows = Vec::new();
    let mut html_rows = Vec::new();
    {
        let mut stmt = con.prepare(
            "SELECT v.id, i.url, v.visit_time, v.title \
             FROM history_visits v JOIN history_items i ON i.id = v.history_item \
             ORDER BY v.visit_time DESC",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let url = r.get::<_, Option<String>>(1).ok().flatten().unwrap_or_default();
            let ts = fmt_apple_ts(r.get::<_, Option<f64>>(2).ok().flatten());
            let title = r.get::<_, Option<String>>(3).ok().flatten().unwrap_or_default();
            let label = if title.is_empty() { &url } else { &title };
            html_rows.push(format!(
                "<li><a href=\"{}\">{}</a> <small>{}</small></li>",
                html_escape(&url),
                html_escape(label),
                html_escape(&ts)
            ));
            csv_rows.push(vec![ts, title, url]);
        }
    }
    let count = csv_rows.len();
    let files = vec![
        write_csv(
            &out_dir.join("history.csv"),
            &["visited_at", "title", "url"],
            &csv_rows,
        )?,
        write_text(
            &out_dir.join("history.html"),
            &format!(
                "<!doctype html><meta charset='utf-8'><title>Safari History</title>\n\
                 <h1>Safari History ({count})</h1>\n<ol>\n{}\n</ol>\n",
                html_rows.join("\n")
            ),
            Some("html"),
            Some(count),
        )?,
    ];
    Ok((count, vec![], files))
}

pub fn export_safari_tabs(
    db_path: &Path,
    out_dir: &Path,
) -> Result<(usize, Vec<String>, Vec<ExportedFile>)> {
    if !db_path.exists() {
        return Ok((0, vec![format!("missing: {}", db_path.display())], vec![]));
    }
    fs::create_dir_all(out_dir)?;
    let con = open_ro(db_path)?;

    let (items, groups): (Vec<Value>, Vec<Value>) = if has_table(&con, "tabs") {
        let mut group_map: HashMap<String, BTreeMap<String, Value>> = HashMap::new();
        for rec in table_records(&con, "tab_groups") {
            let key = value_as_str(pick(&rec, &["uuid", "ZUUID", "Z_PK"]));
            group_map.insert(key, rec);
        }
        let mut items = Vec::new();
        for rec in table_records(&con, "tabs") {
            let url = value_as_str(pick(
                &rec,
                &["url", "user_visible_url", "ZURL", "ZUSER_VISIBLE_URL"],
            ));
            let title_raw = value_as_str(pick(&rec, &["title", "ZTITLE"]));
            let title = if title_raw.is_empty() { url.clone() } else { title_raw };
            let gid = value_as_str(pick(
                &rec,
                &[
                    "tab_group_uuid",
                    "tabGroupUUID",
                    "group_uuid",
                    "ZGROUPUUID",
                    "ZTABGROUP",
                ],
            ));
            let gtitle = group_map
                .get(&gid)
                .map(|g| value_as_str(pick(g, &["title", "ZTITLE"])))
                .unwrap_or_default();
            items.push(json!({
                "id": pick(&rec, &["id", "Z_PK"]),
                "title": title,
                "url": url,
                "display_url": pick(&rec, &["user_visible_url", "display_url"]),
                "order_index": pick(&rec, &["order_index", "ZORDERINDEX"]),
                "tab_group": gtitle,
                "tab_group_uuid": gid,
                "private": value_as_bool(pick(&rec, &["is_private", "ZISPRIVATE"])),
                "last_viewed_at": fmt_apple_iso(value_as_f64(pick(&rec, &["last_viewed_time", "ZLASTVIEWEDTIME"]))),
            }));
        }
        let groups: Vec<Value> = group_map
            .into_values()
            .map(|m| Value::Object(m.into_iter().collect()))
            .collect();
        (items, groups)
    } else if has_table(&con, "bookmarks") {
        let records = table_records(&con, "bookmarks");
        let by_id: HashMap<i64, &BTreeMap<String, Value>> = records
            .iter()
            .filter_map(|r| value_as_i64(r.get("id")).map(|id| (id, r)))
            .collect();
        let group_titles: HashMap<i64, String> = records
            .iter()
            .filter(|r| value_as_i64(r.get("type")) == Some(1))
            .filter_map(|r| {
                value_as_i64(r.get("id")).map(|id| (id, value_as_str(r.get("title"))))
            })
            .collect();

        let mut active_ids: HashSet<i64> = HashSet::new();
        if has_table(&con, "windows_tab_groups") {
            for row in table_records(&con, "windows_tab_groups") {
                if let Some(aid) = value_as_i64(row.get("active_tab_id")) {
                    active_ids.insert(aid);
                }
            }
        }

        let mut items = Vec::new();
        for rec in &records {
            if value_as_i64(rec.get("type")) != Some(0)
                || value_as_bool(rec.get("deleted"))
                || value_as_bool(rec.get("hidden"))
            {
                continue;
            }
            let mut ancestors = Vec::new();
            let mut parent = value_as_i64(rec.get("parent"));
            let mut seen = HashSet::new();
            while let Some(pid) = parent {
                if !seen.insert(pid) {
                    break;
                }
                if let Some(p) = by_id.get(&pid) {
                    ancestors.push(group_titles.get(&pid).cloned().unwrap_or_default());
                    parent = value_as_i64(p.get("parent"));
                } else {
                    break;
                }
            }
            if ancestors
                .iter()
                .any(|n| matches!(n.trim().to_ascii_lowercase().as_str(), "recentlyclosed" | "recovered"))
            {
                continue;
            }
            let url = value_as_str(rec.get("url"));
            let title_raw = value_as_str(rec.get("title"));
            let title = if title_raw.is_empty() { url.clone() } else { title_raw };
            let group = ancestors
                .iter()
                .find(|n| !n.trim().is_empty())
                .cloned()
                .unwrap_or_default();
            let is_private = group.trim().to_ascii_lowercase().starts_with("private")
                || ancestors
                    .iter()
                    .any(|n| n.trim().eq_ignore_ascii_case("privatepinned"));
            let rid = value_as_i64(rec.get("id")).unwrap_or(0);
            let modified = fmt_apple_iso(value_as_f64(rec.get("last_modified")));
            items.push(json!({
                "id": rid,
                "title": title,
                "url": url,
                "display_url": url,
                "order_index": rec.get("order_index"),
                "tab_group": group,
                "tab_group_uuid": rec.get("parent"),
                "private": is_private,
                "active": active_ids.contains(&rid),
                "added_at": modified,
                "last_viewed_at": modified,
            }));
        }
        let groups: Vec<Value> = records
            .iter()
            .filter(|r| value_as_i64(r.get("type")) == Some(1))
            .map(|r| {
                json!({
                    "id": r.get("id"),
                    "title": r.get("title"),
                    "parent": r.get("parent"),
                    "hidden": value_as_bool(r.get("hidden")),
                    "type": r.get("type"),
                })
            })
            .collect();
        (items, groups)
    } else {
        return Ok((
            0,
            vec!["SafariTabs.db has neither a tabs nor a bookmarks table".into()],
            vec![],
        ));
    };

    let mut html_rows = Vec::new();
    for item in &items {
        let title = item.get("title").and_then(|v| v.as_str()).unwrap_or("");
        let url = item.get("url").and_then(|v| v.as_str()).unwrap_or("");
        let base_label = if !title.is_empty() {
            title
        } else if !url.is_empty() {
            url
        } else {
            "(üres lap)"
        };
        let label = if !url.is_empty() {
            format!("<a href=\"{}\">{}</a>", html_escape(url), html_escape(base_label))
        } else {
            html_escape(base_label)
        };
        let mut extra = Vec::new();
        if let Some(tg) = item.get("tab_group").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            extra.push(html_escape(tg));
        }
        if item.get("active").and_then(|v| v.as_bool()).unwrap_or(false) {
            extra.push("aktív".into());
        }
        if let Some(lv) = item.get("last_viewed_at").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            extra.push(html_escape(lv));
        }
        let suffix = if extra.is_empty() {
            String::new()
        } else {
            format!(" <small>· {}</small>", extra.join(" · "))
        };
        html_rows.push(format!("<li>{label}{suffix}</li>"));
    }

    let mut files = vec![
        write_json(&out_dir.join("tabs.json"), &items, Some(items.len()))?,
        write_text(
            &out_dir.join("tabs.html"),
            &format!(
                "<!doctype html><meta charset='utf-8'><title>Safari Tabs</title>\n\
                 <h1>Safari open tabs ({})</h1>\n<ul>\n{}\n</ul>\n",
                items.len(),
                html_rows.join("\n")
            ),
            Some("html"),
            Some(items.len()),
        )?,
    ];
    if !groups.is_empty() {
        files.push(write_json(
            &out_dir.join("tab_groups.json"),
            &groups,
            Some(groups.len()),
        )?);
    }
    Ok((items.len(), vec![], files))
}

fn health_type(code: i64) -> (String, &'static str) {
    match code {
        7 => ("HKQuantityTypeIdentifierStepCount".into(), "count"),
        8 => ("HKQuantityTypeIdentifierDistanceWalkingRunning".into(), "m"),
        9 => ("HKQuantityTypeIdentifierBasalEnergyBurned".into(), "kcal"),
        10 => ("HKQuantityTypeIdentifierActiveEnergyBurned".into(), "kcal"),
        12 => ("HKQuantityTypeIdentifierFlightsClimbed".into(), "count"),
        other => (format!("HKHealthDataType{other}"), ""),
    }
}

fn health_date(dt: DateTime<Utc>) -> String {
    dt.format("%Y-%m-%d %H:%M:%S +0000").to_string()
}

pub fn export_health(
    db_path: &Path,
    out_dir: &Path,
) -> Result<(usize, Vec<String>, Vec<ExportedFile>)> {
    if !db_path.exists() {
        return Ok((0, vec![format!("missing: {}", db_path.display())], vec![]));
    }
    fs::create_dir_all(out_dir)?;
    let con = open_ro(db_path)?;
    let mut warnings = Vec::new();
    let mut health_rows = Vec::new();
    let mut xml_records: Vec<(String, String, String, String, String)> = Vec::new();
    let mut unknown_codes = BTreeSet::new();

    if has_table(&con, "samples") && has_table(&con, "quantity_samples") {
        let mut stmt = con.prepare(
            "SELECT s.data_id, s.start_date, s.end_date, s.data_type, q.quantity \
             FROM samples s LEFT JOIN quantity_samples q ON q.data_id = s.data_id \
             ORDER BY s.start_date",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let start_raw = r.get::<_, Option<f64>>(1).ok().flatten();
            let end_raw = r.get::<_, Option<f64>>(2).ok().flatten();
            let Some(start) = apple_datetime(start_raw) else {
                continue;
            };
            let end = apple_datetime(end_raw).unwrap_or(start);
            let Some(qty) = r.get::<_, Option<f64>>(4).ok().flatten() else {
                continue;
            };
            let type_id = r.get::<_, Option<i64>>(3).ok().flatten().unwrap_or(0);
            let (type_name, unit) = health_type(type_id);
            if type_name.starts_with("HKHealthDataType") {
                unknown_codes.insert(type_id);
            }
            let val_str = qty.to_string();
            xml_records.push((
                type_name.clone(),
                unit.to_string(),
                val_str.clone(),
                health_date(start),
                health_date(end),
            ));
            health_rows.push(vec![
                fmt_apple_iso(start_raw),
                fmt_apple_iso(end_raw),
                type_id.to_string(),
                type_name,
                val_str,
                unit.to_string(),
            ]);
        }
    }

    if has_table(&con, "samples") && has_table(&con, "category_samples") {
        if let Ok(mut stmt) = con.prepare(
            "SELECT s.start_date, s.end_date, s.data_type, c.value \
             FROM samples s JOIN category_samples c ON c.data_id = s.data_id \
             ORDER BY s.start_date",
        ) {
            if let Ok(mut rows) = stmt.query([]) {
                while let Ok(Some(r)) = rows.next() {
                    let start_raw = r.get::<_, Option<f64>>(0).ok().flatten();
                    let end_raw = r.get::<_, Option<f64>>(1).ok().flatten();
                    if apple_datetime(start_raw).is_none() {
                        continue;
                    }
                    let type_id = r.get::<_, Option<i64>>(2).ok().flatten().unwrap_or(0);
                    let val = r.get::<_, Option<i64>>(3).ok().flatten().unwrap_or(0);
                    health_rows.push(vec![
                        fmt_apple_iso(start_raw),
                        fmt_apple_iso(end_raw),
                        type_id.to_string(),
                        format!("HKCategoryType{type_id}"),
                        val.to_string(),
                        String::new(),
                    ]);
                }
            }
        }
    }

    let mut workout_rows = Vec::new();
    if has_table(&con, "workout_activities") && has_table(&con, "workout_statistics") {
        if let Ok(mut stmt) = con.prepare(
            "SELECT ROWID, activity_type, start_date, end_date, duration \
             FROM workout_activities ORDER BY start_date",
        ) {
            if let Ok(mut rows) = stmt.query([]) {
                while let Ok(Some(r)) = rows.next() {
                    let id = r.get::<_, i64>(0).unwrap_or(0);
                    let act = r.get::<_, i64>(1).unwrap_or(0);
                    let s = fmt_apple_iso(r.get::<_, Option<f64>>(2).ok().flatten());
                    let e = fmt_apple_iso(r.get::<_, Option<f64>>(3).ok().flatten());
                    let dur = r.get::<_, Option<f64>>(4).ok().flatten().unwrap_or(0.0);
                    workout_rows.push(vec![
                        id.to_string(),
                        format!("HKWorkoutActivityType{act}"),
                        s,
                        e,
                        dur.to_string(),
                    ]);
                }
            }
        }
    }

    let export_date = health_date(Utc::now());
    let mut xml = Vec::with_capacity(xml_records.len() + workout_rows.len() + 5);
    xml.push("<?xml version=\"1.0\" encoding=\"UTF-8\"?>".to_string());
    xml.push("<HealthData locale=\"en_US\">".to_string());
    xml.push(format!(" <ExportDate value=\"{}\"/>", xml_escape(&export_date)));
    for (t, u, v, s, e) in &xml_records {
        xml.push(format!(
            " <Record type=\"{}\" unit=\"{}\" value=\"{}\" startDate=\"{}\" endDate=\"{}\"/>",
            xml_escape(t),
            xml_escape(u),
            xml_escape(v),
            xml_escape(s),
            xml_escape(e)
        ));
    }
    for row in &workout_rows {
        xml.push(format!(
            " <Workout workoutActivityType=\"{}\" startDate=\"{}\" endDate=\"{}\"/>",
            xml_escape(&row[1]),
            xml_escape(&row[2]),
            xml_escape(&row[3])
        ));
    }
    xml.push("</HealthData>".to_string());

    let files = vec![
        write_csv(
            &out_dir.join("health.csv"),
            &["start", "end", "type_id", "type", "value", "unit"],
            &health_rows,
        )?,
        write_csv(
            &out_dir.join("workouts.csv"),
            &["id", "activity", "start", "end", "duration_sec"],
            &workout_rows,
        )?,
        write_text(
            &out_dir.join("export.xml"),
            &(xml.join("\n") + "\n"),
            Some("xml"),
            Some(xml_records.len()),
        )?,
    ];
    if xml_records.is_empty() {
        warnings.push("no quantity samples found (Health data may be iCloud-only)".into());
    }
    if !unknown_codes.is_empty() {
        let codes: Vec<String> = unknown_codes.iter().map(|c| c.to_string()).collect();
        warnings.push(format!(
            "unknown HealthKit type id(s): {}; exported with generic identifiers",
            codes.join(", ")
        ));
    }
    Ok((xml_records.len(), warnings, files))
}
