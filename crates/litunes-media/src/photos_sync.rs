//! Synced Photos (`Photo` dataclass, JPG & PNG) USB/Wi-Fi sync over AFC + `com.apple.atc`.
//!
//! Uses `/Photos/Sync/CurrentLibraryUUID.plist`, binary `/Photos/Sync/PhotoLibrary.plist`,
//! and 65-byte `imth` v2 `.mthmb` wrapping in `/Airlock/Photo/<UUID>`.

use crate::books::plist_catalog::new_uppercase_uuid_v4;
use crate::books::session::{
    command_name, dict, ensure_dir, read_afc_file_if_present, read_library_id_or_default,
    recv_atc_plist, remove_if_exists, send_atc, validate_host_name, write_afc_file,
};
use crate::atc::AtcClient;
use crate::signing;
use anyhow::{Context, Result, bail, ensure};
use idevice::{IdeviceService, afc::AfcClient, provider::IdeviceProvider};
use plist::{Dictionary, Value};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use tokio::time::{Instant, timeout_at};

const SESSION_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_PLIST_BYTES: usize = 32 * 1024 * 1024;
const MAX_PHOTO_BYTES: usize = 256 * 1024 * 1024;
const MAC_EPOCH_OFFSET_SECS: i64 = 2_082_844_800;
const DEFAULT_LIBRARY_UUID: &str = "00000000-0000-0000-0000-000000000000";
const CURRENT_LIBRARY_UUID_PATH: &str = "/Photos/Sync/CurrentLibraryUUID.plist";
const PHOTO_LIBRARY_PLIST_PATH: &str = "/Photos/Sync/PhotoLibrary.plist";
const PHOTO_LIBRARY_LASTSYNCED_PATH: &str = "/Photos/Sync/PhotoLibrary.plist.lastsynced";

#[derive(Clone, Debug)]
pub struct PhotoAssetEntry {
    pub uuid: String,
    pub original_file_name: String,
}

