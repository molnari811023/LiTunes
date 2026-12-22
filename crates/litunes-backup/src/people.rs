//! "People" merged timeline: groups SMS/iMessage, WhatsApp 1:1 messages, and call history
//! by person (using phone-number last-10-digit normalization and Contacts resolution) and
//! exports a single person's chronological history as HTML, CSV, and JSON.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use anyhow::{Result, bail, ensure};
use serde::Serialize;
use serde_json::Value;

use crate::util::{ExportedFile, html_escape, write_csv, write_json, write_text};

#[derive(Clone, Debug, Serialize)]
pub struct PersonSummary {
    pub key: String,
    pub display_name: String,
    pub identifiers: Vec<String>,
    pub messages_count: usize,
    pub whatsapp_count: usize,
    pub calls_count: usize,
    pub total_events: usize,
    pub last_activity: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct PeopleListReport {
    pub export_dir: String,
    pub count: usize,
    pub people: Vec<PersonSummary>,
}

#[derive(Clone, Debug, Serialize)]
pub struct TimelineEvent {
    pub timestamp: String,
    pub channel: String,
    pub direction: String,
    pub peer: String,
    pub text: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct PersonExportReport {
    pub display_name: String,
    pub key: String,
    pub event_count: usize,
    pub output_dir: String,
    pub files: Vec<ExportedFile>,
}

/// Normalize a phone number, email, or WhatsApp JID into a stable merge key.
/// Returns `None` for empty, group (`@g.us`), or anonymous (`Unknown`/`NoCallerId`) identifiers.
pub fn normalize_person_key(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("@g.us")
        || matches!(
            lower.as_str(),
            "unknown" | "nocallerid" | "no caller id" | "anonymous" | "private" | "blocked"
        )
    {
        return None;
    }
    let stripped = lower
        .strip_suffix("@s.whatsapp.net")
        .or_else(|| lower.strip_suffix("@c.us"))
        .or_else(|| lower.strip_suffix("@lid"))
        .unwrap_or(&lower);
    if stripped.contains('@') {
        return Some(stripped.to_string());
    }
    let digits: String = stripped.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() >= 7 {
        let start = digits.len().saturating_sub(10);
        return Some(format!("tel:{}", &digits[start..]));
    }
    Some(stripped.to_string())
}

#[derive(Default)]
struct PersonBucket {
    display_name: String,
    identifiers: BTreeSet<String>,
    messages_count: usize,
    whatsapp_count: usize,
    calls_count: usize,
    events: Vec<TimelineEvent>,
}

fn load_contact_names(export_dir: &Path) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let path = export_dir.join("contacts/contacts.json");
    let Ok(raw) = fs::read_to_string(&path) else {
        return map;
    };
    let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(&raw) else {
        return map;
    };
    for item in arr {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let name = obj
            .get("full_name")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                obj.get("organization")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            });
        let Some(name) = name else {
            continue;
        };
        for field in ["phones", "emails"] {
            if let Some(Value::Array(vals)) = obj.get(field) {
                for v in vals {
                    if let Some(s) = v.as_str()
                        && let Some(key) = normalize_person_key(s)
                    {
                        map.entry(key).or_insert_with(|| name.to_string());
                    }
                }
            }
        }
    }
    map
}

