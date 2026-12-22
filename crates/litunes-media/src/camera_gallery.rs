// SPDX-License-Identifier: GPL-3.0-or-later
//! Read-only iOS Camera Roll gallery albums powered by `/PhotoData/Photos.sqlite` (+ WAL/SHM)
//! with automatic schema detection across iOS 13–27+ (`ZASSET` / `ZGENERICASSET` and dynamic
//! `Z_<N>ASSETS` album join tables) and graceful `/DCIM` fallback.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;

use crate::afc_io::{MAX_DB_BYTES, connect_afc, list_dcim, read_file_if_present};

/// One Camera Roll gallery album (built-in smart album or user/app album from `ZGENERICALBUM`).
#[derive(Clone, Debug, Serialize)]
pub struct CameraAlbum {
    pub id: String,
    pub name: String,
    /// `"smart"` (Recents / Favorites / Videos / Hidden / Recently Deleted) or `"user"`.
    pub kind: String,
    pub count: usize,
    pub items: Vec<CameraGalleryItem>,
}

/// One photo or video entry inside a [`CameraAlbum`].
#[derive(Clone, Debug, Serialize)]
pub struct CameraGalleryItem {
    pub id: String,
    pub filename: String,
    pub directory: String,
    pub afc_path: String,
    /// `"photo"` or `"video"`.
    pub media_type: String,
    pub is_favorite: bool,
    pub is_hidden: bool,
    pub is_trashed: bool,
    pub created_at: Option<String>,
    pub size_bytes: Option<u64>,
}

/// Full Camera Roll gallery overview returned by [`list_camera_gallery`].
#[derive(Clone, Debug, Serialize)]
pub struct CameraGalleryListing {
    pub source: String,
    pub icloud_photos_active: bool,
    pub album_count: usize,
    pub total_items: usize,
    pub albums: Vec<CameraAlbum>,
}

/// Summary view (albums without embedded item vectors) for compact CLI output.
#[derive(Clone, Debug, Serialize)]
pub struct CameraAlbumSummary {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub count: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct CameraAlbumsOverview {
    pub source: String,
    pub icloud_photos_active: bool,
    pub album_count: usize,
    pub total_items: usize,
    pub albums: Vec<CameraAlbumSummary>,
}

impl CameraGalleryListing {
    pub fn to_overview(&self) -> CameraAlbumsOverview {
        CameraAlbumsOverview {
            source: self.source.clone(),
            icloud_photos_active: self.icloud_photos_active,
            album_count: self.album_count,
            total_items: self.total_items,
            albums: self
                .albums
                .iter()
                .map(|a| CameraAlbumSummary {
                    id: a.id.clone(),
                    name: a.name.clone(),
                    kind: a.kind.clone(),
                    count: a.count,
                })
                .collect(),
        }
    }

    pub fn find_album(&self, query: &str) -> Option<&CameraAlbum> {
        let q = query.trim();
        self.albums
            .iter()
            .find(|a| a.id.eq_ignore_ascii_case(q) || a.name.eq_ignore_ascii_case(q))
    }
}

struct TempDirGuard(PathBuf);
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Convert Apple CoreData epoch seconds (`2001-01-01 00:00:00 UTC`) into `YYYY-MM-DD HH:MM` UTC.
pub(crate) fn format_apple_timestamp(apple_secs: f64) -> Option<String> {
    if !apple_secs.is_finite() || apple_secs <= 0.0 {
        return None;
    }
    // 2001-01-01T00:00:00Z in Unix seconds
    const APPLE_TO_UNIX: i64 = 978_307_200;
    let unix = APPLE_TO_UNIX.checked_add(apple_secs as i64)?;
    if unix < 0 {
        return None;
    }
    let days = unix.div_euclid(86_400);
    let rem = unix.rem_euclid(86_400);
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;
    // Howard Hinnant civil-from-days algorithm
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    Some(format!("{year:04}-{m:02}-{d:02} {hour:02}:{minute:02}"))
}

#[derive(Debug)]
struct RawAssetRow {
    pk: i64,
    directory: String,
    filename: String,
    is_video: bool,
    is_favorite: bool,
    is_hidden: bool,
    is_trashed: bool,
    is_visible: bool,
    created_at: Option<String>,
}

fn table_exists(con: &Connection, name: &str) -> bool {
    con.query_row(
        "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1 LIMIT 1",
        [name],
        |_| Ok(()),
    )
    .is_ok()
}

fn table_columns(con: &Connection, table: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    let sql = format!("PRAGMA table_info({table})");
    if let Ok(mut stmt) = con.prepare(&sql)
        && let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(1))
    {
        for col in rows.flatten() {
            out.insert(col.to_ascii_uppercase());
        }
    }
    out
}