#[derive(Clone, Debug)]
pub struct PhotoAlbumEntry {
    pub uuid: String,
    pub album_name: String,
    pub subclass: i64,
    pub asset_uuids: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct PhotoLibrarySummary {
    pub library_uuid: String,
    pub assets: Vec<PhotoAssetEntry>,
    pub albums: Vec<PhotoAlbumEntry>,
}

#[derive(Clone, Debug)]
pub struct PhotoSyncReport {
    pub added: Vec<PhotoAssetEntry>,
    pub removed_ids: Vec<String>,
    pub total_photos: usize,
}

/// Read the current USB-synced photo library from `/Photos/Sync/PhotoLibrary.plist.lastsynced`
/// (falling back to `/Photos/Sync/PhotoLibrary.plist`).
pub async fn list_photos(provider: &dyn IdeviceProvider) -> Result<PhotoLibrarySummary> {
    let mut afc = AfcClient::connect(provider)
        .await
        .context("connecting AFC to list synced photos")?;
    let (lib_uuid, updates) = read_existing_updates(&mut afc).await?;
    Ok(summarize_updates(&lib_uuid, &updates))
}

/// Export a USB/Wi-Fi-synced photo by UUID to a local file.
///
/// Tries `/Photos/Thumbs/<UUID>.mthmb` (and `.mthmb`-less) first, then resolves the
/// actual `/PhotoData/Sync/<folder>/<IMG_xxxx>` path via `/PhotoData/Photos.sqlite`
/// (which modern iOS uses after moving synced assets out of `/Photos/Thumbs/`).
pub async fn pull_photo(
    provider: &dyn IdeviceProvider,
    uuid: &str,
    dest_path: &Path,
) -> Result<(String, usize)> {
    let mut afc = AfcClient::connect(provider)
        .await
        .context("connecting AFC to export synced photo")?;
    let candidates = [
        format!("/Photos/Thumbs/{uuid}.mthmb"),
        format!("/Photos/Thumbs/{uuid}"),
    ];
    let mut found = None;
    for path in &candidates {
        if let Some(bytes) = read_afc_file_if_present(&mut afc, path, MAX_PHOTO_BYTES).await? {
            found = Some((path.clone(), bytes));
            break;
        }
    }
    if found.is_none() {
        let device_key = provider
            .get_pairing_file()
            .await
            .ok()
            .and_then(|pf| pf.udid)
            .map(|u| {
                u.chars()
                    .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                    .collect::<String>()
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "default".to_string());
        if let Some(resolved_path) =
            resolve_synced_photo_path_via_sqlite(&mut afc, &device_key, uuid).await?
            && let Some(bytes) =
                read_afc_file_if_present(&mut afc, &resolved_path, MAX_PHOTO_BYTES).await?
        {
            found = Some((resolved_path, bytes));
        }
    }
    let (remote_path, bytes) = found.with_context(|| {
        format!(
            "synced photo '{uuid}' not found under /Photos/Thumbs/ or /PhotoData/Sync/ (via Photos.sqlite)"
        )
    })?;
    let raw = unwrap_imth_v2(&bytes);
    if let Some(parent) = dest_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating parent directory for {}", dest_path.display()))?;
    }
    std::fs::write(dest_path, raw)
        .with_context(|| format!("writing exported photo to {}", dest_path.display()))?;
    Ok((remote_path, raw.len()))
}

async fn resolve_synced_photo_path_via_sqlite(
    afc: &mut AfcClient,
    device_key: &str,
    uuid: &str,
) -> Result<Option<String>> {
    let cache_dir = std::env::temp_dir()
        .join(format!("litunes-photos-cache-{}", std::process::id()))
        .join(device_key);
    let _ = std::fs::create_dir_all(&cache_dir);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&cache_dir, std::fs::Permissions::from_mode(0o700));
    }
    let cache_path = cache_dir.join("photos_sqlite_cache.db");
    let cache_fresh = std::fs::metadata(&cache_path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < Duration::from_secs(30));

    if !cache_fresh {
        let Some(db_bytes) =
            read_afc_file_if_present(afc, "/PhotoData/Photos.sqlite", MAX_PHOTO_BYTES).await?
        else {
            return Ok(None);
        };
        let wal_path = cache_dir.join("photos_sqlite_cache.db-wal");
        let shm_path = cache_dir.join("photos_sqlite_cache.db-shm");
        let _ = std::fs::remove_file(&wal_path);
        let _ = std::fs::remove_file(&shm_path);
        std::fs::write(&cache_path, &db_bytes)
            .with_context(|| format!("caching {}", cache_path.display()))?;
        if let Ok(Some(wal_bytes)) =
            read_afc_file_if_present(afc, "/PhotoData/Photos.sqlite-wal", MAX_PHOTO_BYTES).await
        {
            let _ = std::fs::write(&wal_path, &wal_bytes);
        }
    }

    let uuid_owned = uuid.to_string();
    let res = tokio::task::spawn_blocking(move || -> Result<Option<String>> {
        let conn = rusqlite::Connection::open(&cache_path)?;
        let mut stmt = conn.prepare(
            "SELECT ZDIRECTORY, ZFILENAME FROM ZASSET WHERE UPPER(ZUUID) = UPPER(?1) LIMIT 1",
        )?;
        let mut rows = stmt.query([uuid_owned])?;
        if let Some(row) = rows.next()? {
            let dir: Option<String> = row.get(0)?;
            let name: Option<String> = row.get(1)?;
            if let (Some(d), Some(n)) = (dir, name)
                && !d.is_empty()
                && !n.is_empty()
            {
                let d_clean = d.trim_start_matches('/');
                return Ok(Some(format!("/{d_clean}/{n}")));
            }
        }
        Ok(None)
    })
    .await
    .context("joining Photos.sqlite lookup task")??;
    Ok(res)
}

