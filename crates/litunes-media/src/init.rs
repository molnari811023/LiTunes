//! First sync (`media init`): prepare an iPhone that no computer has ever
//! synced with, so the ordinary `media add` / `smart-send` path can use it.
//!
//! Such a phone has no library identity, no `db_info` row and no Media anchor,
//! and every Media write stops at `read_db_info_over_afc`. `init` gives it what
//! Apple Devices gives a phone it adopts with Music sync off, and nothing more:
//!
//! - the prefs pair (`iTunesPrefs` + `iTunesPrefs.plist`) with a generated
//!   identity, so a later Apple Devices connection sees another library
//!   instead of adopting the phone silently;
//! - one ATC session whose operation file holds `update_db_info` and the
//!   hidden library playlist, named after the phone and empty.
//!
//! No track is sent. The order keeps the phone unwritten until it has accepted
//! the session: inspect (read-only), connect ATC, wait for `ReadyForSync`, and
//! only then write the prefs, create the folders and stage the operation pair.
//!
//! The logic is ported from the MIT-licensed `rustunes`
//! (`engine/execution/init.rs`), rebuilt on LiTunes' own ATC/AFC/signing code.

use crate::afc_io::read_file_if_present;
use crate::atc::{
    AtcClient, command_name, dict, ensure_dir, random_nonzero_i64, remove_if_exists,
    with_media_db_ro, write_afc_file,
};
use crate::prefs::{self, LibraryIdentity};
use crate::signing::{FixedHostSession, HOST_REQUEST};
use anyhow::{Context, Result, bail, ensure};
use idevice::afc::{AfcClient, errors::AfcError};
use idevice::{IdeviceError, IdeviceService};
use litunes_core::{connect_provider, read_device_summary};
use plist::{Date, Dictionary, Value};
use rusqlite::OptionalExtension;
use serde::Serialize;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::time::{Instant, timeout_at};

const SESSION_TIMEOUT: Duration = Duration::from_secs(300);
const READ_BACK_ATTEMPTS: usize = 12;
const READ_BACK_FIRST_PAUSE: Duration = Duration::from_millis(250);
const READ_BACK_MAX_PAUSE: Duration = Duration::from_secs(4);

const PREFS_PATH: &str = "/iTunes_Control/iTunes/iTunesPrefs";
const PREFS_PLIST_PATH: &str = "/iTunes_Control/iTunes/iTunesPrefs.plist";
const PREFS_TMP_PATH: &str = "/iTunes_Control/iTunes/iTunesPrefs.tmp";
const PREFS_PLIST_TMP_PATH: &str = "/iTunes_Control/iTunes/iTunesPrefs.plist.tmp";
const SYNC_MEDIA_DIR: &str = "/iTunes_Control/Sync/Media";
const STAGED_PLIST: &str = "/iTunes_Control/Sync/Media/Sync_00000000.plist";
const STAGED_CIG: &str = "/iTunes_Control/Sync/Media/Sync_00000000.plist.cig";

const FOLDERS: [&str; 4] = [
    "/iTunes_Control",
    "/iTunes_Control/iTunes",
    "/iTunes_Control/Sync",
    SYNC_MEDIA_DIR,
];

/// What `init` may do with the phone, judged from a read-only inspection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InitReadiness {
    /// No `db_info` row and no library identity: nothing has synced this phone.
    NeverSynced,
    /// `init` (or another host) began, but the first session did not finish.
    InitUnfinished,
    /// A library owns the phone and its database records a sync: do not write.
    AlreadyInitialised,
}

/// A row of the hidden library playlist, read back after the session.
#[derive(Clone, Debug, Serialize)]
pub struct LibraryPlaylist {
    pub pid: i64,
    pub name: String,
    pub is_hidden: bool,
}

/// The Media-relevant state of `MediaLibrary.sqlitedb`.
#[derive(Clone, Debug, Serialize)]
pub struct DbState {
    pub db_info_rows: usize,
    pub db_info: Option<(i64, i64)>,
    pub media_anchor: Option<String>,
    pub library_playlist: Option<LibraryPlaylist>,
}