/// Detect `(join_table, album_fk_col, asset_fk_col)` dynamically (e.g. `Z_35ASSETS`, `Z_35ALBUMS`, `Z_3ASSETS`).
fn detect_album_asset_join(con: &Connection) -> Option<(String, String, String)> {
    let mut stmt = con
        .prepare(
            "SELECT name FROM sqlite_master WHERE type='table' AND name GLOB 'Z_[0-9]*ASSETS' ORDER BY name",
        )
        .ok()?;
    let tables: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .ok()?
        .flatten()
        .collect();
    for tbl in tables {
        let cols = table_columns(con, &tbl);
        let album_col = cols
            .iter()
            .find(|c| c.starts_with("Z_") && c.ends_with("ALBUMS"))
            .cloned();
        let asset_col = cols
            .iter()
            .find(|c| c.starts_with("Z_") && c.ends_with("ASSETS") && !c.contains("FOK"))
            .cloned();
        if let (Some(ac), Some(sc)) = (album_col, asset_col) {
            return Some((tbl, ac, sc));
        }
    }
    None
}

fn build_item(row: &RawAssetRow, size_map: &HashMap<String, u64>) -> CameraGalleryItem {
    let dir_trimmed = row.directory.trim_matches('/');
    let afc_path = if dir_trimmed.is_empty() {
        format!("/{}", row.filename)
    } else {
        format!("/{dir_trimmed}/{}", row.filename)
    };
    let size_bytes = size_map
        .get(&afc_path.to_ascii_lowercase())
        .copied();
    CameraGalleryItem {
        id: afc_path.clone(),
        filename: row.filename.clone(),
        directory: dir_trimmed.to_string(),
        afc_path,
        media_type: if row.is_video { "video" } else { "photo" }.to_string(),
        is_favorite: row.is_favorite,
        is_hidden: row.is_hidden,
        is_trashed: row.is_trashed,
        created_at: row.created_at.clone(),
        size_bytes,
    }
}