/// Upload one or more JPG/PNG images into a synced album (creates album if missing).
pub async fn add_photos(
    provider: &dyn IdeviceProvider,
    album_name: &str,
    files: &[&Path],
    host_name: &str,
    trace_dir: &Path,
) -> Result<PhotoSyncReport> {
    ensure!(!files.is_empty(), "no image files provided");
    ensure!(!album_name.trim().is_empty(), "album name cannot be empty");
    validate_host_name(host_name)?;

    struct PendingPhoto {
        uuid: String,
        filename: String,
        mac_timestamp: i64,
    }

    let mac_now = (SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64)
        + MAC_EPOCH_OFFSET_SECS;

    let mut pending = Vec::with_capacity(files.len());
    let mut pending_map: HashMap<String, PathBuf> = HashMap::new();
    let mut temp_converted: Vec<PathBuf> = Vec::new();
    for (idx, &path) in files.iter().enumerate() {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        ensure!(
            matches!(
                ext.as_str(),
                "jpg" | "jpeg" | "png" | "webp" | "bmp" | "gif" | "tiff" | "tif"
            ),
            "unsupported photo format '{}' (expected .jpg, .jpeg, .png, .webp, .bmp, .gif, or .tiff)",
            path.display()
        );
        let meta = std::fs::metadata(path)
            .with_context(|| format!("reading metadata for photo {}", path.display()))?;
        ensure!(meta.len() > 0, "photo file {} is empty", path.display());
        let mac_timestamp = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
            .map(|d| (d.as_secs() as i64) + MAC_EPOCH_OFFSET_SECS)
            .unwrap_or(mac_now);
        let uuid = new_uppercase_uuid_v4()?;
        let (effective_path, filename) = if matches!(ext.as_str(), "jpg" | "jpeg" | "png") {
            let fname = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("photo.jpg")
                .to_string();
            (path.to_path_buf(), fname)
        } else {
            let raw = std::fs::read(path)
                .with_context(|| format!("reading photo {} for JPEG conversion", path.display()))?;
            let normalized = crate::cover::normalize_for_device(&raw, 4096)
                .with_context(|| format!("converting {} to JPEG for iOS Photos", path.display()))?;
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("photo");
            let tmp = std::env::temp_dir().join(format!(
                "litunes-photo-conv-{}-{idx}.jpg",
                std::process::id()
            ));
            std::fs::write(&tmp, &normalized.bytes)?;
            temp_converted.push(tmp.clone());
            (tmp, format!("{stem}.jpg"))
        };
        pending_map.insert(uuid.clone(), effective_path);
        pending.push(PendingPhoto {
            uuid,
            filename,
            mac_timestamp,
        });
    }
    struct TempCleanup(Vec<PathBuf>);
    impl Drop for TempCleanup {
        fn drop(&mut self) {
            for p in &self.0 {
                let _ = std::fs::remove_file(p);
            }
        }
    }
    let _temp_cleanup = TempCleanup(temp_converted);

    let mut afc = AfcClient::connect(provider)
        .await
        .context("connecting AFC for Photo sync")?;
    let deadline = Instant::now() + SESSION_TIMEOUT;
    let library_id = read_library_id_or_default(&mut afc).await;
    for dir in ["/Airlock", "/Airlock/Photo", "/Photos", "/Photos/Sync"] {
        ensure_dir(&mut afc, dir).await?;
    }

    let (lib_uuid, mut updates) = read_existing_updates(&mut afc).await?;
    ensure_current_library_uuid_plist(&mut afc, &lib_uuid).await?;

    let mut new_uuids = Vec::with_capacity(pending.len());
    let mut added_entries = Vec::with_capacity(pending.len());
    for p in &pending {
        new_uuids.push(p.uuid.clone());
        added_entries.push(PhotoAssetEntry {
            uuid: p.uuid.clone(),
            original_file_name: p.filename.clone(),
        });
        updates.push(dict([
            ("itemType", Value::String("Asset".into())),
            ("uuid", Value::String(p.uuid.clone())),
            ("originalFileName", Value::String(p.filename.clone())),
            ("caption", Value::String(String::new())),
            ("isVideo", Value::Boolean(false)),
            ("hasVideoComplement", Value::Boolean(false)),
            ("isFavorite", Value::Boolean(false)),
            ("latitude", Value::Real(0.0)),
            ("longitude", Value::Real(0.0)),
            ("exposureDate", Value::Integer(p.mac_timestamp.into())),
            ("modificationDate", Value::Integer(p.mac_timestamp.into())),
        ]));
    }

    append_uuids_to_album(&mut updates, album_name, 1, &new_uuids)?;
    append_uuids_to_album(&mut updates, "Pictures", 5, &new_uuids)?;

    run_photo_atc_session(
        provider,
        &mut afc,
        &library_id,
        host_name,
        &lib_uuid,
        &updates,
        &mut pending_map,
        trace_dir,
        deadline,
    )
    .await?;

    let total_photos = summarize_updates(&lib_uuid, &updates).assets.len();
    Ok(PhotoSyncReport {
        added: added_entries,
        removed_ids: Vec::new(),
        total_photos,
    })
}