/// The read-only plan `media init` shows before writing anything.
#[derive(Clone, Debug, Serialize)]
pub struct InitPlan {
    pub device_name: String,
    pub product: String,
    pub readiness: InitReadiness,
    pub database_pid: i64,
    pub library_playlist_pid: i64,
    pub library_id: String,
    pub host_name: String,
    /// Prefs files absent on the phone, to be written after `ReadyForSync`.
    pub write_prefs: Vec<String>,
    /// Folders absent on the phone.
    pub create_folders: Vec<String>,
    /// Interrupted-staging leftovers this run removes.
    pub remove_leftovers: Vec<String>,
    /// Whether the session inserts the hidden library playlist.
    pub insert_playlist: bool,
    pub db_info_rows_before: usize,
    pub media_anchor_before: Option<String>,
    /// Files found in `Sync/Media`; only our own staged pair may be there.
    pub sync_media_files: Vec<String>,
    #[serde(skip)]
    catalog_id: u64,
    #[serde(skip)]
    user_id: u64,
}

/// The result of an executed `init`.
#[derive(Clone, Debug, Serialize)]
pub struct InitReport {
    pub device_name: String,
    pub product: String,
    pub readiness_before: InitReadiness,
    pub database_pid: i64,
    pub library_playlist_pid: i64,
    pub library_id: String,
    pub write_prefs: Vec<String>,
    pub create_folders: Vec<String>,
    pub remove_leftovers: Vec<String>,
    pub media_anchor_after: Option<String>,
    pub db_info_after: Option<(i64, i64)>,
    pub library_playlist_kept: bool,
    pub confirmed: bool,
}

struct Inspection {
    device_name: String,
    product_type: String,
    product_version: String,
    build_version: String,
    prefs_raw: Option<Vec<u8>>,
    prefs_plist: Option<Vec<u8>>,
    prefs_identity: Option<LibraryIdentity>,
    db: Option<DbState>,
    present: Vec<&'static str>,
    sync_media_files: Vec<String>,
}

impl Inspection {
    fn has(&self, path: &str) -> bool {
        self.present.iter().any(|present| *present == path)
    }

    fn product(&self) -> String {
        format!(
            "{}, iOS {} ({})",
            self.product_type, self.product_version, self.build_version
        )
    }
}

async fn path_exists(afc: &mut AfcClient, path: &str) -> Result<bool> {
    match afc.get_file_info(path).await {
        Ok(_) => Ok(true),
        Err(IdeviceError::Afc(AfcError::ObjectNotFound)) => Ok(false),
        Err(error) => Err(error).with_context(|| format!("stat AFC path {path}")),
    }
}

async fn list_names(afc: &mut AfcClient, path: &str) -> Result<Option<Vec<String>>> {
    match afc.list_dir(path).await {
        Ok(names) => Ok(Some(names)),
        Err(IdeviceError::Afc(AfcError::ObjectNotFound)) => Ok(None),
        Err(error) => Err(error).with_context(|| format!("listing AFC path {path}")),
    }
}

async fn read_db_state(afc: &mut AfcClient) -> Result<Option<DbState>> {
    with_media_db_ro(afc, |conn| {
        let db_info_rows: i64 = conn.query_row("SELECT count(*) FROM db_info", [], |row| row.get(0))?;
        let db_info_rows = usize::try_from(db_info_rows).context("negative db_info count")?;
        let db_info = if db_info_rows == 1 {
            Some(conn.query_row(
                "SELECT db_pid, primary_container_pid FROM db_info",
                [],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
            )?)
        } else {
            None
        };
        let media_anchor: Option<String> = conn
            .query_row(
                "SELECT value FROM _MLDatabaseProperties WHERE key='MLSyncClientSyncAnchor'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        let library_playlist = match db_info {
            Some((_, playlist_pid)) => conn
                .query_row(
                    "SELECT container_pid, name, is_hidden FROM container WHERE container_pid = ?1",
                    [playlist_pid],
                    |row| {
                        Ok(LibraryPlaylist {
                            pid: row.get(0)?,
                            name: row.get(1)?,
                            is_hidden: row.get::<_, i64>(2)? != 0,
                        })
                    },
                )
                .optional()?,
            None => None,
        };
        Ok(DbState {
            db_info_rows,
            db_info,
            media_anchor,
            library_playlist,
        })
    })
    .await
}