/// Parse an extracted `Photos.sqlite` file into Camera Roll smart albums + user albums.
pub fn parse_photos_sqlite_gallery(
    db_path: &Path,
    size_map: &HashMap<String, u64>,
    icloud_photos_active: bool,
) -> Result<CameraGalleryListing> {
    let con = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .with_context(|| format!("opening {}", db_path.display()))?;

    let asset_table = if table_exists(&con, "ZASSET") {
        "ZASSET"
    } else if table_exists(&con, "ZGENERICASSET") {
        "ZGENERICASSET"
    } else {
        anyhow::bail!("Photos.sqlite missing ZASSET/ZGENERICASSET table");
    };

    let cols = table_columns(&con, asset_table);
    let sel_kind = if cols.contains("ZKIND") { "COALESCE(ZKIND, 0)" } else { "0" };
    let sel_fav = if cols.contains("ZFAVORITE") { "COALESCE(ZFAVORITE, 0)" } else { "0" };
    let sel_hidden = if cols.contains("ZHIDDEN") { "COALESCE(ZHIDDEN, 0)" } else { "0" };
    let sel_trashed = if cols.contains("ZTRASHEDSTATE") { "COALESCE(ZTRASHEDSTATE, 0)" } else { "0" };
    let sel_vis = if cols.contains("ZVISIBILITYSTATE") { "COALESCE(ZVISIBILITYSTATE, 0)" } else { "0" };
    let sel_date = if cols.contains("ZDATECREATED") { "ZDATECREATED" } else { "NULL" };

    let sql = format!(
        "SELECT Z_PK, COALESCE(ZDIRECTORY, ''), COALESCE(ZFILENAME, ''), \
                {sel_kind}, {sel_fav}, {sel_hidden}, {sel_trashed}, {sel_vis}, {sel_date} \
         FROM {asset_table} \
         WHERE ZFILENAME IS NOT NULL AND ZFILENAME != '' \
         ORDER BY COALESCE({sel_date}, 0) DESC, Z_PK DESC"
    );

    let mut stmt = con.prepare(&sql)?;
    let raw_rows: Vec<RawAssetRow> = stmt
        .query_map([], |r| {
            let dir: String = r.get(1)?;
            let fname: String = r.get(2)?;
            let kind: i64 = r.get(3)?;
            let fav: i64 = r.get(4)?;
            let hidden: i64 = r.get(5)?;
            let trashed: i64 = r.get(6)?;
            let vis: i64 = r.get(7)?;
            let date_opt: Option<f64> = r.get(8)?;
            Ok(RawAssetRow {
                pk: r.get(0)?,
                directory: dir,
                filename: fname,
                is_video: kind == 1,
                is_favorite: fav != 0,
                is_hidden: hidden != 0,
                is_trashed: trashed != 0,
                is_visible: vis == 0,
                created_at: date_opt.and_then(format_apple_timestamp),
            })
        })?
        .flatten()
        // Exclude PC-synced photos (managed separately in Synced Photos)
        .filter(|r| !r.directory.to_ascii_lowercase().starts_with("photodata/sync"))
        .collect();

    let mut by_pk: HashMap<i64, CameraGalleryItem> = HashMap::with_capacity(raw_rows.len());
    let mut recents = Vec::new();
    let mut favorites = Vec::new();
    let mut videos = Vec::new();
    let mut hidden = Vec::new();
    let mut recently_deleted = Vec::new();

    for row in &raw_rows {
        let item = build_item(row, size_map);
        by_pk.insert(row.pk, item.clone());

        if row.is_trashed {
            recently_deleted.push(item);
        } else if row.is_hidden {
            hidden.push(item);
        } else if row.is_visible {
            if row.is_favorite {
                favorites.push(item.clone());
            }
            if row.is_video {
                videos.push(item.clone());
            }
            recents.push(item);
        }
    }

    let total_items = recents.len();
    let mut albums = vec![
        CameraAlbum {
            id: "recents".to_string(),
            name: "Recents".to_string(),
            kind: "smart".to_string(),
            count: recents.len(),
            items: recents,
        },
        CameraAlbum {
            id: "favorites".to_string(),
            name: "Favorites".to_string(),
            kind: "smart".to_string(),
            count: favorites.len(),
            items: favorites,
        },
        CameraAlbum {
            id: "videos".to_string(),
            name: "Videos".to_string(),
            kind: "smart".to_string(),
            count: videos.len(),
            items: videos,
        },
        CameraAlbum {
            id: "hidden".to_string(),
            name: "Hidden".to_string(),
            kind: "smart".to_string(),
            count: hidden.len(),
            items: hidden,
        },
        CameraAlbum {
            id: "recently_deleted".to_string(),
            name: "Recently Deleted".to_string(),
            kind: "smart".to_string(),
            count: recently_deleted.len(),
            items: recently_deleted,
        },
    ];

    // User & app-created albums from ZGENERICALBUM (ZKIND = 2; excludes synced ZKIND = 1550).
    if table_exists(&con, "ZGENERICALBUM")
        && let Some((join_tbl, album_col, asset_col)) = detect_album_asset_join(&con)
    {
        let album_cols = table_columns(&con, "ZGENERICALBUM");
        let trash_filter = if album_cols.contains("ZTRASHEDSTATE") {
            "AND COALESCE(ZTRASHEDSTATE, 0) = 0"
        } else {
            ""
        };
        let album_sql = format!(
            "SELECT Z_PK, ZTITLE FROM ZGENERICALBUM \
             WHERE ZKIND = 2 AND ZTITLE IS NOT NULL AND TRIM(ZTITLE) != '' {trash_filter} \
             ORDER BY ZTITLE COLLATE NOCASE ASC"
        );
        if let Ok(mut astmt) = con.prepare(&album_sql)
            && let Ok(arows) = astmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
        {
            let join_sql = format!("SELECT {asset_col} FROM {join_tbl} WHERE {album_col} = ?1");
            for (alb_pk, title) in arows.flatten() {
                let mut items = Vec::new();
                if let Ok(mut jstmt) = con.prepare(&join_sql)
                    && let Ok(jrows) = jstmt.query_map([alb_pk], |r| r.get::<_, i64>(0))
                {
                    for asset_pk in jrows.flatten() {
                        if let Some(it) = by_pk.get(&asset_pk)
                            && !it.is_trashed
                        {
                            items.push(it.clone());
                        }
                    }
                }
                if !items.is_empty() {
                    // Sort newest-first by created_at
                    items.sort_by(|a, b| b.created_at.cmp(&a.created_at));
                    albums.push(CameraAlbum {
                        id: format!("album:{alb_pk}"),
                        name: title,
                        kind: "user".to_string(),
                        count: items.len(),
                        items,
                    });
                }
            }
        }
    }

    let album_count = albums.len();
    Ok(CameraGalleryListing {
        source: "photos_sqlite".to_string(),
        icloud_photos_active,
        album_count,
        total_items,
        albums,
    })
}

