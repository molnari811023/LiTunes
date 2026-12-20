//! Read-back verification of Media writes.
//!
//! `SyncFinished` only means the ATC session closed; it does not prove that the
//! phone inserted the catalogue row, copied the audio file or registered the
//! cover. This module reads `MediaLibrary.sqlitedb` back (plus AFC file stats)
//! and checks what the phone actually holds.
//!
//! Two entry points:
//!
//! - [`verify_written_items`] checks the PIDs an `add` just sent, polling the
//!   database because the phone may still be committing when it answers
//!   `SyncFinished`;
//! - [`audit_media_category`] walks every item of a category, which is how an
//!   existing library (for example a large first upload) can be checked.

use crate::MediaKind;
use crate::atc::with_media_db_ro;
use anyhow::{Context, Result, bail};
use idevice::afc::{AfcClient, errors::AfcError};
use idevice::{IdeviceError, IdeviceService};
use litunes_core::connect_provider;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

const VERIFY_ATTEMPTS: usize = 6;
const VERIFY_FIRST_PAUSE: Duration = Duration::from_millis(150);
const VERIFY_MAX_PAUSE: Duration = Duration::from_millis(1600);

/// One item an `add` sent, with the local size and whether it carried a cover.
#[derive(Clone, Debug)]
pub struct ExpectedMediaItem {
    pub pid: i64,
    pub expected_size: u64,
    pub has_cover: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct VerifyItemReport {
    pub pid: i64,
    pub track_id_hex: String,
    pub title: String,
    pub location: String,
    pub db_size: u64,
    pub actual_size: Option<u64>,
    pub row_present: bool,
    pub file_present: bool,
    pub size_matches: bool,
    pub cover_expected: bool,
    pub cover_registered: bool,
    pub cover_file_present: Option<bool>,
    pub ok: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct MediaVerifyReport {
    pub kind: String,
    pub checked: usize,
    pub ok_count: usize,
    pub missing_rows: usize,
    pub missing_files: usize,
    pub size_mismatches: usize,
    pub cover_missing: usize,
    pub all_ok: bool,
    pub items: Vec<VerifyItemReport>,
}

#[derive(Clone, Debug)]
struct CatalogueRow {
    title: String,
    location: String,
    db_size: u64,
    cover_relative: Option<String>,
}

fn media_types_sql(kind: MediaKind) -> Result<&'static str> {
    match kind {
        MediaKind::Music => Ok("8"),
        MediaKind::Audiobook => Ok("2"),
        MediaKind::Podcast => Ok("4"),
        MediaKind::Movie => Ok("32, 2048"),
        MediaKind::Ringtone => bail!(
            "ringtone verification is not available: ringtones use Ringtones.plist, not MediaLibrary.sqlitedb"
        ),
        other => bail!("{other:?} does not use the ATC Media catalogue"),
    }
}

fn kind_label(kind: MediaKind) -> String {
    match kind {
        MediaKind::Music => "music".to_string(),
        MediaKind::Audiobook => "audiobook".to_string(),
        MediaKind::Podcast => "podcast".to_string(),
        MediaKind::Movie => "movie".to_string(),
        MediaKind::Ringtone => "ringtone".to_string(),
        other => format!("{other:?}"),
    }
}

fn location_path(base: &str, leaf: &str) -> String {
    if leaf.is_empty() {
        String::new()
    } else if base.is_empty() {
        format!("/iTunes_Control/Music/{leaf}")
    } else {
        format!(
            "/{}/{}",
            base.trim_matches('/'),
            leaf.trim_start_matches('/')
        )
    }
}

async fn read_catalogue(
    afc: &mut AfcClient,
    kind: MediaKind,
    wanted: Option<&HashSet<i64>>,
) -> Result<HashMap<i64, CatalogueRow>> {
    let types = media_types_sql(kind)?;
    let sql = format!(
        "SELECT i.item_pid,
                COALESCE(NULLIF(s.sync_id, 0), i.item_pid),
                COALESCE(e.title, ''),
                COALESCE(b.path, ''),
                COALESCE(e.location, ''),
                COALESCE(e.file_size, 0),
                (SELECT a.relative_path
                   FROM artwork_token t
                   JOIN artwork a ON a.artwork_token = t.artwork_token
                  WHERE t.entity_pid = i.item_pid AND t.artwork_type = 1
                  LIMIT 1)
           FROM item i
           JOIN item_extra e USING(item_pid)
           LEFT JOIN item_store s USING(item_pid)
           LEFT JOIN base_location b ON i.base_location_id = b.base_location_id
          WHERE i.media_type IN ({types})"
    );
    let rows = with_media_db_ro(afc, |conn| {
        let mut statement = conn.prepare(&sql)?;
        let mapped = statement.query_map([], |row| {
            let item_pid: i64 = row.get(0)?;
            let sync_pid: i64 = row.get(1)?;
            let base: String = row.get(3)?;
            let leaf: String = row.get(4)?;
            Ok((
                item_pid,
                sync_pid,
                CatalogueRow {
                    title: row.get(2)?,
                    location: location_path(&base, &leaf),
                    db_size: row.get::<_, i64>(5)?.max(0) as u64,
                    cover_relative: row.get::<_, Option<String>>(6)?.filter(|s| !s.is_empty()),
                },
            ))
        })?;
        let mut out = HashMap::new();
        for row in mapped {
            let (item_pid, sync_pid, catalogue) = row?;
            match wanted {
                None => {
                    out.insert(sync_pid, catalogue);
                }
                Some(w) if w.contains(&sync_pid) => {
                    out.insert(sync_pid, catalogue);
                }
                Some(w) if w.contains(&item_pid) => {
                    out.insert(item_pid, catalogue);
                }
                _ => {}
            }
        }
        Ok(out)
    })
    .await?;
    Ok(rows.unwrap_or_default())
}

async fn check_once(
    afc: &mut AfcClient,
    kind: MediaKind,
    expected: &[ExpectedMediaItem],
) -> Result<Vec<VerifyItemReport>> {
    let wanted: HashSet<i64> = expected.iter().map(|item| item.pid).collect();
    let catalogue = read_catalogue(afc, kind, Some(&wanted)).await?;
    let mut reports = Vec::with_capacity(expected.len());
    for item in expected {
        let row = catalogue.get(&item.pid);
        let (title, location, db_size, cover_relative) = match row {
            Some(row) => (
                row.title.clone(),
                row.location.clone(),
                row.db_size,
                row.cover_relative.clone(),
            ),
            None => (String::new(), String::new(), 0, None),
        };
        let actual_size = if location.is_empty() {
            None
        } else {
            match afc.get_file_info(&location).await {
                Ok(info) => Some(info.size as u64),
                Err(IdeviceError::Afc(AfcError::ObjectNotFound)) => None,
                Err(error) => {
                    return Err(error)
                        .with_context(|| format!("stat AFC file {location} during verification"));
                }
            }
        };
        let cover_registered = cover_relative.is_some();
        let cover_file_present = match &cover_relative {
            Some(relative) => {
                let path = format!("/iTunes_Control/iTunes/Artwork/Originals/{relative}");
                match afc.get_file_info(&path).await {
                    Ok(_) => Some(true),
                    Err(IdeviceError::Afc(AfcError::ObjectNotFound)) => Some(false),
                    Err(error) => {
                        return Err(error)
                            .with_context(|| format!("stat cover file {path} during verification"));
                    }
                }
            }
            None => None,
        };
        let row_present = row.is_some();
        let file_present = actual_size.is_some();
        let size_matches = actual_size.is_some_and(|size| size == item.expected_size);
        let cover_ok = !item.has_cover || (cover_registered && cover_file_present != Some(false));
        reports.push(VerifyItemReport {
            pid: item.pid,
            track_id_hex: format!("{:016x}", item.pid as u64),
            title,
            location,
            db_size,
            actual_size,
            row_present,
            file_present,
            size_matches,
            cover_expected: item.has_cover,
            cover_registered,
            cover_file_present,
            ok: row_present && file_present && size_matches && cover_ok,
        });
    }
    Ok(reports)
}

fn summarise(kind: MediaKind, items: Vec<VerifyItemReport>) -> MediaVerifyReport {
    let ok_count = items.iter().filter(|item| item.ok).count();
    let missing_rows = items.iter().filter(|item| !item.row_present).count();
    let missing_files = items.iter().filter(|item| !item.file_present).count();
    let size_mismatches = items
        .iter()
        .filter(|item| item.file_present && !item.size_matches)
        .count();
    let cover_missing = items
        .iter()
        .filter(|item| item.cover_expected && !item.cover_registered)
        .count();
    MediaVerifyReport {
        kind: kind_label(kind),
        checked: items.len(),
        ok_count,
        missing_rows,
        missing_files,
        size_mismatches,
        cover_missing,
        all_ok: ok_count == items.len(),
        items,
    }
}

/// Verify the items an `add` just sent. Polls the database, because the phone
/// may still be committing when it answers `SyncFinished`.
pub async fn verify_written_items(
    afc: &mut AfcClient,
    kind: MediaKind,
    expected: &[ExpectedMediaItem],
) -> Result<MediaVerifyReport> {
    if expected.is_empty() {
        return Ok(summarise(kind, Vec::new()));
    }
    let mut pause = VERIFY_FIRST_PAUSE;
    let mut last = Vec::new();
    for attempt in 1..=VERIFY_ATTEMPTS {
        last = check_once(afc, kind, expected).await?;
        if last.iter().all(|item| item.ok) || attempt == VERIFY_ATTEMPTS {
            break;
        }
        tokio::time::sleep(pause).await;
        pause = (pause * 2).min(VERIFY_MAX_PAUSE);
    }
    Ok(summarise(kind, last))
}

/// Verify every item of a category. This is a one-shot audit: it does not
/// poll, because an existing library is expected to be settled.
pub async fn audit_media_category(
    udid: Option<&str>,
    kind: MediaKind,
) -> Result<MediaVerifyReport> {
    media_types_sql(kind)?;
    let (_dev, provider) = connect_provider(udid).await?;
    let mut afc = AfcClient::connect(&*provider)
        .await
        .context("connecting AFC to verify the media library")?;
    let catalogue = read_catalogue(&mut afc, kind, None).await?;
    let mut expected = Vec::with_capacity(catalogue.len());
    for (pid, row) in catalogue {
        expected.push(ExpectedMediaItem {
            pid,
            expected_size: row.db_size,
            // Audit mode does not know whether a cover was intended; check it
            // only when the catalogue already registers one.
            has_cover: false,
        });
    }
    expected.sort_by_key(|item| item.pid);
    let report = if expected.is_empty() {
        summarise(kind, Vec::new())
    } else {
        summarise(kind, check_once(&mut afc, kind, &expected).await?)
    };
    Ok(report)
}