async fn inspect(afc: &mut AfcClient, summary_name: &str) -> Result<Inspection> {
    let prefs_raw = read_file_if_present(afc, PREFS_PATH, 1024 * 1024).await?;
    let prefs_plist = read_file_if_present(afc, PREFS_PLIST_PATH, 1024 * 1024).await?;

    // One usable copy is enough to keep its identity; both must agree when both
    // are present. An unreadable pair is refused rather than overwritten.
    let mut prefs_identity: Option<LibraryIdentity> = None;
    for (path, bytes) in [("iTunesPrefs", &prefs_raw), ("iTunesPrefs.plist", &prefs_plist)] {
        if let Some(bytes) = bytes {
            let identity = prefs::parse_identity(bytes)
                .with_context(|| format!("reading the library identity from {path}"))?;
            match &prefs_identity {
                Some(previous) => previous.ensure_matches(&identity)?,
                None => prefs_identity = Some(identity),
            }
        }
    }

    let mut present = Vec::new();
    for path in [
        "/iTunes_Control",
        "/iTunes_Control/iTunes",
        PREFS_PATH,
        PREFS_PLIST_PATH,
        PREFS_TMP_PATH,
        PREFS_PLIST_TMP_PATH,
        "/iTunes_Control/Music",
        "/iTunes_Control/Sync",
        SYNC_MEDIA_DIR,
        "/iTunes_Control/Artwork",
        "/Airlock",
        "/Airlock/Media",
    ] {
        if path_exists(afc, path).await? {
            present.push(path);
        }
    }

    let sync_media_files = list_names(afc, SYNC_MEDIA_DIR)
        .await?
        .unwrap_or_default()
        .into_iter()
        .filter(|name| name != "." && name != "..")
        .collect();

    let db = read_db_state(afc).await?;

    Ok(Inspection {
        device_name: summary_name.to_string(),
        product_type: String::new(),
        product_version: String::new(),
        build_version: String::new(),
        prefs_raw,
        prefs_plist,
        prefs_identity,
        db,
        present,
        sync_media_files,
    })
}

/// Inspect the phone (read-only) and build the plan `media init` shows.
pub async fn plan_init(udid: Option<&str>, host_name: &str) -> Result<InitPlan> {
    ensure!(
        !host_name.trim().is_empty(),
        "host name must not be empty"
    );
    let summary = read_device_summary(udid)
        .await
        .context("reading the device summary (is the iPhone unlocked and trusted?)")?;
    let (_dev, provider) = connect_provider(udid).await?;
    let mut afc = AfcClient::connect(&*provider)
        .await
        .context("connecting AFC to inspect the phone")?;
    let mut inspection = inspect(&mut afc, &summary.device_name).await?;
    inspection.device_name = if summary.device_name.is_empty() {
        "iPhone".to_string()
    } else {
        summary.device_name.clone()
    };
    inspection.product_type = summary.product_type.clone();
    inspection.product_version = summary.product_version.clone();
    inspection.build_version = summary.build_version.clone();
    build_plan(inspection, host_name)
}

