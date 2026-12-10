//! Music playlists (`MediaLibrary.sqlitedb` read + `com.apple.atc` insert/update/delete).

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, ensure};
use plist::{Date, Dictionary, Value};
use rusqlite::Connection;
use serde::Serialize;

use crate::{
    MediaKind,
    atc::random_nonzero_i64,
    library_db::with_copied_media_db,
    media_sync::{db_info_op, run_media_metadata_mutation},
};

#[derive(Clone, Debug, Serialize)]
pub struct PlaylistTrackEntry {
    pub pid: i64,
    pub track_id_hex: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub total_time_ms: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct PlaylistEntry {
    pub container_pid: i64,
    pub sync_id: i64,
    pub name: String,
    pub track_count: usize,
    pub tracks: Vec<PlaylistTrackEntry>,
}

#[derive(Clone, Debug, Serialize)]
pub struct PlaylistMutationReport {
    pub operation: String,
    pub pid: i64,
    pub name: Option<String>,
    pub track_count: usize,
}

fn query_playlists_from_conn(conn: &Connection) -> Result<Vec<PlaylistEntry>> {
    let primary_pid: Option<i64> = conn
        .query_row("SELECT primary_container_pid FROM db_info LIMIT 1", [], |r| r.get(0))
        .ok();

    let mut stmt = conn.prepare(
        "SELECT c.container_pid,
                COALESCE(c.sync_id, 0),
                COALESCE(c.name, '')
         FROM container c
         WHERE COALESCE(c.is_hidden, 0) = 0
           AND COALESCE(c.distinguished_kind, 0) = 0
         ORDER BY COALESCE(c.name, ''), c.container_pid",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;

    let mut track_stmt = conn.prepare(
        "SELECT COALESCE(NULLIF(s.sync_id, 0), i.item_pid),
                COALESCE(e.title, ''),
                COALESCE(ia.item_artist, ''),
                COALESCE(al.album, ''),
                CAST(COALESCE(e.total_time_ms, 0) AS INTEGER)
         FROM container_item ic
         JOIN item i ON ic.item_pid = i.item_pid
         JOIN item_store s ON i.item_pid = s.item_pid
         JOIN item_extra e ON i.item_pid = e.item_pid
         LEFT JOIN item_artist ia USING(item_artist_pid)
         LEFT JOIN album al USING(album_pid)
         WHERE ic.container_pid = ?1
         ORDER BY COALESCE(ic.position, ic.rowid)",
    )?;

    let mut playlists = Vec::new();
    for row in rows {
        let (container_pid, sync_id, name) = row?;
        if primary_pid == Some(container_pid) {
            continue;
        }
        let track_rows = track_stmt.query_map([container_pid], |r| {
            let pid: i64 = r.get(0)?;
            Ok(PlaylistTrackEntry {
                pid,
                track_id_hex: format!("{:016x}", pid as u64),
                title: r.get(1)?,
                artist: r.get(2)?,
                album: r.get(3)?,
                total_time_ms: r.get::<_, i64>(4)?.max(0) as u64,
            })
        })?;
        let mut tracks = Vec::new();
        for tr in track_rows {
            tracks.push(tr?);
        }
        playlists.push(PlaylistEntry {
            container_pid,
            sync_id,
            name,
            track_count: tracks.len(),
            tracks,
        });
    }
    Ok(playlists)
}

/// List visible user Music playlists from `MediaLibrary.sqlitedb` on the device.
pub async fn list_playlists(udid: Option<&str>) -> Result<Vec<PlaylistEntry>> {
    Ok(with_copied_media_db(udid, query_playlists_from_conn)
        .await?
        .unwrap_or_default())
}

fn encode_playlist_upsert_plist(
    operation: &str,
    revision: u32,
    db_info: (i64, i64),
    playlist_pid: i64,
    name: &str,
    track_pids: &[i64],
) -> Result<Vec<u8>> {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let now = Date::from(UNIX_EPOCH + Duration::from_secs(secs));

    let mut container = Dictionary::new();
    container.insert("name".into(), Value::String(name.to_string()));
    container.insert("date_created".into(), Value::Date(now));
    container.insert("date_modified".into(), Value::Date(now));

    let mut container_ui = Dictionary::new();
    container_ui.insert("play_order".into(), Value::Integer(1.into()));
    container_ui.insert("album_field_order".into(), Value::Integer(0.into()));
    container_ui.insert("repeat_mode".into(), Value::Integer(0.into()));
    container_ui.insert("is_reversed".into(), Value::Boolean(false));
    container_ui.insert("shuffle_items".into(), Value::Boolean(false));
    container_ui.insert("has_been_shuffled".into(), Value::Boolean(false));

    let members: Vec<Value> = track_pids
        .iter()
        .map(|&pid| Value::Integer(pid.into()))
        .collect();

    let mut op = Dictionary::new();
    op.insert("operation".into(), Value::String(operation.to_string()));
    op.insert("pid".into(), Value::Integer(playlist_pid.into()));
    op.insert("container".into(), Value::Dictionary(container));
    op.insert("container_ui".into(), Value::Dictionary(container_ui));
    op.insert("item_to_container".into(), Value::Array(members));

    let mut root = Dictionary::new();
    root.insert("revision".into(), Value::Integer((revision as i64).into()));
    root.insert("timestamp".into(), Value::Date(now));
    root.insert(
        "operations".into(),
        Value::Array(vec![db_info_op(db_info), Value::Dictionary(op)]),
    );

    let mut out = Vec::new();
    plist::to_writer_binary(&mut out, &Value::Dictionary(root))
        .context("encoding playlist mutation binary plist")?;
    Ok(out)
}

fn encode_playlist_delete_plist(
    revision: u32,
    db_info: (i64, i64),
    playlist_sync_id: i64,
) -> Result<Vec<u8>> {
    let mut op = Dictionary::new();
    op.insert("operation".into(), Value::String("delete_playlist".into()));
    op.insert("pid".into(), Value::Integer(playlist_sync_id.into()));

    let mut root = Dictionary::new();
    root.insert("revision".into(), Value::Integer((revision as i64).into()));
    root.insert(
        "operations".into(),
        Value::Array(vec![db_info_op(db_info), Value::Dictionary(op)]),
    );

    let mut out = Vec::new();
    plist::to_writer_binary(&mut out, &Value::Dictionary(root))
        .context("encoding delete_playlist binary plist")?;
    Ok(out)
}

/// Create a new Music playlist on the device via `insert_playlist` (metadata-only ATC sync).
pub async fn create_playlist(
    udid: Option<&str>,
    name: &str,
    track_pids: &[i64],
    host_name: &str,
) -> Result<PlaylistMutationReport> {
    let trimmed = name.trim();
    ensure!(!trimmed.is_empty(), "playlist name cannot be empty");
    let new_pid = random_nonzero_i64();

    run_media_metadata_mutation(
        udid,
        MediaKind::Music,
        host_name,
        "playlist creation",
        |next_anchor, db_info| {
            let info = db_info.context("db_info missing for playlist creation")?;
            encode_playlist_upsert_plist(
                "insert_playlist",
                next_anchor,
                info,
                new_pid,
                trimmed,
                track_pids,
            )
        },
    )
    .await?;

    Ok(PlaylistMutationReport {
        operation: "insert_playlist".into(),
        pid: new_pid,
        name: Some(trimmed.to_string()),
        track_count: track_pids.len(),
    })
}

/// Replace an existing playlist's name and ordered track membership via `update_playlist`.
pub async fn update_playlist(
    udid: Option<&str>,
    playlist_sync_id: i64,
    name: &str,
    track_pids: &[i64],
    host_name: &str,
) -> Result<PlaylistMutationReport> {
    ensure!(playlist_sync_id != 0, "playlist sync_id must be non-zero");
    let trimmed = name.trim();
    ensure!(!trimmed.is_empty(), "playlist name cannot be empty");

    run_media_metadata_mutation(
        udid,
        MediaKind::Music,
        host_name,
        "playlist update",
        |next_anchor, db_info| {
            let info = db_info.context("db_info missing for playlist update")?;
            encode_playlist_upsert_plist(
                "update_playlist",
                next_anchor,
                info,
                playlist_sync_id,
                trimmed,
                track_pids,
            )
        },
    )
    .await?;

    Ok(PlaylistMutationReport {
        operation: "update_playlist".into(),
        pid: playlist_sync_id,
        name: Some(trimmed.to_string()),
        track_count: track_pids.len(),
    })
}

/// Delete a PC-synced playlist (`sync_id != 0`) without deleting its tracks.
pub async fn delete_playlist(
    udid: Option<&str>,
    playlist_sync_id: i64,
    host_name: &str,
) -> Result<PlaylistMutationReport> {
    ensure!(
        playlist_sync_id != 0,
        "playlist sync_id must be non-zero (only PC-synced playlists can be deleted)"
    );

    run_media_metadata_mutation(
        udid,
        MediaKind::Music,
        host_name,
        "playlist deletion",
        |next_anchor, db_info| {
            let info = db_info.context("db_info missing for playlist deletion")?;
            encode_playlist_delete_plist(next_anchor, info, playlist_sync_id)
        },
    )
    .await?;

    Ok(PlaylistMutationReport {
        operation: "delete_playlist".into(),
        pid: playlist_sync_id,
        name: None,
        track_count: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_insert_update_and_delete_playlist_plists() {
        let insert_bytes = encode_playlist_upsert_plist(
            "insert_playlist",
            42,
            (100, 200),
            999,
            "Roadtrip",
            &[11, 22, 33],
        )
        .unwrap();
        let insert_val: Value = plist::from_bytes(&insert_bytes).unwrap();
        let ops = insert_val
            .as_dictionary()
            .unwrap()
            .get("operations")
            .unwrap()
            .as_array()
            .unwrap();
        assert_eq!(ops.len(), 2);
        let op1 = ops[1].as_dictionary().unwrap();
        assert_eq!(op1.get("operation").unwrap().as_string(), Some("insert_playlist"));
        assert_eq!(op1.get("pid").unwrap().as_signed_integer(), Some(999));
        assert_eq!(
            op1.get("container")
                .unwrap()
                .as_dictionary()
                .unwrap()
                .get("name")
                .unwrap()
                .as_string(),
            Some("Roadtrip")
        );
        assert_eq!(
            op1.get("item_to_container").unwrap().as_array().unwrap().len(),
            3
        );

        let del_bytes = encode_playlist_delete_plist(43, (100, 200), 999).unwrap();
        let del_val: Value = plist::from_bytes(&del_bytes).unwrap();
        let del_ops = del_val
            .as_dictionary()
            .unwrap()
            .get("operations")
            .unwrap()
            .as_array()
            .unwrap();
        assert_eq!(
            del_ops[1]
                .as_dictionary()
                .unwrap()
                .get("operation")
                .unwrap()
                .as_string(),
            Some("delete_playlist")
        );
    }
}