fn build_people_index(export_dir: &Path) -> BTreeMap<String, PersonBucket> {
    let contact_names = load_contact_names(export_dir);
    let mut buckets: BTreeMap<String, PersonBucket> = BTreeMap::new();

    let mut add_event = |raw_peer: &str, channel: &str, ts: String, direction: String, text: String| {
        let Some(key) = normalize_person_key(raw_peer) else {
            return;
        };
        let bucket = buckets.entry(key.clone()).or_default();
        if bucket.display_name.is_empty() {
            bucket.display_name = contact_names
                .get(&key)
                .cloned()
                .unwrap_or_else(|| raw_peer.trim().to_string());
        }
        bucket.identifiers.insert(raw_peer.trim().to_string());
        match channel {
            "sms" => bucket.messages_count += 1,
            "whatsapp" => bucket.whatsapp_count += 1,
            "call" => bucket.calls_count += 1,
            _ => {}
        }
        bucket.events.push(TimelineEvent {
            timestamp: ts,
            channel: channel.to_string(),
            direction,
            peer: raw_peer.trim().to_string(),
            text,
        });
    };

    // 1. SMS / iMessage
    if let Ok(raw) = fs::read_to_string(export_dir.join("messages/messages.json"))
        && let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(&raw)
    {
        for item in arr {
            let Some(obj) = item.as_object() else {
                continue;
            };
            let peer = obj.get("peer").and_then(|v| v.as_str()).unwrap_or("");
            let ts = obj
                .get("timestamp")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let is_me = obj
                .get("is_from_me")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let text = obj
                .get("text")
                .and_then(|v| v.as_str())
                .unwrap_or("<non-text/attachment>")
                .to_string();
            let dir = if is_me { "Me".to_string() } else { peer.to_string() };
            add_event(peer, "sms", ts, dir, text);
        }
    }

    // 2. WhatsApp (1:1 chats)
    if let Ok(raw) = fs::read_to_string(export_dir.join("whatsapp/messages.json"))
        && let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(&raw)
    {
        for item in arr {
            let Some(obj) = item.as_object() else {
                continue;
            };
            let chat = obj.get("chat").and_then(|v| v.as_str()).unwrap_or("");
            let ts = obj
                .get("timestamp")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let is_me = obj
                .get("is_from_me")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let text = obj
                .get("text")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let dir = if is_me { "Me".to_string() } else { chat.to_string() };
            add_event(chat, "whatsapp", ts, dir, text);
        }
    }

    // 3. Call History
    if let Ok(raw) = fs::read_to_string(export_dir.join("calls/calls.json"))
        && let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(&raw)
    {
        for item in arr {
            let Some(obj) = item.as_object() else {
                continue;
            };
            let addr = obj.get("address").and_then(|v| v.as_str()).unwrap_or("");
            let ts = obj
                .get("timestamp")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let dir = obj
                .get("direction")
                .and_then(|v| v.as_str())
                .unwrap_or("call")
                .to_string();
            let dur = obj
                .get("duration_sec")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            add_event(
                addr,
                "call",
                ts,
                dir.clone(),
                format!("Call ({dir}, {dur:.0}s)"),
            );
        }
    }

    buckets
}

/// List all merged people found across exported messages, WhatsApp, and calls.
pub fn list_people(export_dir: &Path) -> Result<PeopleListReport> {
    let buckets = build_people_index(export_dir);
    let mut people: Vec<PersonSummary> = buckets
        .into_iter()
        .map(|(key, b)| {
            let last_activity = b
                .events
                .iter()
                .map(|e| e.timestamp.as_str())
                .max()
                .unwrap_or("")
                .to_string();
            let total_events = b.messages_count + b.whatsapp_count + b.calls_count;
            PersonSummary {
                key,
                display_name: b.display_name,
                identifiers: b.identifiers.into_iter().collect(),
                messages_count: b.messages_count,
                whatsapp_count: b.whatsapp_count,
                calls_count: b.calls_count,
                total_events,
                last_activity,
            }
        })
        .collect();
    people.sort_by(|a, b| {
        b.total_events
            .cmp(&a.total_events)
            .then_with(|| a.display_name.to_lowercase().cmp(&b.display_name.to_lowercase()))
    });
    Ok(PeopleListReport {
        export_dir: export_dir.display().to_string(),
        count: people.len(),
        people,
    })
}