fn build_plan(inspection: Inspection, host_name: &str) -> Result<InitPlan> {
    let product = inspection.product();
    let device_name = inspection.device_name.clone();
    let db_info_rows_before = inspection.db.as_ref().map_or(0, |db| db.db_info_rows);
    let media_anchor_before = inspection
        .db
        .as_ref()
        .and_then(|db| db.media_anchor.clone());
    ensure!(
        db_info_rows_before <= 1,
        "this phone's db_info holds more than one row ({}); init refuses to touch it",
        db_info_rows_before
    );

    let db_synced = inspection
        .db
        .as_ref()
        .is_some_and(|db| db.db_info_rows == 1 && db.media_anchor.as_deref().is_some_and(|a| a != "0"));
    if db_synced {
        let (database_pid, library_playlist_pid) =
            inspection.db.as_ref().and_then(|db| db.db_info).unwrap_or((0, 0));
        let library_id = inspection
            .prefs_identity
            .as_ref()
            .map(|identity| identity.library_id().to_string())
            .unwrap_or_default();
        return Ok(InitPlan {
            device_name: device_name.clone(),
            product: product.clone(),
            readiness: InitReadiness::AlreadyInitialised,
            database_pid,
            library_playlist_pid,
            library_id,
            host_name: host_name.to_string(),
            write_prefs: Vec::new(),
            create_folders: Vec::new(),
            remove_leftovers: Vec::new(),
            insert_playlist: false,
            db_info_rows_before,
            media_anchor_before,
            sync_media_files: inspection.sync_media_files,
            catalog_id: 0,
            user_id: 0,
        });
    }

    // Only our own staged pair may sit in `Sync/Media`; anything else belongs
    // to another host and init leaves the phone alone.
    for name in &inspection.sync_media_files {
        ensure!(
            name == "Sync_00000000.plist" || name == "Sync_00000000.plist.cig",
            "Sync/Media contains a foreign file ({name}); init refuses to touch it"
        );
    }

    let (database_pid, library_playlist_pid) = match inspection.db.as_ref().and_then(|db| db.db_info) {
        Some((database_pid, library_playlist_pid)) => (database_pid, library_playlist_pid),
        None => {
            let mut database_pid = random_nonzero_i64();
            let mut library_playlist_pid = random_nonzero_i64();
            while library_playlist_pid == database_pid {
                library_playlist_pid = random_nonzero_i64();
            }
            // Keep them positive; the phone stores signed 64-bit PIDs.
            if database_pid < 0 {
                database_pid = -database_pid;
            }
            if library_playlist_pid < 0 || library_playlist_pid == database_pid {
                library_playlist_pid = database_pid.saturating_add(1);
            }
            (database_pid, library_playlist_pid)
        }
    };

    let prefs = match inspection.prefs_identity.as_ref() {
        Some(identity) => prefs::adoption(
            identity.catalog_id(),
            identity.user_id(),
            host_name,
        )?,
        None => {
            let (catalog_id, user_id) = prefs::generate_identity();
            prefs::adoption(catalog_id, user_id, host_name)?
        }
    };
    let identity = prefs.identity()?;

    let write_prefs = [
        (PREFS_PATH, inspection.prefs_raw.is_some()),
        (PREFS_PLIST_PATH, inspection.prefs_plist.is_some()),
    ]
    .into_iter()
    .filter_map(|(path, present)| (!present).then_some(path.to_string()))
    .collect();

    let create_folders = FOLDERS
        .into_iter()
        .filter(|folder| !inspection.has(folder))
        .map(ToString::to_string)
        .collect();

    let mut remove_leftovers = Vec::new();
    for name in &inspection.sync_media_files {
        remove_leftovers.push(format!("{SYNC_MEDIA_DIR}/{name}"));
    }
    for path in [PREFS_TMP_PATH, PREFS_PLIST_TMP_PATH] {
        if inspection.has(path) {
            remove_leftovers.push(path.to_string());
        }
    }

    let insert_playlist = inspection
        .db
        .as_ref()
        .and_then(|db| db.library_playlist.as_ref())
        .is_none_or(|playlist| playlist.pid != library_playlist_pid);

    let readiness = if db_info_rows_before == 0 && inspection.prefs_identity.is_none() {
        InitReadiness::NeverSynced
    } else {
        InitReadiness::InitUnfinished
    };

    Ok(InitPlan {
        device_name,
        product,
        readiness,
        database_pid,
        library_playlist_pid,
        library_id: identity.library_id().to_string(),
        host_name: host_name.to_string(),
        write_prefs,
        create_folders,
        remove_leftovers,
        insert_playlist,
        db_info_rows_before,
        media_anchor_before,
        sync_media_files: inspection.sync_media_files,
        catalog_id: identity.catalog_id(),
        user_id: identity.user_id(),
    })
}