/// Remove one or more synced photos by UUID while preserving surviving assets verbatim.
pub async fn remove_photos(
    provider: &dyn IdeviceProvider,
    uuids: &[String],
    host_name: &str,
    trace_dir: &Path,
) -> Result<PhotoSyncReport> {
    ensure!(!uuids.is_empty(), "no photo UUIDs provided");
    validate_host_name(host_name)?;

    let mut afc = AfcClient::connect(provider)
        .await
        .context("connecting AFC for Photo removal")?;
    let deadline = Instant::now() + SESSION_TIMEOUT;
    let library_id = read_library_id_or_default(&mut afc).await;
    for dir in ["/Photos", "/Photos/Sync"] {
        ensure_dir(&mut afc, dir).await?;
    }

    let (lib_uuid, updates) = read_existing_updates(&mut afc).await?;
    ensure_current_library_uuid_plist(&mut afc, &lib_uuid).await?;

    let remove_set: BTreeSet<String> = uuids.iter().map(|u| u.to_ascii_uppercase()).collect();
    let mut filtered = Vec::with_capacity(updates.len());
    for mut item in updates {
        let Some(d) = item.as_dictionary_mut() else {
            continue;
        };
        let item_type = d
            .get("itemType")
            .and_then(|v| v.as_string())
            .unwrap_or("");
        if item_type == "Asset" {
            let u = d
                .get("uuid")
                .and_then(|v| v.as_string())
                .unwrap_or("")
                .to_ascii_uppercase();
            if remove_set.contains(&u) {
                continue;
            }
            filtered.push(item);
        } else if item_type == "Album" {
            let subclass = d
                .get("subclass")
                .and_then(|v| v.as_signed_integer())
                .unwrap_or(1);
            if let Some(arr) = d.get_mut("assetUUIDs").and_then(|v| v.as_array_mut()) {
                arr.retain(|v| {
                    v.as_string()
                        .map(|s| !remove_set.contains(&s.to_ascii_uppercase()))
                        .unwrap_or(true)
                });
                if arr.is_empty() && subclass == 1 {
                    continue;
                }
            }
            filtered.push(item);
        }
    }

    let mut empty_map = HashMap::new();
    run_photo_atc_session(
        provider,
        &mut afc,
        &library_id,
        host_name,
        &lib_uuid,
        &filtered,
        &mut empty_map,
        trace_dir,
        deadline,
    )
    .await?;

    let total_photos = summarize_updates(&lib_uuid, &filtered).assets.len();
    Ok(PhotoSyncReport {
        added: Vec::new(),
        removed_ids: uuids.to_vec(),
        total_photos,
    })
}

/// Remove all USB-synced photos and albums (`updates: []`).
pub async fn clear_photos(
    provider: &dyn IdeviceProvider,
    host_name: &str,
    trace_dir: &Path,
) -> Result<PhotoSyncReport> {
    validate_host_name(host_name)?;
    let mut afc = AfcClient::connect(provider)
        .await
        .context("connecting AFC for Photo clear")?;
    let deadline = Instant::now() + SESSION_TIMEOUT;
    let library_id = read_library_id_or_default(&mut afc).await;
    for dir in ["/Photos", "/Photos/Sync"] {
        ensure_dir(&mut afc, dir).await?;
    }

    let (lib_uuid, prev_updates) = read_existing_updates(&mut afc).await?;
    let removed_ids: Vec<String> = summarize_updates(&lib_uuid, &prev_updates)
        .assets
        .into_iter()
        .map(|a| a.uuid)
        .collect();
    ensure_current_library_uuid_plist(&mut afc, &lib_uuid).await?;

    let empty_updates: Vec<Value> = Vec::new();
    let mut empty_map = HashMap::new();
    run_photo_atc_session(
        provider,
        &mut afc,
        &library_id,
        host_name,
        &lib_uuid,
        &empty_updates,
        &mut empty_map,
        trace_dir,
        deadline,
    )
    .await?;

    Ok(PhotoSyncReport {
        added: Vec::new(),
        removed_ids,
        total_photos: 0,
    })
}

