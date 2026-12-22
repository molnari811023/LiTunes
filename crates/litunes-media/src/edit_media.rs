//! Unified metadata & artwork editor + category clear across iOS media types.

use crate::afc_io::{connect_afc, read_file_if_present};
use crate::atc::{with_media_db_ro, write_afc_file};
use crate::books_photos::{list_books, list_photos};
use crate::library_db::{list_audiobooks, list_movies, list_music, list_podcasts, list_ringtones};
use crate::media_sync::{add_media_items, remove_media_items};
use crate::{MediaKind, books};
use anyhow::{Context, Result, bail, ensure};
use idevice::afc::opcode::AfcFopenMode;
use serde::Serialize;
use std::path::{Path, PathBuf};
use tokio::process::Command;

#[derive(Clone, Debug, Default)]
pub struct MediaEditPatch {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub year: Option<u32>,
    pub track_number: Option<u32>,
    pub cover_image: Option<PathBuf>,
}

#[derive(Clone, Debug, Serialize)]
pub struct MediaEditReport {
    pub category: String,
    pub item_id: String,
    pub updated_fields: Vec<String>,
    pub new_item_id: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct MediaClearReport {
    pub category: String,
    pub removed_count: usize,
    pub ids: Vec<String>,
}

impl MediaClearReport {
    fn basic(category: impl Into<String>, removed_count: usize, ids: Vec<String>) -> Self {
        Self {
            category: category.into(),
            removed_count,
            ids,
        }
    }
}

struct DbTrackMatch {
    pid: i64,
    afc_path: String,
    title: String,
    artist: Option<String>,
    album: Option<String>,
}

async fn find_db_track(
    afc: &mut idevice::afc::AfcClient,
    kind: MediaKind,
    id: &str,
) -> Result<DbTrackMatch> {
    let type_filter = match kind {
        MediaKind::Music => "i.media_type = 8",
        MediaKind::Audiobook => "i.media_type = 2",
        MediaKind::Podcast => "i.media_type = 4",
        MediaKind::Movie => "i.media_type IN (32, 2048)",
        _ => bail!("{kind:?} does not use MediaLibrary.sqlitedb"),
    };

    let pid_opt = id.parse::<i64>().ok();
    let id_owned = id.to_string();
    let sql = format!(
        "SELECT i.item_pid,
                COALESCE(NULLIF(s.sync_id, 0), i.item_pid),
                COALESCE(b.path, 'iTunes_Control/Music') || '/' || COALESCE(e.location, ''),
                COALESCE(e.title, ''),
                ia.item_artist,
                al.album
         FROM item i
         JOIN item_extra e USING(item_pid)
         LEFT JOIN item_store s USING(item_pid)
         LEFT JOIN item_artist ia USING(item_artist_pid)
         LEFT JOIN album al USING(album_pid)
         LEFT JOIN base_location b USING(base_location_id)
         WHERE {type_filter}"
    );

    let found = with_media_db_ro(afc, move |con| {
        let mut stmt = con.prepare(&sql)?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let item_pid: i64 = row.get(0)?;
            let sync_pid: i64 = row.get(1)?;
            let raw_path: String = row.get(2)?;
            let afc_path = format!("/{}", raw_path.trim_start_matches('/'));
            let title: String = row.get(3)?;
            let artist: Option<String> = row.get(4)?;
            let album: Option<String> = row.get(5)?;
            let matched = pid_opt == Some(item_pid)
                || pid_opt == Some(sync_pid)
                || afc_path == id_owned
                || raw_path == id_owned
                || afc_path.ends_with(&format!("/{id_owned}"));
            if matched {
                return Ok(Some(DbTrackMatch {
                    pid: sync_pid,
                    afc_path,
                    title,
                    artist,
                    album,
                }));
            }
        }
        Ok(None)
    })
    .await?
    .flatten();

    found.with_context(|| format!("No {kind:?} item matching '{id}' found on device"))
}