/// Execute a plan produced by [`plan_init`]. The phone is written only after
/// the ATC session reaches `ReadyForSync`, and only the files the plan named.
pub async fn run_init(udid: Option<&str>, plan: &InitPlan) -> Result<InitReport> {
    ensure!(
        plan.readiness != InitReadiness::AlreadyInitialised,
        "this phone is already synced with a music library (Media anchor {}); init does not write",
        plan.media_anchor_before.as_deref().unwrap_or("present")
    );
    let prefs = prefs::adoption(plan.catalog_id, plan.user_id, &plan.host_name)?;
    let identity = prefs.identity()?;
    ensure!(
        identity.library_id() == plan.library_id,
        "the plan's library identity changed; run the plan again"
    );

    let (_dev, provider) = connect_provider(udid).await?;
    let mut afc = AfcClient::connect(&*provider)
        .await
        .context("connecting AFC to prepare the first sync")?;

    // Judge the phone again: it may have changed while the plan was shown.
    let current = read_db_state(&mut afc).await?;
    if let Some(current) = &current {
        ensure!(
            current.db_info_rows <= 1,
            "the phone's db_info changed while the plan was shown; run init again"
        );
        ensure!(
            current.media_anchor.as_deref().is_none_or(|anchor| anchor == "0"),
            "the phone received a sync while the plan was shown; init does not write"
        );
    }
    // Prefs that appeared meanwhile must be exactly ours.
    for (path, expected) in [(PREFS_PATH, &prefs.raw), (PREFS_PLIST_PATH, &prefs.plist)] {
        if let Some(found) = read_file_if_present(&mut afc, path, 1024 * 1024).await? {
            ensure!(
                &found == expected,
                "{path} on the phone changed while the plan was shown; init does not overwrite it"
            );
        }
    }

    let deadline = Instant::now() + SESSION_TIMEOUT;
    let mut atc = timeout_at(deadline, AtcClient::connect(&*provider))
        .await
        .context("connecting com.apple.atc timed out")?
        .context("connecting com.apple.atc")?;
    let (anchor, voice_anchor, grappa) =
        init_handshake(&mut atc, &identity, &plan.host_name, deadline).await?;
    ensure!(
        anchor == 0,
        "the phone reported Media anchor {anchor} instead of 0; it is already initialised"
    );

    // From here on the phone is written. Remove only our own interrupted
    // staging leftovers, then complete the prefs pair and the folders.
    for name in &plan.sync_media_files {
        ensure!(
            name == "Sync_00000000.plist" || name == "Sync_00000000.plist.cig",
            "Sync/Media gained a foreign file ({name}); nothing written"
        );
    }
    for path in [STAGED_PLIST, STAGED_CIG, PREFS_TMP_PATH, PREFS_PLIST_TMP_PATH] {
        remove_if_exists(&mut afc, path).await?;
    }
    for folder in [
        "/iTunes_Control",
        "/iTunes_Control/iTunes",
        "/iTunes_Control/Sync",
        SYNC_MEDIA_DIR,
    ] {
        ensure_dir(&mut afc, folder).await?;
    }
    for (path, bytes) in [(PREFS_PATH, &prefs.raw), (PREFS_PLIST_PATH, &prefs.plist)] {
        let present = read_file_if_present(&mut afc, path, 1024 * 1024).await?;
        match present {
            Some(found) => ensure!(
                &found == bytes,
                "{path} on the phone holds other contents; nothing written"
            ),
            None => write_afc_file(&mut afc, path, bytes).await?,
        }
    }

    let operation = first_session_operation(
        plan.database_pid,
        plan.library_playlist_pid,
        &plan.device_name,
        plan.insert_playlist,
        SystemTime::now(),
    )?;
    let signature = FixedHostSession::from_reply(&HOST_REQUEST, &grappa)?.sign(&operation)?;
    remove_if_exists(&mut afc, STAGED_PLIST).await?;
    write_afc_file(&mut afc, STAGED_PLIST, &operation).await?;
    remove_if_exists(&mut afc, STAGED_CIG).await?;
    write_afc_file(&mut afc, STAGED_CIG, &signature).await?;

    atc.send_plist(
        &dict([
            ("Session", Value::Integer(1.into())),
            ("Command", Value::String("FinishedSyncingMetadata".into())),
            (
                "Params",
                dict([
                    (
                        "DataclassAnchors",
                        dict([
                            ("Media", Value::String("1".into())),
                            ("VoiceMemo", Value::String(voice_anchor)),
                        ]),
                    ),
                    (
                        "SyncTypes",
                        dict([
                            ("Media", Value::String("1".into())),
                            ("Book", Value::String("0".into())),
                            ("Keybag", Value::String("1".into())),
                        ]),
                    ),
                ]),
            ),
        ]),
        deadline,
    )
    .await?;

    loop {
        let msg = atc.recv_plist(deadline).await?;
        match command_name(&msg).as_deref() {
            Some("SyncFinished") => break,
            Some("SyncFailed") => bail!("the phone rejected the first sync: {msg:?}"),
            Some("ConnectionInvalid") => {
                bail!("the phone closed the first sync before SyncFinished")
            }
            Some("Ping") => {
                atc.send_plist(
                    &dict([
                        ("Session", Value::Integer(1.into())),
                        ("Command", Value::String("Pong".into())),
                    ]),
                    deadline,
                )
                .await?;
            }
            Some("AssetManifest") => {
                // A first session carries no track; acknowledge any asset the
                // phone still asks for rather than leaving the session open.
                for asset_id in asset_ids(&msg) {
                    atc.send_plist(
                        &dict([
                            ("Session", Value::Integer(1.into())),
                            ("Command", Value::String("FileComplete".into())),
                            (
                                "Params",
                                dict([
                                    ("AssetID", Value::String(asset_id)),
                                    ("AssetPath", Value::String(String::new())),
                                    ("Dataclass", Value::String("Media".into())),
                                ]),
                            ),
                        ]),
                        deadline,
                    )
                    .await?;
                }
            }
            _ => {}
        }
    }

    // The phone may still be committing its database after SyncFinished.
    let (db_info_after, media_anchor_after, library_playlist_kept) =
        read_back(&mut afc, plan).await?;
    ensure!(
        db_info_after == Some((plan.database_pid, plan.library_playlist_pid)),
        "the first session finished, but db_info reads {db_info_after:?} instead of ({}, {}); \
         run `litunes media init --dry-run` in a moment",
        plan.database_pid,
        plan.library_playlist_pid
    );
    ensure!(
        media_anchor_after.as_deref() == Some("1"),
        "the first session finished, but the Media anchor reads {media_anchor_after:?} instead of Some(\"1\")"
    );

    Ok(InitReport {
        device_name: plan.device_name.clone(),
        product: plan.product.clone(),
        readiness_before: plan.readiness,
        database_pid: plan.database_pid,
        library_playlist_pid: plan.library_playlist_pid,
        library_id: plan.library_id.clone(),
        write_prefs: plan.write_prefs.clone(),
        create_folders: plan.create_folders.clone(),
        remove_leftovers: plan.remove_leftovers.clone(),
        media_anchor_after,
        db_info_after,
        library_playlist_kept,
        confirmed: true,
    })
}