#[allow(clippy::too_many_arguments)]
async fn run_photo_atc_session(
    provider: &dyn IdeviceProvider,
    afc: &mut AfcClient,
    library_id: &str,
    host_name: &str,
    lib_uuid: &str,
    updates: &[Value],
    pending_map: &mut HashMap<String, PathBuf>,
    trace_dir: &Path,
    deadline: Instant,
) -> Result<()> {
    let mut atc = timeout_at(deadline, AtcClient::connect(provider))
        .await
        .context("timed out connecting to com.apple.atc")?
        .context("connecting to com.apple.atc")?;
    let mut seq = 0usize;

    send_atc(
        &mut atc,
        &mut seq,
        trace_dir,
        deadline,
        dict([
            ("Session", Value::Integer(0.into())),
            ("Command", Value::String("PowerAssertion".into())),
            ("Params", dict([("Enabled", Value::Boolean(true))])),
        ]),
    )
    .await?;

    send_atc(
        &mut atc,
        &mut seq,
        trace_dir,
        deadline,
        dict([
            ("Session", Value::Integer(0.into())),
            ("Command", Value::String("Capabilities".into())),
            (
                "Params",
                dict([("LibraryID", Value::String(library_id.to_string()))]),
            ),
        ]),
    )
    .await?;

    send_atc(
        &mut atc,
        &mut seq,
        trace_dir,
        deadline,
        dict([
            ("Session", Value::Integer(1.into())),
            ("Command", Value::String("RequestingSync".into())),
            (
                "Params",
                dict([
                    (
                        "Dataclasses",
                        Value::Array(vec![
                            Value::String("Photo".into()),
                            Value::String("Keybag".into()),
                        ]),
                    ),
                    ("DataclassAnchors", dict([])),
                    (
                        "HostInfo",
                        dict([
                            ("SyncHostName", Value::String(host_name.into())),
                            ("Version", Value::String("n/a".into())),
                            ("LibraryID", Value::String(library_id.to_string())),
                            ("Wakeable", Value::Integer(0.into())),
                            ("Grappa", Value::Data(signing::HOST_REQUEST.to_vec())),
                        ]),
                    ),
                ]),
            ),
        ]),
    )
    .await?;

    send_atc(
        &mut atc,
        &mut seq,
        trace_dir,
        deadline,
        dict([
            ("Session", Value::Integer(1.into())),
            ("Command", Value::String("Ping".into())),
        ]),
    )
    .await?;

    loop {
        let msg = recv_atc_plist(&mut atc, deadline).await?;
        match command_name(&msg).as_deref() {
            Some("ReadyForSync") => break,
            Some("SyncFailed") => bail!("device rejected Photo sync: {msg:?}"),
            Some("ConnectionInvalid") => bail!("device closed Photo sync before ReadyForSync"),
            Some("Ping") => {
                send_atc(
                    &mut atc,
                    &mut seq,
                    trace_dir,
                    deadline,
                    dict([
                        ("Session", Value::Integer(1.into())),
                        ("Command", Value::String("Pong".into())),
                    ]),
                )
                .await?;
            }
            _ => {}
        }
    }

    let mut root = Dictionary::new();
    root.insert("libraryKind".into(), Value::String("Folder".into()));
    root.insert("libraryUUID".into(), Value::String(lib_uuid.to_string()));
    root.insert("updates".into(), Value::Array(updates.to_vec()));
    let mut plist_bytes = Vec::new();
    plist::to_writer_binary(&mut plist_bytes, &Value::Dictionary(root))
        .context("encoding binary PhotoLibrary.plist")?;

    remove_if_exists(afc, PHOTO_LIBRARY_PLIST_PATH).await?;
    write_afc_file(afc, PHOTO_LIBRARY_PLIST_PATH, &plist_bytes).await?;

    send_atc(
        &mut atc,
        &mut seq,
        trace_dir,
        deadline,
        dict([
            ("Session", Value::Integer(1.into())),
            ("Command", Value::String("FinishedSyncingMetadata".into())),
            (
                "Params",
                dict([
                    ("DataclassAnchors", dict([])),
                    ("SyncTypes", dict([("Keybag", Value::String("1".into()))])),
                ]),
            ),
        ]),
    )
    .await?;

    loop {
        let msg = recv_atc_plist(&mut atc, deadline).await?;
        match command_name(&msg).as_deref() {
            Some("SyncFinished") => break,
            Some("AssetManifest") => {
                let ids = extract_photo_asset_ids(&msg);
                if !ids.is_empty() {
                    send_atc(
                        &mut atc,
                        &mut seq,
                        trace_dir,
                        deadline,
                        dict([
                            ("Session", Value::Integer(1.into())),
                            ("Command", Value::String("SyncStatus".into())),
                            (
                                "Params",
                                dict([(
                                    "StatusMessage",
                                    Value::String("Syncing\nPreparing to copy items".into()),
                                )]),
                            ),
                        ]),
                    )
                    .await?;
                }
                for asset_id in ids {
                    let Some(src_path) = pending_map.remove(&asset_id) else {
                        send_atc(
                            &mut atc,
                            &mut seq,
                            trace_dir,
                            deadline,
                            dict([
                                ("Session", Value::Integer(1.into())),
                                ("Command", Value::String("FileComplete".into())),
                                (
                                    "Params",
                                    dict([
                                        ("AssetID", Value::String(asset_id)),
                                        ("AssetPath", Value::String(String::new())),
                                        ("Dataclass", Value::String("Photo".into())),
                                    ]),
                                ),
                            ]),
                        )
                        .await?;
                        continue;
                    };
                    let raw = tokio::fs::read(&src_path)
                        .await
                        .with_context(|| format!("reading photo {}", src_path.display()))?;
                    let mthmb_bytes = wrap_imth_v2(&raw)?;
                    send_photo_progress(&mut atc, &mut seq, trace_dir, deadline, &asset_id, 0.0)
                        .await?;
                    let stage_path = format!("/Airlock/Photo/{asset_id}");
                    remove_if_exists(afc, &stage_path).await?;
                    write_afc_file(afc, &stage_path, &mthmb_bytes).await?;
                    send_photo_progress(&mut atc, &mut seq, trace_dir, deadline, &asset_id, 1.0)
                        .await?;
                    send_atc(
                        &mut atc,
                        &mut seq,
                        trace_dir,
                        deadline,
                        dict([
                            ("Session", Value::Integer(1.into())),
                            ("Command", Value::String("FileComplete".into())),
                            (
                                "Params",
                                dict([
                                    ("AssetID", Value::String(asset_id.clone())),
                                    (
                                        "AssetPath",
                                        Value::String(format!("Photos/Thumbs/{asset_id}.mthmb")),
                                    ),
                                    ("Dataclass", Value::String("Photo".into())),
                                ]),
                            ),
                        ]),
                    )
                    .await?;
                }
            }
            Some("Ping") => {
                send_atc(
                    &mut atc,
                    &mut seq,
                    trace_dir,
                    deadline,
                    dict([
                        ("Session", Value::Integer(1.into())),
                        ("Command", Value::String("Pong".into())),
                    ]),
                )
                .await?;
            }
            Some("SyncFailed") => bail!("Photo sync failed on device: {msg:?}"),
            Some("ConnectionInvalid") => bail!("device closed Photo sync unexpectedly"),
            _ => {}
        }
    }

    let _ = send_atc(
        &mut atc,
        &mut seq,
        trace_dir,
        deadline,
        dict([
            ("Session", Value::Integer(1.into())),
            ("Command", Value::String("PowerAssertion".into())),
            ("Params", dict([("Enabled", Value::Boolean(false))])),
        ]),
    )
    .await;
    let _ = send_atc(
        &mut atc,
        &mut seq,
        trace_dir,
        deadline,
        dict([
            ("Session", Value::Integer(1.into())),
            ("Command", Value::String("ConnectionInvalid".into())),
        ]),
    )
    .await;

    Ok(())
}