/// Export one person's complete chronological timeline (SMS + WhatsApp + Calls) as HTML, CSV, and JSON.
pub fn export_person_timeline(
    export_dir: &Path,
    person_query: &str,
    output_dir: &Path,
) -> Result<PersonExportReport> {
    let q = person_query.trim();
    ensure!(!q.is_empty(), "person query cannot be empty");
    let q_lower = q.to_lowercase();
    let q_key = normalize_person_key(q);

    let buckets = build_people_index(export_dir);
    let matched = buckets.into_iter().find(|(key, b)| {
        Some(key.as_str()) == q_key.as_deref()
            || key == &q_lower
            || b.display_name.to_lowercase().contains(&q_lower)
            || b.identifiers
                .iter()
                .any(|id| id.to_lowercase().contains(&q_lower))
    });
    let Some((key, mut bucket)) = matched else {
        bail!("No person matching '{q}' found in {}", export_dir.display());
    };

    bucket
        .events
        .sort_by(|a, b| a.timestamp.cmp(&b.timestamp));

    fs::create_dir_all(output_dir)?;

    let csv_rows: Vec<Vec<String>> = bucket
        .events
        .iter()
        .map(|e| {
            vec![
                e.timestamp.clone(),
                e.channel.clone(),
                e.direction.clone(),
                e.peer.clone(),
                e.text.clone(),
            ]
        })
        .collect();

    let mut html = format!(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <title>{} — Timeline (LiTunes)</title>\
         <style>body{{font-family:system-ui,sans-serif;max-width:820px;margin:24px auto;padding:0 16px;background:#f7f7f9;color:#1d1d1f}}\
         .msg{{margin:10px 0;padding:10px 14px;border-radius:14px;max-width:78%;line-height:1.4}}\
         .me{{background:#007aff;color:#fff;margin-left:auto}}\
         .them{{background:#e5e5ea;color:#1d1d1f;margin-right:auto}}\
         .call{{background:#fff3cd;color:#5c4400;margin:10px auto;text-align:center;max-width:60%}}\
         .meta{{font-size:12px;opacity:.72;margin-bottom:4px}}</style></head><body>\
         <h1>{}</h1><p>SMS/iMessage: {} · WhatsApp: {} · Calls: {}</p>",
        html_escape(&bucket.display_name),
        html_escape(&bucket.display_name),
        bucket.messages_count,
        bucket.whatsapp_count,
        bucket.calls_count,
    );
    for ev in &bucket.events {
        let cls = if ev.channel == "call" {
            "msg call"
        } else if ev.direction == "Me" {
            "msg me"
        } else {
            "msg them"
        };
        html.push_str(&format!(
            "<div class=\"{cls}\"><div class=\"meta\">{} · {} · {}</div><div>{}</div></div>\n",
            html_escape(&ev.direction),
            html_escape(&ev.timestamp),
            html_escape(&ev.channel),
            html_escape(&ev.text).replace('\n', "<br>"),
        ));
    }
    html.push_str("</body></html>\n");

    let files = vec![
        write_text(
            &output_dir.join("timeline.html"),
            &html,
            Some("html"),
            Some(bucket.events.len()),
        )?,
        write_csv(
            &output_dir.join("timeline.csv"),
            &["timestamp", "channel", "direction", "peer", "text"],
            &csv_rows,
        )?,
        write_json(
            &output_dir.join("timeline.json"),
            &bucket.events,
            Some(bucket.events.len()),
        )?,
    ];

    Ok(PersonExportReport {
        display_name: bucket.display_name,
        key,
        event_count: bucket.events.len(),
        output_dir: output_dir.display().to_string(),
        files,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_person_key_handles_phones_jids_and_ignores_groups() {
        assert_eq!(
            normalize_person_key("+36 30 123-4567").as_deref(),
            Some("tel:6301234567")
        );
        assert_eq!(
            normalize_person_key("36301234567@s.whatsapp.net").as_deref(),
            Some("tel:6301234567")
        );
        assert_eq!(normalize_person_key("12345@g.us"), None);
        assert_eq!(normalize_person_key("NoCallerId"), None);
    }

    #[test]
    fn people_merges_sms_whatsapp_and_calls_for_one_contact() {
        let dir = std::env::temp_dir().join(format!("litunes_people_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("contacts")).unwrap();
        fs::create_dir_all(dir.join("messages")).unwrap();
        fs::create_dir_all(dir.join("whatsapp")).unwrap();
        fs::create_dir_all(dir.join("calls")).unwrap();
        fs::write(
            dir.join("contacts/contacts.json"),
            r#"[{"full_name":"Anna Kovács","phones":["+36 30 123 4567"],"emails":[]}]"#,
        )
        .unwrap();
        fs::write(
            dir.join("messages/messages.json"),
            r#"[{"timestamp":"2026-12-20 09:00:00 UTC","peer":"+36301234567","is_from_me":false,"text":"Szia!"}]"#,
        )
        .unwrap();
        fs::write(
            dir.join("whatsapp/messages.json"),
            r#"[{"timestamp":"2026-12-20 10:00:00 UTC","chat":"36301234567@s.whatsapp.net","is_from_me":true,"text":"Hali!"}]"#,
        )
        .unwrap();
        fs::write(
            dir.join("calls/calls.json"),
            r#"[{"timestamp":"2026-12-20 11:00:00 UTC","address":"+36301234567","direction":"outgoing","duration_sec":42}]"#,
        )
        .unwrap();

        let list = list_people(&dir).unwrap();
        assert_eq!(list.count, 1);
        assert_eq!(list.people[0].display_name, "Anna Kovács");
        assert_eq!(list.people[0].total_events, 3);

        let out = dir.join("out_anna");
        let exp = export_person_timeline(&dir, "Anna", &out).unwrap();
        assert_eq!(exp.event_count, 3);
        assert!(out.join("timeline.html").is_file());
        assert!(out.join("timeline.csv").is_file());
        assert!(out.join("timeline.json").is_file());

        let _ = fs::remove_dir_all(&dir);
    }
}