async fn read_back(
    afc: &mut AfcClient,
    plan: &InitPlan,
) -> Result<(Option<(i64, i64)>, Option<String>, bool)> {
    let started = Instant::now();
    let mut pause = READ_BACK_FIRST_PAUSE;
    let mut last = (None, None, false);
    for attempt in 1..=READ_BACK_ATTEMPTS {
        match read_db_state(afc).await {
            Ok(Some(state)) => {
                let kept = state.library_playlist.as_ref().is_some_and(|playlist| {
                    playlist.pid == plan.library_playlist_pid
                        && playlist.is_hidden
                        && playlist.name == plan.device_name
                });
                last = (
                    state.db_info,
                    state.media_anchor.clone(),
                    kept,
                );
                if state.db_info == Some((plan.database_pid, plan.library_playlist_pid))
                    && state.media_anchor.as_deref() == Some("1")
                {
                    return Ok(last);
                }
            }
            Ok(None) => last = (None, None, false),
            Err(error) if attempt < READ_BACK_ATTEMPTS => {
                let _ = error;
            }
            Err(error) => {
                return Err(error).context(format!(
                    "reading the database back after {:.1} s",
                    started.elapsed().as_secs_f64()
                ));
            }
        }
        if attempt < READ_BACK_ATTEMPTS {
            tokio::time::sleep(pause).await;
            pause = (pause * 2).min(READ_BACK_MAX_PAUSE);
        }
    }
    Ok(last)
}