/// Build the 65-byte `imth` v2 `.mthmb` container around raw JPG or PNG image bytes:
/// `raw + 0x00 + big_endian(0x0FC3, 0, len) + big_endian(0, 0x20, 0, 1, 12, len+1, 0,0,0,0, len+65, 2, 0x696D7468)`.
pub fn wrap_imth_v2(raw_image: &[u8]) -> Result<Vec<u8>> {
    let img_len = u32::try_from(raw_image.len()).context("image exceeds 4 GiB")?;
    let table_offset = img_len.checked_add(1).context("image size overflow")?;
    let total_size = img_len.checked_add(65).context("image size overflow")?;

    let mut out = Vec::with_capacity(raw_image.len() + 65);
    out.extend_from_slice(raw_image);
    out.push(0x00);

    // 12-byte entry table
    for word in [0x0000_0FC3u32, 0u32, img_len] {
        out.extend_from_slice(&word.to_be_bytes());
    }
    // 52-byte imth v2 footer
    let footer: [u32; 13] = [
        0,
        0x0000_0020,
        0,
        1,
        12,
        table_offset,
        0,
        0,
        0,
        0,
        total_size,
        2,
        0x696D_7468, // "imth"
    ];
    for word in footer {
        out.extend_from_slice(&word.to_be_bytes());
    }
    Ok(out)
}