async fn edit_ringtone_plist(
    afc: &mut idevice::afc::AfcClient,
    id: &str,
    patch: &MediaEditPatch,
) -> Result<MediaEditReport> {
    let plist_path = "/iTunes_Control/iTunes/Ringtones.plist";
    let raw = read_file_if_present(afc, plist_path, 8 * 1024 * 1024)
        .await?
        .context("Ringtones.plist not found on device")?;
    let mut val = plist::Value::from_reader_xml(std::io::Cursor::new(&raw))
        .or_else(|_| plist::Value::from_reader(std::io::Cursor::new(&raw)))
        .context("Failed to parse Ringtones.plist")?;

    let mut updated_fields = Vec::new();
    let ringtones = val
        .as_dictionary_mut()
        .and_then(|d| d.get_mut("Ringtones"))
        .and_then(|r| r.as_dictionary_mut())
        .context("Ringtones dictionary missing in Ringtones.plist")?;

    let mut matched_key = None;
    for (filename, entry) in ringtones.iter() {
        let name = entry
            .as_dictionary()
            .and_then(|d| d.get("Name"))
            .and_then(|v| v.as_string())
            .unwrap_or("");
        if filename == id || name == id || format!("/iTunes_Control/Ringtones/{filename}") == id {
            matched_key = Some(filename.clone());
            break;
        }
    }
    let key = matched_key.with_context(|| format!("No ringtone matching '{id}' found"))?;
    if let Some(title) = &patch.title {
        if let Some(dict) = ringtones.get_mut(&key).and_then(|v| v.as_dictionary_mut()) {
            dict.insert("Name".to_string(), plist::Value::String(title.clone()));
            updated_fields.push("title".to_string());
        }
    }
    ensure!(
        !updated_fields.is_empty(),
        "Ringtones only support editing --title (via Ringtones.plist)"
    );

    let mut out_xml = Vec::new();
    val.to_writer_xml(&mut out_xml)?;
    write_afc_file(afc, plist_path, &out_xml).await?;

    Ok(MediaEditReport {
        category: "ringtone".to_string(),
        item_id: key,
        updated_fields,
        new_item_id: None,
    })
}

async fn edit_book_atc(
    udid: Option<&str>,
    id: &str,
    patch: &MediaEditPatch,
    host_name: &str,
) -> Result<MediaEditReport> {
    let mut updated_fields = Vec::new();
    if patch.title.is_some() {
        updated_fields.push("title".to_string());
    }
    if patch.artist.is_some() {
        updated_fields.push("artist".to_string());
    }
    if patch.genre.is_some() {
        updated_fields.push("genre".to_string());
    }
    ensure!(
        !updated_fields.is_empty(),
        "Books support editing --title, --artist, --genre via ATC re-sync"
    );

    let (_dev, provider) = litunes_core::connect_provider(udid).await?;
    let tmp_dir = std::env::temp_dir().join(format!("litunes_edit_book_{}", std::process::id()));
    let trace_dir = tmp_dir.join("trace");
    tokio::fs::create_dir_all(&tmp_dir).await?;

    // Pull book first to learn its format/extension & preserve original binary/EPUB bundle
    let probe_path = tmp_dir.join("book_probe.bin");
    let (orig_entry, _bytes) = books::pull_book(&*provider, id, &probe_path).await?;
    let ext = if orig_entry.extension.is_empty() {
        "epub"
    } else {
        orig_entry.extension.as_str()
    };
    let title_for_stem = patch.title.as_deref().unwrap_or(&orig_entry.name);
    let safe_stem: String = title_for_stem
        .chars()
        .map(|c| if c == '/' || c == '\0' { '_' } else { c })
        .collect();
    let final_path = tmp_dir.join(format!(
        "{}.{ext}",
        if safe_stem.trim().is_empty() {
            "book"
        } else {
            safe_stem.trim()
        }
    ));
    tokio::fs::rename(&probe_path, &final_path).await?;

    let title_ov = patch.title.as_deref().or(Some(orig_entry.name.as_str()));
    let artist_ov = patch.artist.as_deref().or(Some(orig_entry.artist.as_str()));
    let genre_ov = patch.genre.as_deref();

    books::remove_books(
        &*provider,
        std::slice::from_ref(&orig_entry.persistent_id),
        host_name,
        &trace_dir,
    )
    .await?;
    let rep = books::add_books_with_overrides(
        &*provider,
        &[final_path.as_path()],
        title_ov,
        artist_ov,
        genre_ov,
        host_name,
        &trace_dir,
    )
    .await?;

    let _ = tokio::fs::remove_dir_all(&tmp_dir).await;

    Ok(MediaEditReport {
        category: "book".to_string(),
        item_id: orig_entry.persistent_id,
        updated_fields,
        new_item_id: rep.added.first().map(|b| b.persistent_id.clone()),
    })
}