async fn init_handshake(
    atc: &mut AtcClient,
    identity: &LibraryIdentity,
    host_name: &str,
    deadline: Instant,
) -> Result<(u32, String, Vec<u8>)> {
    atc.send_plist(
        &dict([
            ("Session", Value::Integer(0.into())),
            ("Command", Value::String("PowerAssertion".into())),
            ("Params", dict([("Enabled", Value::Boolean(true))])),
        ]),
        deadline,
    )
    .await?;
    atc.send_plist(
        &dict([
            ("Session", Value::Integer(0.into())),
            ("Command", Value::String("Capabilities".into())),
            (
                "Params",
                dict([("LibraryID", Value::String(identity.library_id().into()))]),
            ),
        ]),
        deadline,
    )
    .await?;
    atc.send_plist(&init_request(identity, host_name), deadline)
        .await?;
    atc.send_plist(
        &dict([
            ("Session", Value::Integer(1.into())),
            ("Command", Value::String("Ping".into())),
        ]),
        deadline,
    )
    .await?;

    loop {
        let msg = atc.recv_plist(deadline).await?;
        match command_name(&msg).as_deref() {
            Some("ReadyForSync") => {
                let params = msg
                    .as_dictionary()
                    .and_then(|dict| dict.get("Params"))
                    .and_then(Value::as_dictionary);
                let anchor = params
                    .and_then(|params| params.get("DataclassAnchors"))
                    .and_then(Value::as_dictionary)
                    .and_then(|anchors| anchors.get("Media"))
                    .and_then(Value::as_string)
                    .unwrap_or("0")
                    .parse::<u32>()
                    .unwrap_or(0);
                let voice_anchor = params
                    .and_then(|params| params.get("DataclassAnchors"))
                    .and_then(Value::as_dictionary)
                    .and_then(|anchors| anchors.get("VoiceMemo"))
                    .and_then(Value::as_string)
                    .filter(|value| value.bytes().all(|b| b.is_ascii_digit()))
                    .unwrap_or("1")
                    .to_string();
                let grappa = params
                    .and_then(|params| params.get("DeviceInfo"))
                    .and_then(Value::as_dictionary)
                    .and_then(|info| info.get("Grappa"))
                    .and_then(Value::as_data)
                    .context("ReadyForSync missing DeviceInfo.Grappa")?
                    .to_vec();
                return Ok((anchor, voice_anchor, grappa));
            }
            Some("SyncFailed") => bail!("the phone rejected the first sync: {msg:?}"),
            Some("ConnectionInvalid") => bail!("the phone closed the session before ReadyForSync"),
            Some("Ping") => {
                atc.send_plist(
                    &dict([
                        ("Session", Value::Integer(1.into())),
                        ("Command", Value::String("Pong".into())),
                    ]),
                    deadline,
                )
                .await?;
            }
            _ => {}
        }
    }
}

fn init_request(identity: &LibraryIdentity, host_name: &str) -> Value {
    dict([
        ("Session", Value::Integer(1.into())),
        ("Command", Value::String("RequestingSync".into())),
        (
            "Params",
            dict([
                (
                    "HostInfo",
                    dict([
                        ("Grappa", Value::Data(HOST_REQUEST.to_vec())),
                        ("Version", Value::String("13.2.4.123".into())),
                        (
                            "LibraryID",
                            Value::String(identity.library_id().to_string()),
                        ),
                        ("SyncHostName", Value::String(host_name.to_string())),
                        (
                            "SyncedDataclasses",
                            Value::Array(vec![Value::String("Media".into())]),
                        ),
                        ("WindowsOSVersion", Value::String("10.0".into())),
                        ("Type", Value::String("iTunes".into())),
                        ("Wakeable", Value::Integer(0.into())),
                        (
                            "SyncedAssetTypes",
                            Value::Array(vec![Value::String("Music".into())]),
                        ),
                    ]),
                ),
                (
                    "DataclassAnchors",
                    dict([
                        ("Media", Value::String("0".into())),
                        ("VoiceMemo", Value::String("1".into())),
                    ]),
                ),
                (
                    "Dataclasses",
                    Value::Array(vec![
                        Value::String("Media".into()),
                        Value::String("Book".into()),
                        Value::String("Keybag".into()),
                    ]),
                ),
            ]),
        ),
    ])
}