/// Strip the 65-byte `imth` v2 trailer added by `wrap_imth_v2`, if present.
pub fn unwrap_imth_v2(data: &[u8]) -> &[u8] {
    if data.len() > 65 && data.ends_with(&0x696D_7468u32.to_be_bytes()) {
        let total_offset = data.len() - 12;
        let total = u32::from_be_bytes([
            data[total_offset],
            data[total_offset + 1],
            data[total_offset + 2],
            data[total_offset + 3],
        ]);
        if total as usize == data.len() && data[data.len() - 65] == 0x00 {
            return &data[..data.len() - 65];
        }
    }
    data
}

async fn ensure_current_library_uuid_plist(afc: &mut AfcClient, lib_uuid: &str) -> Result<()> {
    let mut root = Dictionary::new();
    root.insert("libraryUUID".into(), Value::String(lib_uuid.to_string()));
    let mut xml_bytes = Vec::new();
    plist::to_writer_xml(&mut xml_bytes, &Value::Dictionary(root))?;
    remove_if_exists(afc, CURRENT_LIBRARY_UUID_PATH).await?;
    write_afc_file(afc, CURRENT_LIBRARY_UUID_PATH, &xml_bytes).await
}

async fn read_existing_updates(afc: &mut AfcClient) -> Result<(String, Vec<Value>)> {
    let lib_uuid = if let Some(bytes) =
        read_afc_file_if_present(afc, CURRENT_LIBRARY_UUID_PATH, MAX_PLIST_BYTES).await?
        && let Ok(val) = plist::from_bytes::<Value>(&bytes)
        && let Some(u) = val
            .as_dictionary()
            .and_then(|d| d.get("libraryUUID"))
            .and_then(|v| v.as_string())
        && !u.is_empty()
    {
        u.to_string()
    } else {
        DEFAULT_LIBRARY_UUID.to_string()
    };

    let raw = match read_afc_file_if_present(afc, PHOTO_LIBRARY_LASTSYNCED_PATH, MAX_PLIST_BYTES)
        .await?
    {
        Some(b) => Some(b),
        None => read_afc_file_if_present(afc, PHOTO_LIBRARY_PLIST_PATH, MAX_PLIST_BYTES).await?,
    };
    let Some(bytes) = raw else {
        return Ok((lib_uuid, Vec::new()));
    };
    let val: Value = plist::from_bytes(&bytes).context("parsing PhotoLibrary.plist")?;
    let Some(dict) = val.as_dictionary() else {
        return Ok((lib_uuid, Vec::new()));
    };
    let effective_uuid = dict
        .get("libraryUUID")
        .and_then(|v| v.as_string())
        .filter(|s| !s.is_empty())
        .unwrap_or(&lib_uuid)
        .to_string();
    let updates = dict
        .get("updates")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    Ok((effective_uuid, updates))
}