fn rewrite_audio_with_lofty(
    src: &Path,
    dst: &Path,
    patch: &MediaEditPatch,
) -> Result<Vec<String>> {
    use lofty::config::WriteOptions;
    use lofty::file::{AudioFile, TaggedFileExt};
    use lofty::picture::{MimeType, Picture, PictureType};
    use lofty::tag::{Accessor, Tag};

    let mut updated = Vec::new();
    let normalized_cover = if let Some(cover) = &patch.cover_image {
        ensure!(
            cover.is_file(),
            "Cover image not found: {}",
            cover.display()
        );
        let raw = std::fs::read(cover)
            .with_context(|| format!("reading cover image {}", cover.display()))?;
        let normalized = crate::cover::normalize_for_device(&raw, crate::cover::DEFAULT_MAX_PX)
            .with_context(|| format!("preparing cover image {}", cover.display()))?;
        updated.push("artwork".to_string());
        Some(normalized.bytes)
    } else {
        None
    };

    if patch.title.is_some() {
        updated.push("title".to_string());
    }
    if patch.artist.is_some() {
        updated.push("artist".to_string());
    }
    if patch.album.is_some() {
        updated.push("album".to_string());
    }
    if patch.genre.is_some() {
        updated.push("genre".to_string());
    }
    if patch.year.is_some() {
        updated.push("year".to_string());
    }
    if patch.track_number.is_some() {
        updated.push("track_number".to_string());
    }
    ensure!(
        !updated.is_empty(),
        "Specify at least one field to update (--title, --artist, --album, --genre, --year, --track, or --cover)"
    );

    std::fs::copy(src, dst)
        .with_context(|| format!("copying {} -> {}", src.display(), dst.display()))?;

    let mut tagged = lofty::read_from_path(dst)
        .with_context(|| format!("reading audio tags from {}", dst.display()))?;
    let tag_type = tagged.primary_tag_type();
    if tagged.primary_tag().is_none() {
        tagged.insert_tag(Tag::new(tag_type));
    }
    let tag = tagged
        .primary_tag_mut()
        .context("failed to acquire primary audio tag")?;

    if let Some(v) = &patch.title {
        tag.set_title(v.clone());
    }
    if let Some(v) = &patch.artist {
        tag.set_artist(v.clone());
    }
    if let Some(v) = &patch.album {
        tag.set_album(v.clone());
    }
    if let Some(v) = &patch.genre {
        tag.set_genre(v.clone());
    }
    if let Some(v) = patch.year {
        tag.set_year(v as u32);
    }
    if let Some(v) = patch.track_number {
        tag.set_track(v as u32);
    }
    if let Some(jpeg_bytes) = normalized_cover {
        tag.remove_picture_type(PictureType::CoverFront);
        tag.push_picture(Picture::new_unchecked(
            PictureType::CoverFront,
            Some(MimeType::Jpeg),
            None,
            jpeg_bytes,
        ));
    }

    tagged
        .save_to_path(dst, WriteOptions::default())
        .with_context(|| format!("saving audio tags to {}", dst.display()))?;
    Ok(updated)
}