/// Load iPhone Camera Roll albums (`Recents`, `Favorites`, `Videos`, `Hidden`, `Recently Deleted`,
/// plus user/app albums) from `/PhotoData/Photos.sqlite` (+ WAL/SHM) over AFC, enriched with
/// `/DCIM` byte sizes and falling back cleanly to raw `/DCIM` if `Photos.sqlite` is unavailable.
pub async fn list_camera_gallery(udid: Option<&str>) -> Result<CameraGalleryListing> {
    let dcim = list_dcim(udid).await?;
    let mut size_map: HashMap<String, u64> = HashMap::with_capacity(dcim.files.len());
    for f in &dcim.files {
        size_map.insert(f.path.to_ascii_lowercase(), f.size);
    }

    let mut afc = connect_afc(udid).await?;
    if let Ok(Some(db_bytes)) =
        read_file_if_present(&mut afc, "/PhotoData/Photos.sqlite", MAX_DB_BYTES).await
    {
        let tmp_dir = std::env::temp_dir().join(format!(
            "litunes_photos_gallery_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _guard = TempDirGuard(tmp_dir.clone());
        if std::fs::create_dir_all(&tmp_dir).is_ok() {
            let db_path = tmp_dir.join("Photos.sqlite");
            if std::fs::write(&db_path, &db_bytes).is_ok() {
                if let Ok(Some(wal)) =
                    read_file_if_present(&mut afc, "/PhotoData/Photos.sqlite-wal", MAX_DB_BYTES)
                        .await
                {
                    let _ = std::fs::write(tmp_dir.join("Photos.sqlite-wal"), &wal);
                }
                if let Ok(Some(shm)) =
                    read_file_if_present(&mut afc, "/PhotoData/Photos.sqlite-shm", 16 * 1024 * 1024)
                        .await
                {
                    let _ = std::fs::write(tmp_dir.join("Photos.sqlite-shm"), &shm);
                }
                if let Ok(listing) =
                    parse_photos_sqlite_gallery(&db_path, &size_map, dcim.icloud_photos_active)
                {
                    return Ok(listing);
                }
            }
        }
    }

    // Fallback: raw /DCIM listing as a single Recents album.
    let items: Vec<CameraGalleryItem> = dcim
        .files
        .into_iter()
        .map(|f| {
            let is_video = matches!(f.extension.as_str(), "mov" | "mp4" | "m4v" | "avi");
            CameraGalleryItem {
                id: f.path.clone(),
                filename: f.name,
                directory: format!("DCIM/{}", f.folder),
                afc_path: f.path,
                media_type: if is_video { "video" } else { "photo" }.to_string(),
                is_favorite: false,
                is_hidden: false,
                is_trashed: false,
                created_at: None,
                size_bytes: Some(f.size),
            }
        })
        .collect();
    let total_items = items.len();
    Ok(CameraGalleryListing {
        source: "dcim_fallback".to_string(),
        icloud_photos_active: dcim.icloud_photos_active,
        album_count: 1,
        total_items,
        albums: vec![CameraAlbum {
            id: "recents".to_string(),
            name: "Recents (DCIM)".to_string(),
            kind: "smart".to_string(),
            count: total_items,
            items,
        }],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_timestamp_formats_known_epoch() {
        // 2001-01-01 00:00:00 UTC + 86400s = 2001-01-02 00:00
        assert_eq!(
            format_apple_timestamp(86_400.0).as_deref(),
            Some("2001-01-02 00:00")
        );
        assert_eq!(format_apple_timestamp(0.0), None);
    }

    #[test]
    fn parses_ios27_zasset_smart_and_user_albums_and_excludes_synced() {
        let dir = std::env::temp_dir().join(format!("litunes_cam_gal_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("Photos.sqlite");
        let con = Connection::open(&db).unwrap();
        con.execute_batch(
            "CREATE TABLE ZASSET (
                Z_PK INTEGER PRIMARY KEY,
                ZDIRECTORY TEXT,
                ZFILENAME TEXT,
                ZKIND INTEGER,
                ZFAVORITE INTEGER,
                ZHIDDEN INTEGER,
                ZTRASHEDSTATE INTEGER,
                ZVISIBILITYSTATE INTEGER,
                ZDATECREATED REAL
            );
            CREATE TABLE ZGENERICALBUM (
                Z_PK INTEGER PRIMARY KEY,
                ZKIND INTEGER,
                ZTITLE TEXT,
                ZTRASHEDSTATE INTEGER
            );
            CREATE TABLE Z_35ASSETS (
                Z_35ALBUMS INTEGER,
                Z_3ASSETS INTEGER,
                Z_FOK_3ASSETS INTEGER
            );
            INSERT INTO ZASSET VALUES
                (1, 'DCIM/100APPLE', 'IMG_0001.HEIC', 0, 1, 0, 0, 0, 818755328.0),
                (2, 'DCIM/100APPLE', 'IMG_0002.MOV',  1, 0, 0, 0, 0, 818759059.0),
                (3, 'DCIM/100APPLE', 'IMG_0003.JPG',  0, 0, 1, 0, 0, 818760000.0),
                (4, 'DCIM/100APPLE', 'IMG_0004.JPG',  0, 0, 0, 1, 0, 818761000.0),
                (5, 'PhotoData/Sync/100SYNCD', 'SYNC_01.JPG', 0, 1, 0, 0, 0, 818762000.0);
            INSERT INTO ZGENERICALBUM VALUES
                (10, 2, 'WhatsApp', 0),
                (11, 1550, 'LiTunesSynced', 0);
            INSERT INTO Z_35ASSETS VALUES (10, 1, 0), (11, 5, 0);",
        )
        .unwrap();
        drop(con);

        let mut sizes = HashMap::new();
        sizes.insert("/dcim/100apple/img_0001.heic".to_string(), 1_234_567);

        let gal = parse_photos_sqlite_gallery(&db, &sizes, true).unwrap();
        assert_eq!(gal.source, "photos_sqlite");
        assert!(gal.icloud_photos_active);
        assert_eq!(gal.find_album("recents").unwrap().count, 2);
        assert_eq!(gal.find_album("favorites").unwrap().count, 1);
        assert_eq!(
            gal.find_album("favorites").unwrap().items[0].size_bytes,
            Some(1_234_567)
        );
        assert_eq!(gal.find_album("videos").unwrap().count, 1);
        assert_eq!(gal.find_album("hidden").unwrap().count, 1);
        assert_eq!(gal.find_album("recently_deleted").unwrap().count, 1);
        assert_eq!(gal.find_album("WhatsApp").unwrap().count, 1);
        assert!(gal.find_album("LiTunesSynced").is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