fn append_uuids_to_album(
    updates: &mut Vec<Value>,
    album_name: &str,
    subclass: i64,
    new_uuids: &[String],
) -> Result<()> {
    for item in updates.iter_mut() {
        let Some(d) = item.as_dictionary_mut() else {
            continue;
        };
        let is_album = d
            .get("itemType")
            .and_then(|v| v.as_string())
            .is_some_and(|s| s == "Album");
        let name_matches = d
            .get("albumName")
            .and_then(|v| v.as_string())
            .is_some_and(|s| s == album_name);
        let sc = d
            .get("subclass")
            .and_then(|v| v.as_signed_integer())
            .unwrap_or(1);
        if is_album && name_matches && sc == subclass {
            if !d.contains_key("assetUUIDs") {
                d.insert("assetUUIDs".into(), Value::Array(Vec::new()));
            }
            if let Some(vec) = d.get_mut("assetUUIDs").and_then(|v| v.as_array_mut()) {
                for u in new_uuids {
                    vec.push(Value::String(u.clone()));
                }
            }
            return Ok(());
        }
    }

    let album_uuid = new_uppercase_uuid_v4()?;
    let asset_vals: Vec<Value> = new_uuids.iter().cloned().map(Value::String).collect();
    updates.push(dict([
        ("itemType", Value::String("Album".into())),
        ("uuid", Value::String(album_uuid)),
        ("albumName", Value::String(album_name.to_string())),
        ("subclass", Value::Integer(subclass.into())),
        ("assetUUIDs", Value::Array(asset_vals)),
    ]));
    Ok(())
}

fn summarize_updates(lib_uuid: &str, updates: &[Value]) -> PhotoLibrarySummary {
    let mut assets = Vec::new();
    let mut albums = Vec::new();
    for item in updates {
        let Some(d) = item.as_dictionary() else {
            continue;
        };
        match d.get("itemType").and_then(|v| v.as_string()) {
            Some("Asset") => {
                assets.push(PhotoAssetEntry {
                    uuid: d
                        .get("uuid")
                        .and_then(|v| v.as_string())
                        .unwrap_or("")
                        .to_string(),
                    original_file_name: d
                        .get("originalFileName")
                        .and_then(|v| v.as_string())
                        .unwrap_or("")
                        .to_string(),
                });
            }
            Some("Album") => {
                let asset_uuids = d
                    .get("assetUUIDs")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_string().map(ToString::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                albums.push(PhotoAlbumEntry {
                    uuid: d
                        .get("uuid")
                        .and_then(|v| v.as_string())
                        .unwrap_or("")
                        .to_string(),
                    album_name: d
                        .get("albumName")
                        .and_then(|v| v.as_string())
                        .unwrap_or("")
                        .to_string(),
                    subclass: d
                        .get("subclass")
                        .and_then(|v| v.as_signed_integer())
                        .unwrap_or(1),
                    asset_uuids,
                });
            }
            _ => {}
        }
    }
    PhotoLibrarySummary {
        library_uuid: lib_uuid.to_string(),
        assets,
        albums,
    }
}

async fn send_photo_progress(
    atc: &mut AtcClient,
    seq: &mut usize,
    trace_dir: &Path,
    deadline: Instant,
    asset_id: &str,
    progress: f64,
) -> Result<()> {
    send_atc(
        atc,
        seq,
        trace_dir,
        deadline,
        dict([
            ("Session", Value::Integer(1.into())),
            ("Command", Value::String("FileProgress".into())),
            (
                "Params",
                dict([
                    ("OverallProgress", Value::Real(progress)),
                    ("AssetProgress", Value::Real(progress)),
                    ("AssetID", Value::String(asset_id.into())),
                    ("Dataclass", Value::String("Photo".into())),
                ]),
            ),
        ]),
    )
    .await
}

fn extract_photo_asset_ids(value: &Value) -> Vec<String> {
    let Some(arr) = value
        .as_dictionary()
        .and_then(|d| d.get("Params"))
        .and_then(|v| v.as_dictionary())
        .and_then(|d| d.get("AssetManifest"))
        .and_then(|v| v.as_dictionary())
        .and_then(|d| d.get("Photo"))
        .and_then(|v| v.as_array())
    else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|item| {
            item.as_dictionary()
                .and_then(|d| d.get("AssetID"))
                .and_then(|v| v.as_string())
                .map(ToString::to_string)
        })
        .collect()
}