fn first_session_operation(
    database_pid: i64,
    library_playlist_pid: i64,
    device_name: &str,
    insert_playlist: bool,
    timestamp: SystemTime,
) -> Result<Vec<u8>> {
    ensure!(
        database_pid != 0 && library_playlist_pid != 0 && database_pid != library_playlist_pid,
        "first-session PIDs must be nonzero and distinct"
    );
    ensure!(
        !device_name.trim().is_empty()
            && device_name.len() <= 255
            && !device_name.chars().any(char::is_control),
        "device name must be 1..=255 bytes of non-control text"
    );
    let seconds = timestamp
        .duration_since(UNIX_EPOCH)
        .context("timestamp before 1970")?
        .as_secs();
    let created = Date::from(UNIX_EPOCH + Duration::from_secs(seconds));

    let mut operations = vec![dict([
        ("operation", Value::String("update_db_info".into())),
        ("pid", Value::Integer(database_pid.into())),
        (
            "db_info",
            dict([(
                "primary_container_pid",
                Value::Integer(library_playlist_pid.into()),
            )]),
        ),
    ])];
    if insert_playlist {
        let container = dict([
            ("name", Value::String(device_name.to_string())),
            ("date_created", Value::Date(created)),
            ("date_modified", Value::Date(created)),
            ("is_hidden", Value::Boolean(true)),
        ]);
        let container_ui = dict([
            ("play_order", Value::Integer(1.into())),
            ("album_field_order", Value::Integer(0.into())),
            ("repeat_mode", Value::Integer(0.into())),
            ("is_reversed", Value::Boolean(false)),
            ("shuffle_items", Value::Boolean(false)),
            ("has_been_shuffled", Value::Boolean(false)),
        ]);
        operations.push(dict([
            ("operation", Value::String("insert_playlist".into())),
            (
                "pid",
                Value::Integer(library_playlist_pid.into()),
            ),
            ("container", container),
            ("container_ui", container_ui),
            ("item_to_container", Value::Array(Vec::new())),
        ]));
    }

    let mut envelope = Dictionary::new();
    envelope.insert("revision".into(), 1_u64.into());
    envelope.insert("timestamp".into(), Value::Date(created));
    envelope.insert("operations".into(), Value::Array(operations));
    let mut bytes = Vec::new();
    Value::Dictionary(envelope).to_writer_binary(&mut bytes)?;
    Ok(bytes)
}

fn asset_ids(msg: &Value) -> Vec<String> {
    let Some(array) = msg
        .as_dictionary()
        .and_then(|dict| dict.get("Params"))
        .and_then(Value::as_dictionary)
        .and_then(|params| params.get("AssetManifest"))
        .and_then(Value::as_dictionary)
        .and_then(|manifest| manifest.get("Media"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    array
        .iter()
        .filter_map(|item| {
            item.as_dictionary()
                .and_then(|dict| dict.get("AssetID"))
                .and_then(Value::as_string)
                .map(ToString::to_string)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn the_first_session_plist_has_the_two_operations() {
        let time = UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        let bytes = first_session_operation(0x1122, 0x3344, "iPhone", true, time).unwrap();
        assert!(bytes.starts_with(b"bplist00"));
        let value = Value::from_reader(Cursor::new(&bytes)).unwrap();
        let root = value.as_dictionary().unwrap();
        assert_eq!(root["revision"].as_unsigned_integer(), Some(1));
        let operations = root["operations"].as_array().unwrap();
        assert_eq!(operations.len(), 2);

        let db = operations[0].as_dictionary().unwrap();
        assert_eq!(db["operation"].as_string(), Some("update_db_info"));
        assert_eq!(db["pid"].as_signed_integer(), Some(0x1122));
        assert_eq!(
            db["db_info"].as_dictionary().unwrap()["primary_container_pid"].as_signed_integer(),
            Some(0x3344)
        );

        let playlist = operations[1].as_dictionary().unwrap();
        assert_eq!(playlist["operation"].as_string(), Some("insert_playlist"));
        assert_eq!(playlist["pid"].as_signed_integer(), Some(0x3344));
        let container = playlist["container"].as_dictionary().unwrap();
        assert_eq!(container["name"].as_string(), Some("iPhone"));
        assert_eq!(container["is_hidden"].as_boolean(), Some(true));
        assert!(playlist["item_to_container"].as_array().unwrap().is_empty());
    }

    #[test]
    fn a_retry_can_skip_the_playlist_insert() {
        let time = UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        let bytes = first_session_operation(0x1122, 0x3344, "iPhone", false, time).unwrap();
        let value = Value::from_reader(Cursor::new(&bytes)).unwrap();
        let operations = value.as_dictionary().unwrap()["operations"]
            .as_array()
            .unwrap();
        assert_eq!(operations.len(), 1);
    }

    #[test]
    fn refuses_zero_or_equal_pids() {
        let time = UNIX_EPOCH;
        assert!(first_session_operation(0, 1, "iPhone", true, time).is_err());
        assert!(first_session_operation(1, 0, "iPhone", true, time).is_err());
        assert!(first_session_operation(7, 7, "iPhone", true, time).is_err());
    }
}
