//! Unified full-text search across an exported LiTunes backup directory.
//!
//! Searches messages (including recovered/deleted messages), WhatsApp, notes, contacts,
//! call history, Safari bookmarks/history, and podcasts in one pass.

use std::fs;
use std::path::Path;

use anyhow::{Result, ensure};
use serde::Serialize;
use serde_json::Value;

#[derive(Clone, Debug, Serialize)]
pub struct SearchHit {
    pub category: String,
    pub timestamp: String,
    pub peer_or_title: String,
    pub snippet: String,
    pub source_file: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct BackupSearchReport {
    pub export_dir: String,
    pub query: String,
    pub total_hits: usize,
    pub hits: Vec<SearchHit>,
}

fn make_snippet(text: &str, needle_lower: &str) -> String {
    let flat = text.replace(['\r', '\n'], " ");
    let lower = flat.to_lowercase();
    let Some(byte_pos) = lower.find(needle_lower) else {
        return flat.chars().take(140).collect();
    };
    let char_start = flat[..byte_pos].chars().count().saturating_sub(45);
    let snippet: String = flat.chars().skip(char_start).take(140).collect();
    if char_start > 0 {
        format!("…{snippet}")
    } else {
        snippet
    }
}

fn scan_json_array(
    path: &Path,
    category: &str,
    needle_lower: &str,
    ts_key: &str,
    title_keys: &[&str],
    body_keys: &[&str],
    hits: &mut Vec<SearchHit>,
    limit: usize,
) {
    if !path.is_file() {
        return;
    }
    let Ok(raw) = fs::read_to_string(path) else {
        return;
    };
    let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(&raw) else {
        return;
    };
    let src = path.display().to_string();
    for item in arr {
        if limit > 0 && hits.len() >= limit {
            break;
        }
        let Some(obj) = item.as_object() else {
            continue;
        };
        let mut haystack = String::new();
        for &k in title_keys.iter().chain(body_keys.iter()) {
            if let Some(s) = obj.get(k).and_then(|v| v.as_str())
                && !s.is_empty()
            {
                if !haystack.is_empty() {
                    haystack.push(' ');
                }
                haystack.push_str(s);
            }
        }
        if !haystack.to_lowercase().contains(needle_lower) {
            continue;
        }
        let ts = obj
            .get(ts_key)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let peer_or_title = title_keys
            .iter()
            .filter_map(|&k| obj.get(k).and_then(|v| v.as_str()))
            .find(|s| !s.trim().is_empty())
            .unwrap_or("")
            .to_string();
        let body_text = body_keys
            .iter()
            .filter_map(|&k| obj.get(k).and_then(|v| v.as_str()))
            .find(|s| s.to_lowercase().contains(needle_lower))
            .unwrap_or(&haystack);
        hits.push(SearchHit {
            category: category.to_string(),
            timestamp: ts,
            peer_or_title,
            snippet: make_snippet(body_text, needle_lower),
            source_file: src.clone(),
        });
    }
}

/// Search across all exported categories under `export_dir` (case-insensitive substring match).
pub fn search_exported_backup(
    export_dir: &Path,
    query: &str,
    limit: usize,
) -> Result<BackupSearchReport> {
    let q = query.trim();
    ensure!(!q.is_empty(), "search query cannot be empty");
    let needle = q.to_lowercase();
    let mut hits = Vec::new();

    scan_json_array(
        &export_dir.join("messages/messages.json"),
        "messages",
        &needle,
        "timestamp",
        &["peer"],
        &["text", "subject"],
        &mut hits,
        limit,
    );
    scan_json_array(
        &export_dir.join("messages/recovered_messages.json"),
        "recovered_messages",
        &needle,
        "timestamp",
        &["peer"],
        &["text"],
        &mut hits,
        limit,
    );
    scan_json_array(
        &export_dir.join("whatsapp/messages.json"),
        "whatsapp",
        &needle,
        "timestamp",
        &["chat", "sender"],
        &["text"],
        &mut hits,
        limit,
    );
    scan_json_array(
        &export_dir.join("notes/notes.json"),
        "notes",
        &needle,
        "modified",
        &["title", "folder"],
        &["body", "snippet"],
        &mut hits,
        limit,
    );
    scan_json_array(
        &export_dir.join("contacts/contacts.json"),
        "contacts",
        &needle,
        "",
        &["full_name", "organization"],
        &["note"],
        &mut hits,
        limit,
    );
    scan_json_array(
        &export_dir.join("calls/calls.json"),
        "calls",
        &needle,
        "timestamp",
        &["address"],
        &["direction"],
        &mut hits,
        limit,
    );
    scan_json_array(
        &export_dir.join("safari/bookmarks.json"),
        "safari",
        &needle,
        "",
        &["title"],
        &["url"],
        &mut hits,
        limit,
    );
    scan_json_array(
        &export_dir.join("safari-history/history.json"),
        "safari-history",
        &needle,
        "visited",
        &["title"],
        &["url"],
        &mut hits,
        limit,
    );
    scan_json_array(
        &export_dir.join("podcasts/podcasts.json"),
        "podcasts",
        &needle,
        "last_played",
        &["title", "author"],
        &["feed_url", "website"],
        &mut hits,
        limit,
    );
    scan_json_array(
        &export_dir.join("iwork/iwork.json"),
        "iwork",
        &needle,
        "",
        &["title", "filename", "app"],
        &["text", "template"],
        &mut hits,
        limit,
    );

    Ok(BackupSearchReport {
        export_dir: export_dir.display().to_string(),
        query: q.to_string(),
        total_hits: hits.len(),
        hits,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_finds_hits_across_messages_and_notes() {
        let dir = std::env::temp_dir().join(format!("litunes_search_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("messages")).unwrap();
        fs::create_dir_all(dir.join("notes")).unwrap();
        fs::write(
            dir.join("messages/messages.json"),
            r#"[{"timestamp":"2026-12-20 10:00:00 UTC","peer":"+36301234567","text":"Találkozunk a kávézóban"}]"#,
        )
        .unwrap();
        fs::write(
            dir.join("notes/notes.json"),
            r#"[{"modified":"2026-12-20 11:00:00 UTC","title":"Bevásárlás","body":"Kávé és tej"}]"#,
        )
        .unwrap();

        let rep = search_exported_backup(&dir, "kávé", 50).unwrap();
        assert_eq!(rep.total_hits, 2);
        assert_eq!(rep.hits[0].category, "messages");
        assert_eq!(rep.hits[1].category, "notes");

        let _ = fs::remove_dir_all(&dir);
    }
}