async fn rewrite_media_with_ffmpeg(
    src: &Path,
    dst: &Path,
    patch: &MediaEditPatch,
    is_video: bool,
) -> Result<Vec<String>> {
    // Pure-Rust primary path via `lofty` for audio formats (no ffmpeg required).
    let ext = dst
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    if !is_video && matches!(ext.as_str(), "mp3" | "m4a" | "m4b" | "flac" | "ogg") {
        let src_owned = src.to_path_buf();
        let dst_owned = dst.to_path_buf();
        let patch_owned = patch.clone();
        let lofty_res = tokio::task::spawn_blocking(move || {
            rewrite_audio_with_lofty(&src_owned, &dst_owned, &patch_owned)
        })
        .await
        .context("lofty tag rewrite task panicked")?;
        if let Ok(updated) = lofty_res {
            return Ok(updated);
        }
        let _ = tokio::fs::remove_file(dst).await;
    }

    let mut updated = Vec::new();
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-y", "-loglevel", "error", "-i"]).arg(src);

    if let Some(cover) = &patch.cover_image {
        ensure!(
            cover.is_file(),
            "Cover image not found: {}",
            cover.display()
        );
        let raw = std::fs::read(cover)
            .with_context(|| format!("reading cover image {}", cover.display()))?;
        let normalized = crate::cover::normalize_for_device(&raw, crate::cover::DEFAULT_MAX_PX)
            .with_context(|| format!("preparing cover image {}", cover.display()))?;
        let cover_tmp = src.with_file_name("cover-normalized.jpg");
        tokio::fs::write(&cover_tmp, &normalized.bytes).await?;
        cmd.arg("-i").arg(&cover_tmp);
        if is_video {
            // Keep the real video track and add the cover as a second,
            // attached-picture video stream.
            cmd.args([
                "-map",
                "0:v:0",
                "-map",
                "0:a?",
                "-map",
                "1:v",
                "-c",
                "copy",
                "-disposition:v:1",
                "attached_pic",
            ]);
        } else {
            // Only the new cover: the old one must be dropped, not remuxed.
            cmd.args([
                "-map",
                "0:a",
                "-map",
                "1:v",
                "-c",
                "copy",
                "-disposition:v:0",
                "attached_pic",
            ]);
        }
        updated.push("artwork".to_string());
    } else {
        cmd.args(["-map", "0", "-c", "copy"]);
    }

    if let Some(v) = &patch.title {
        cmd.args(["-metadata", &format!("title={v}")]);
        updated.push("title".to_string());
    }
    if let Some(v) = &patch.artist {
        cmd.args(["-metadata", &format!("artist={v}")]);
        updated.push("artist".to_string());
    }
    if let Some(v) = &patch.album {
        cmd.args(["-metadata", &format!("album={v}")]);
        updated.push("album".to_string());
    }
    if let Some(v) = &patch.genre {
        cmd.args(["-metadata", &format!("genre={v}")]);
        updated.push("genre".to_string());
    }
    if let Some(v) = patch.year {
        cmd.args(["-metadata", &format!("date={v}")]);
        updated.push("year".to_string());
    }
    if let Some(v) = patch.track_number {
        cmd.args(["-metadata", &format!("track={v}")]);
        updated.push("track_number".to_string());
    }

    ensure!(
        !updated.is_empty(),
        "Specify at least one field to update (--title, --artist, --album, --genre, --year, --track, or --cover)"
    );

    if dst
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("mp3"))
        == Some(true)
    {
        cmd.args(["-id3v2_version", "3"]);
    }
    cmd.arg(dst);

    let st = cmd
        .status()
        .await
        .context("Running ffmpeg to update metadata/artwork")?;
    ensure!(st.success(), "ffmpeg failed updating metadata/artwork");
    Ok(updated)
}

