//! Read-only MediaLibrary.sqlitedb (+ -wal) & Ringtones queries over AFC.

use crate::afc_io::{MAX_DB_BYTES, connect_afc, read_file_if_present};
use anyhow::{Context, Result};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MediaItemEntry {
    pub pid: i64,
    pub track_id_hex: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub genre: String,
    pub disc_number: u32,
    pub track_number: u32,
    pub total_time_ms: u64,
    pub file_size: u64,
    pub location: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artwork_path: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct AlbumGroup {
    pub album: String,
    pub track_count: usize,
    pub total_bytes: u64,
    pub total_time_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artwork_path: Option<String>,
    pub pids: Vec<i64>,
    pub track_ids_hex: Vec<String>,
    pub tracks: Vec<MediaItemEntry>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ArtistGroup {
    pub artist: String,
    pub album_count: usize,
    pub track_count: usize,
    pub total_bytes: u64,
    pub albums: Vec<AlbumGroup>,
}

#[derive(Clone, Debug, Serialize)]
pub struct MusicLibrary {
    pub matched_tracks: usize,
    pub artist_count: usize,
    pub album_count: usize,
    pub total_bytes: u64,
    pub artists: Vec<ArtistGroup>,
    pub tracks: Vec<MediaItemEntry>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct MusicLibraryStats {
    pub tracks: usize,
    pub albums: usize,
    pub artists: usize,
    pub duration_ms: u64,
    pub total_bytes: u64,
}

impl MusicLibrary {
    pub fn stats(&self) -> MusicLibraryStats {
        let duration_ms = self
            .artists
            .iter()
            .flat_map(|a| &a.albums)
            .map(|al| al.total_time_ms)
            .sum();
        MusicLibraryStats {
            tracks: self.matched_tracks,
            albums: self.album_count,
            artists: self.artist_count,
            duration_ms,
            total_bytes: self.total_bytes,
        }
    }
}

pub async fn music_stats(udid: Option<&str>) -> Result<MusicLibraryStats> {
    let lib = list_music(udid).await?;
    Ok(lib.stats())
}

#[derive(Clone, Debug, Serialize)]
pub struct CollectionGroup {
    pub album: String,
    pub artist: String,
    pub item_count: usize,
    pub total_time_ms: u64,
    pub total_size: u64,
    pub pids: Vec<i64>,
    pub items: Vec<MediaItemEntry>,
}

#[derive(Clone, Debug, Serialize)]
pub struct GroupedMediaListing {
    pub kind: &'static str,
    pub count: usize,
    pub group_count: usize,
    pub total_bytes: u64,
    pub groups: Vec<CollectionGroup>,
    pub items: Vec<MediaItemEntry>,
}

pub(crate) async fn with_copied_media_db<T, F>(udid: Option<&str>, f: F) -> Result<Option<T>>
where
    F: FnOnce(&Connection) -> Result<T>,
{
    let mut afc = connect_afc(udid).await?;
    let Some(db_bytes) = read_file_if_present(
        &mut afc,
        "/iTunes_Control/iTunes/MediaLibrary.sqlitedb",
        MAX_DB_BYTES,
    )
    .await?
    else {
        return Ok(None);
    };

    let tmp_dir = std::env::temp_dir().join(format!(
        "litunes-medialib-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    std::fs::create_dir_all(&tmp_dir)?;
    let db_path = tmp_dir.join("MediaLibrary.sqlitedb");
    std::fs::write(&db_path, &db_bytes)?;

    for suffix in ["-wal", "-shm"] {
        let remote = format!("/iTunes_Control/iTunes/MediaLibrary.sqlitedb{suffix}");
        if let Ok(Some(extra)) = read_file_if_present(&mut afc, &remote, MAX_DB_BYTES).await {
            let _ = std::fs::write(tmp_dir.join(format!("MediaLibrary.sqlitedb{suffix}")), extra);
        }
    }

    let res = (|| -> Result<T> {
        let conn = Connection::open_with_flags(
            &db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .context("opening MediaLibrary.sqlitedb")?;
        f(&conn)
    })();
    let _ = std::fs::remove_dir_all(&tmp_dir);
    res.map(Some)
}

fn has_table(conn: &Connection, table: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1",
        [table],
        |_| Ok(()),
    )
    .is_ok()
}

fn query_by_media_types(conn: &Connection, types_sql: &str) -> Result<Vec<MediaItemEntry>> {
    let artwork_col = if has_table(conn, "artwork_token") && has_table(conn, "artwork") {
        "(SELECT a.relative_path FROM artwork_token t JOIN artwork a ON a.artwork_token = t.artwork_token WHERE t.entity_pid = i.item_pid AND t.artwork_type = 1 LIMIT 1)"
    } else {
        "NULL"
    };
    let sql = format!(
        "SELECT COALESCE(NULLIF(s.sync_id, 0), i.item_pid),
                COALESCE(e.title, ''),
                COALESCE(ia.item_artist, ''),
                COALESCE(al.album, ''),
                COALESCE(g.genre, ''),
                COALESCE(i.disc_number, 0),
                COALESCE(i.track_number, 0),
                CAST(COALESCE(e.total_time_ms, 0) AS INTEGER),
                COALESCE(e.file_size, 0),
                COALESCE(b.path, ''),
                COALESCE(e.location, ''),
                {artwork_col}
         FROM item i
         JOIN item_store s USING(item_pid)
         JOIN item_extra e USING(item_pid)
         LEFT JOIN item_artist ia USING(item_artist_pid)
         LEFT JOIN album al USING(album_pid)
         LEFT JOIN genre g USING(genre_id)
         LEFT JOIN base_location b ON i.base_location_id = b.base_location_id
         WHERE i.media_type IN ({types_sql})
         ORDER BY COALESCE(ia.item_artist, ''), COALESCE(al.album, ''), COALESCE(i.disc_number, 0), COALESCE(i.track_number, 0), COALESCE(e.title, '')"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |row| {
        let pid: i64 = row.get(0)?;
        let base_path: String = row.get(9)?;
        let leaf: String = row.get(10)?;
        let art_rel: Option<String> = row.get(11)?;
        let location = if leaf.is_empty() {
            String::new()
        } else if base_path.is_empty() {
            format!("/iTunes_Control/Music/{leaf}")
        } else {
            format!(
                "/{}/{}",
                base_path.trim_matches('/'),
                leaf.trim_start_matches('/')
            )
        };
        let artwork_path = art_rel
            .map(|r| r.trim().to_string())
            .filter(|r| !r.is_empty())
            .map(|r| {
                format!(
                    "/iTunes_Control/iTunes/Artwork/Originals/{}",
                    r.trim_start_matches('/')
                )
            });
        Ok(MediaItemEntry {
            pid,
            track_id_hex: format!("{:016x}", pid as u64),
            title: row.get(1)?,
            artist: row.get(2)?,
            album: row.get(3)?,
            genre: row.get(4)?,
            disc_number: row.get::<_, i64>(5)?.max(0) as u32,
            track_number: row.get::<_, i64>(6)?.max(0) as u32,
            total_time_ms: row.get::<_, i64>(7)?.max(0) as u64,
            file_size: row.get::<_, i64>(8)?.max(0) as u64,
            location,
            artwork_path,
        })
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

/// List Music (`media_type = 8`), grouped as `Artist -> Album -> Tracks`.
pub async fn list_music(udid: Option<&str>) -> Result<MusicLibrary> {
    let tracks = with_copied_media_db(udid, |conn| query_by_media_types(conn, "8"))
        .await?
        .unwrap_or_default();

    let mut grouped: BTreeMap<String, BTreeMap<String, Vec<MediaItemEntry>>> = BTreeMap::new();
    let mut total_bytes = 0u64;
    for t in &tracks {
        total_bytes += t.file_size;
        grouped
            .entry(t.artist.clone())
            .or_default()
            .entry(t.album.clone())
            .or_default()
            .push(t.clone());
    }

    let mut album_count = 0usize;
    let artists: Vec<ArtistGroup> = grouped
        .into_iter()
        .map(|(artist, albums_map)| {
            let mut artist_tracks = 0usize;
            let mut artist_bytes = 0u64;
            let albums: Vec<AlbumGroup> = albums_map
                .into_iter()
                .map(|(album, mut album_tracks)| {
                    album_tracks.sort_by_key(|t| (t.disc_number, t.track_number, t.title.clone()));
                    let track_count = album_tracks.len();
                    let bytes: u64 = album_tracks.iter().map(|t| t.file_size).sum();
                    let time_ms: u64 = album_tracks.iter().map(|t| t.total_time_ms).sum();
                    let artwork_path = album_tracks
                        .iter()
                        .find_map(|t| t.artwork_path.clone());
                    let pids = album_tracks.iter().map(|t| t.pid).collect();
                    let track_ids_hex = album_tracks.iter().map(|t| t.track_id_hex.clone()).collect();
                    artist_tracks += track_count;
                    artist_bytes += bytes;
                    album_count += 1;
                    AlbumGroup {
                        album,
                        track_count,
                        total_bytes: bytes,
                        total_time_ms: time_ms,
                        artwork_path,
                        pids,
                        track_ids_hex,
                        tracks: album_tracks,
                    }
                })
                .collect();
            ArtistGroup {
                artist,
                album_count: albums.len(),
                track_count: artist_tracks,
                total_bytes: artist_bytes,
                albums,
            }
        })
        .collect();

    Ok(MusicLibrary {
        matched_tracks: tracks.len(),
        artist_count: artists.len(),
        album_count,
        total_bytes,
        artists,
        tracks,
    })
}

async fn list_grouped_media(
    udid: Option<&str>,
    kind: &'static str,
    types_sql: &str,
) -> Result<GroupedMediaListing> {
    let items = with_copied_media_db(udid, |conn| query_by_media_types(conn, types_sql))
        .await?
        .unwrap_or_default();

    let mut grouped: BTreeMap<(String, String), Vec<MediaItemEntry>> = BTreeMap::new();
    let mut total_bytes = 0u64;
    for item in &items {
        total_bytes += item.file_size;
        grouped
            .entry((item.album.clone(), item.artist.clone()))
            .or_default()
            .push(item.clone());
    }

    let groups: Vec<CollectionGroup> = grouped
        .into_iter()
        .map(|((album, artist), mut group_items)| {
            group_items.sort_by_key(|i| (i.track_number, i.title.clone()));
            let total_time_ms = group_items.iter().map(|i| i.total_time_ms).sum();
            let total_size = group_items.iter().map(|i| i.file_size).sum();
            let pids = group_items.iter().map(|i| i.pid).collect();
            CollectionGroup {
                album,
                artist,
                item_count: group_items.len(),
                total_time_ms,
                total_size,
                pids,
                items: group_items,
            }
        })
        .collect();

    Ok(GroupedMediaListing {
        kind,
        count: items.len(),
        group_count: groups.len(),
        total_bytes,
        groups,
        items,
    })
}

pub async fn list_audiobooks(udid: Option<&str>) -> Result<GroupedMediaListing> {
    list_grouped_media(udid, "audiobook", "2").await
}

pub async fn list_movies(udid: Option<&str>) -> Result<GroupedMediaListing> {
    list_grouped_media(udid, "movie", "32, 2048").await
}

pub async fn list_podcasts(udid: Option<&str>) -> Result<GroupedMediaListing> {
    list_grouped_media(udid, "podcast", "4").await
}

/// List Ringtones from `/iTunes_Control/Ringtones/Ringtones.plist` (or directory fallback).
pub async fn list_ringtones(udid: Option<&str>) -> Result<GroupedMediaListing> {
    let mut afc = connect_afc(udid).await?;
    let mut items = Vec::new();
    let mut total_bytes = 0u64;

    if let Some(bytes) =
        read_file_if_present(&mut afc, "/iTunes_Control/Ringtones/Ringtones.plist", MAX_DB_BYTES)
            .await?
        && let Ok(val) = plist::from_bytes::<plist::Value>(&bytes)
        && let Some(ringtones) = val
            .as_dictionary()
            .and_then(|d| d.get("Ringtones"))
            .and_then(|v| v.as_dictionary())
    {
        for (filename, entry_val) in ringtones {
            let Some(dict) = entry_val.as_dictionary() else {
                continue;
            };
            let pid = dict
                .get("GUID")
                .or_else(|| dict.get("PID"))
                .and_then(|v| v.as_signed_integer())
                .unwrap_or(0);
            let name = dict
                .get("Name")
                .and_then(|v| v.as_string())
                .unwrap_or(filename)
                .to_string();
            let total_time_ms = dict
                .get("Total Time")
                .and_then(|v| v.as_unsigned_integer())
                .unwrap_or(0);
            let location = format!("/iTunes_Control/Ringtones/{filename}");
            let file_size = afc
                .get_file_info(&location)
                .await
                .map(|i| i.size as u64)
                .unwrap_or(0);
            total_bytes += file_size;
            items.push(MediaItemEntry {
                pid,
                track_id_hex: format!("{:016x}", pid as u64),
                title: name,
                artist: String::new(),
                album: String::new(),
                genre: "Ringtone".into(),
                disc_number: 0,
                track_number: 0,
                total_time_ms,
                file_size,
                location,
                artwork_path: None,
            });
        }
    } else if let Ok(names) = afc.list_dir("/iTunes_Control/Ringtones").await {
        for name in names {
            let path = PathBuf::from(&name);
            let is_tone = path
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("m4r"));
            if !is_tone {
                continue;
            }
            let location = format!("/iTunes_Control/Ringtones/{name}");
            let file_size = afc
                .get_file_info(&location)
                .await
                .map(|i| i.size as u64)
                .unwrap_or(0);
            total_bytes += file_size;
            items.push(MediaItemEntry {
                pid: 0,
                track_id_hex: "0000000000000000".into(),
                title: path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(&name)
                    .to_string(),
                artist: String::new(),
                album: String::new(),
                genre: "Ringtone".into(),
                disc_number: 0,
                track_number: 0,
                total_time_ms: 0,
                file_size,
                location,
                artwork_path: None,
            });
        }
    }

    items.sort_by(|a, b| a.title.cmp(&b.title));
    Ok(GroupedMediaListing {
        kind: "ringtone",
        count: items.len(),
        group_count: 0,
        total_bytes,
        groups: Vec::new(),
        items,
    })
}