/// Edits metadata tags and/or cover artwork for an existing item on the iPhone across supported media types.
pub async fn edit_media_item(
    udid: Option<&str>,
    kind: MediaKind,
    id: &str,
    patch: MediaEditPatch,
    host_name: &str,
) -> Result<MediaEditReport> {
    match kind {
        MediaKind::Book => return edit_book_atc(udid, id, &patch, host_name).await,
        MediaKind::SyncedPhoto | MediaKind::CameraDcim | MediaKind::AppDocuments => {
            bail!("{kind:?} items do not have editable tags or cover artwork");
        }
        MediaKind::Ringtone => {
            let mut afc = connect_afc(udid).await?;
            return edit_ringtone_plist(&mut afc, id, &patch).await;
        }
        MediaKind::Music | MediaKind::Audiobook | MediaKind::Movie | MediaKind::Podcast => {}
    }
    let mut afc = connect_afc(udid).await?;

    let track = find_db_track(&mut afc, kind, id).await?;
    let mut f = afc.open(&track.afc_path, AfcFopenMode::RdOnly).await?;
    let raw_bytes = f.read_entire().await?;
    let _ = f.close().await;
    drop(afc);

    let ext = Path::new(&track.afc_path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("m4a");
    let tmp_dir =
        std::env::temp_dir().join(format!("litunes_edit_{}_{}", std::process::id(), track.pid));
    tokio::fs::create_dir_all(&tmp_dir).await?;
    let orig_file = tmp_dir.join(format!("orig.{ext}"));
    let safe_stem: String = patch
        .title
        .as_deref()
        .unwrap_or(&track.title)
        .chars()
        .map(|c| if c == '/' || c == '\0' { '_' } else { c })
        .collect();
    let edited_file = tmp_dir.join(format!(
        "{}.{ext}",
        if safe_stem.trim().is_empty() {
            "track"
        } else {
            safe_stem.trim()
        }
    ));

    tokio::fs::write(&orig_file, &raw_bytes).await?;
    let updated_fields =
        rewrite_media_with_ffmpeg(&orig_file, &edited_file, &patch, kind == MediaKind::Movie)
            .await?;

    let album_override = patch.album.as_deref().or(track.album.as_deref());
    let artist_override = patch.artist.as_deref().or(track.artist.as_deref());

    remove_media_items(udid, kind, &[track.pid], host_name).await?;
    let add_rep = add_media_items(
        udid,
        kind,
        &[edited_file.as_path()],
        album_override,
        artist_override,
        host_name,
    )
    .await?;

    let _ = tokio::fs::remove_dir_all(&tmp_dir).await;

    Ok(MediaEditReport {
        category: format!("{kind:?}").to_ascii_lowercase(),
        item_id: track.pid.to_string(),
        updated_fields,
        new_item_id: add_rep.items.first().map(|i| i.pid.to_string()),
    })
}

/// Removes all items of a given media category from the iPhone (requires `--yes`).
pub async fn clear_media_category(
    udid: Option<&str>,
    kind: MediaKind,
    yes: bool,
    host_name: &str,
) -> Result<MediaClearReport> {
    ensure!(
        yes,
        "Refusing to clear entire {kind:?} category without --yes"
    );
    match kind {
        MediaKind::Book => {
            let listing = list_books(udid).await?;
            let ids: Vec<String> = listing
                .authors
                .into_iter()
                .flat_map(|a| a.books)
                .map(|b| b.persistent_id)
                .collect();
            let count = ids.len();
            if !ids.is_empty() {
                let (_dev, provider) = litunes_core::connect_provider(udid).await?;
                let trace_dir = std::env::temp_dir().join("litunes_clear_books");
                books::remove_books(&*provider, &ids, host_name, &trace_dir).await?;
            }
            Ok(MediaClearReport::basic("book", count, ids))
        }
        MediaKind::SyncedPhoto => {
            let listing = list_photos(udid).await?;
            let ids: Vec<String> = listing.assets.into_iter().map(|a| a.uuid).collect();
            let count = ids.len();
            if !ids.is_empty() {
                let (_dev, provider) = litunes_core::connect_provider(udid).await?;
                let trace_dir = std::env::temp_dir().join("litunes_clear_photos");
                crate::photos_sync::remove_photos(&*provider, &ids, host_name, &trace_dir).await?;
            }
            Ok(MediaClearReport::basic("photo", count, ids))
        }
        MediaKind::CameraDcim => {
            bail!(
                "Camera Roll (/DCIM) is read-only on the Media tab (iOS Photos.sqlite cannot be updated safely over USB/AFC); delete photos on the iPhone or via `litunes icloud photo-delete` (4. iCloud -> iCloud Photos)."
            );
        }
        MediaKind::AppDocuments => {
            bail!("Refusing bulk clear of {kind:?}; remove individual items instead");
        }
        MediaKind::Music => {
            let lib = list_music(udid).await?;
            let pids: Vec<i64> = lib
                .artists
                .into_iter()
                .flat_map(|a| a.albums)
                .flat_map(|al| al.tracks)
                .map(|t| t.pid)
                .collect();
            let count = pids.len();
            if !pids.is_empty() {
                remove_media_items(udid, kind, &pids, host_name).await?;
            }
            Ok(MediaClearReport::basic(
                "music",
                count,
                pids.into_iter().map(|p| p.to_string()).collect(),
            ))
        }
        MediaKind::Audiobook | MediaKind::Movie | MediaKind::Podcast | MediaKind::Ringtone => {
            let listing = match kind {
                MediaKind::Audiobook => list_audiobooks(udid).await?,
                MediaKind::Movie => list_movies(udid).await?,
                MediaKind::Podcast => list_podcasts(udid).await?,
                MediaKind::Ringtone => list_ringtones(udid).await?,
                _ => unreachable!(),
            };
            let pids: Vec<i64> = listing.items.into_iter().map(|t| t.pid).collect();
            let count = pids.len();
            if !pids.is_empty() {
                remove_media_items(udid, kind, &pids, host_name).await?;
            }
            Ok(MediaClearReport::basic(
                format!("{kind:?}").to_ascii_lowercase(),
                count,
                pids.into_iter().map(|p| p.to_string()).collect(),
            ))
        }
    }
}
