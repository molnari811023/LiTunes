//! Shared `com.apple.atc` plist framing and AFC write/DB-identity helpers.

use crate::afc_io::{MAX_DB_BYTES, read_file_if_present};
use anyhow::{Context, Result, bail, ensure};
use idevice::{
    Idevice, IdeviceError, IdeviceService, ReadWrite,
    afc::{AfcClient, errors::AfcError, opcode::AfcFopenMode},
};
use plist::{Dictionary, Value};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use std::{
    borrow::Cow,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::{Instant, timeout_at},
};

const MAX_ATC_FRAME: usize = 16 * 1024 * 1024;

pub struct AtcClient {
    stream: Box<dyn ReadWrite>,
}

impl IdeviceService for AtcClient {
    fn service_name() -> Cow<'static, str> {
        "com.apple.atc".into()
    }

    async fn from_stream(idevice: Idevice) -> Result<Self, IdeviceError> {
        let stream = idevice.get_socket().ok_or(IdeviceError::NoEstablishedConnection)?;
        Ok(Self { stream })
    }
}

impl AtcClient {
    pub async fn send_plist(&mut self, value: &Value, deadline: Instant) -> Result<()> {
        let mut body = Vec::new();
        plist::to_writer_binary(&mut body, value).context("encoding ATC plist")?;
        let mut frame = Vec::with_capacity(4 + body.len());
        frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
        frame.extend_from_slice(&body);
        timeout_at(deadline, self.stream.write_all(&frame))
            .await
            .context("timed out writing ATC frame")?
            .context("writing ATC frame")?;
        timeout_at(deadline, self.stream.flush())
            .await
            .context("timed out flushing ATC frame")?
            .context("flushing ATC frame")?;
        Ok(())
    }

    pub async fn recv_plist(&mut self, deadline: Instant) -> Result<Value> {
        let mut len_buf = [0u8; 4];
        timeout_at(deadline, self.stream.read_exact(&mut len_buf))
            .await
            .context("timed out reading ATC frame length")?
            .context("reading ATC frame length")?;
        let len = u32::from_le_bytes(len_buf) as usize;
        ensure!(len > 0 && len <= MAX_ATC_FRAME, "invalid ATC frame length {len}");
        let mut body = vec![0u8; len];
        timeout_at(deadline, self.stream.read_exact(&mut body))
            .await
            .context("timed out reading ATC frame body")?
            .context("reading ATC frame body")?;
        plist::from_bytes::<Value>(&body).context("decoding incoming ATC plist")
    }
}

pub fn dict<I>(pairs: I) -> Value
where
    I: IntoIterator<Item = (&'static str, Value)>,
{
    let mut d = Dictionary::new();
    for (k, v) in pairs {
        d.insert(k.to_string(), v);
    }
    Value::Dictionary(d)
}

pub fn command_name(value: &Value) -> Option<String> {
    value
        .as_dictionary()
        .and_then(|d| d.get("Command"))
        .and_then(|v| v.as_string())
        .map(ToString::to_string)
}

pub async fn ensure_dir(afc: &mut AfcClient, path: &str) -> Result<()> {
    match afc.mk_dir(path).await {
        Ok(()) => Ok(()),
        Err(IdeviceError::Afc(AfcError::ObjectExists)) => Ok(()),
        Err(e) => Err(e).with_context(|| format!("creating AFC directory {path}")),
    }
}

pub async fn remove_if_exists(afc: &mut AfcClient, path: &str) -> Result<()> {
    match afc.remove(path).await {
        Ok(()) => Ok(()),
        Err(IdeviceError::Afc(AfcError::ObjectNotFound)) => Ok(()),
        Err(e) => Err(e).with_context(|| format!("removing AFC file {path}")),
    }
}

pub async fn write_afc_file(afc: &mut AfcClient, path: &str, bytes: &[u8]) -> Result<()> {
    let mut fd = afc
        .open(path, AfcFopenMode::WrOnly)
        .await
        .with_context(|| format!("opening AFC file {path} for write"))?;
    fd.write_entire(bytes)
        .await
        .with_context(|| format!("writing AFC file {path}"))?;
    let _ = fd.close().await;
    Ok(())
}

pub async fn read_library_id_or_default(afc: &mut AfcClient) -> String {
    // The identity `media init` (or another host) wrote lives in the prefs
    // pair. Prefer it over the legacy MediaLibrary-LibraryID.plist and only
    // fall back to the historical placeholder when nothing usable is present.
    for path in [
        "/iTunes_Control/iTunes/iTunesPrefs",
        "/iTunes_Control/iTunes/iTunesPrefs.plist",
    ] {
        if let Ok(Some(bytes)) = read_file_if_present(afc, path, 1024 * 1024).await
            && let Ok(identity) = crate::prefs::parse_identity(&bytes)
        {
            return identity.library_id().to_string();
        }
    }
    if let Ok(Some(bytes)) =
        read_file_if_present(afc, "/iTunes_Control/iTunes/MediaLibrary-LibraryID.plist", 65536).await
        && let Ok(val) = plist::from_bytes::<Value>(&bytes)
        && let Some(id) = val.as_string()
        && !id.is_empty()
    {
        return id.to_string();
    }
    "1111111111111111".to_string()
}

pub async fn with_media_db_ro<T, F>(afc: &mut AfcClient, f: F) -> Result<Option<T>>
where
    F: FnOnce(&Connection) -> Result<T>,
{
    let Some(db_bytes) = read_file_if_present(
        afc,
        "/iTunes_Control/iTunes/MediaLibrary.sqlitedb",
        MAX_DB_BYTES,
    )
    .await?
    else {
        return Ok(None);
    };
    let tmp_dir = std::env::temp_dir().join(format!(
        "litunes-atc-db-{}-{}",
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
        if let Ok(Some(extra)) = read_file_if_present(afc, &remote, MAX_DB_BYTES).await {
            let _ = std::fs::write(tmp_dir.join(format!("MediaLibrary.sqlitedb{suffix}")), extra);
        }
    }
    let res = (|| -> Result<T> {
        let conn = Connection::open_with_flags(
            &db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        f(&conn)
    })();
    let _ = std::fs::remove_dir_all(&tmp_dir);
    res.map(Some)
}

pub async fn read_db_info_over_afc(afc: &mut AfcClient) -> Result<(i64, i64)> {
    let info = with_media_db_ro(afc, |conn| {
        conn.query_row(
            "SELECT db_pid, primary_container_pid FROM db_info LIMIT 1",
            [],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
        )
        .optional()
        .context("reading db_pid and primary_container_pid from db_info")
    })
    .await?
    .context("MediaLibrary.sqlitedb absent on device")?;

    match info {
        Some(info) => Ok(info),
        None => bail!(
            "a telefon zenei könyvtára még nincs inicializálva (0 db_info sor).\n\
             Ez a készülék még soha nem volt számítógéppel szinkronizálva.\n\
             Első lépés:  litunes media init --yes\n\
             Utána:       litunes media smart-send --target sync:music <fájlok>"
        ),
    }
}

pub async fn read_next_artwork_cache_id_over_afc(afc: &mut AfcClient) -> Result<u32> {
    let id = with_media_db_ro(afc, |conn| {
        let max_id: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(CAST(artwork_token AS INTEGER)), 99) FROM artwork WHERE artwork_token GLOB '[0-9]*'",
                [],
                |row| row.get(0),
            )
            .unwrap_or(99);
        Ok((max_id.max(99) + 1) as u32)
    })
    .await?
    .unwrap_or(100);
    Ok(id)
}

pub fn random_nonzero_i64() -> i64 {
    let mut b = [0u8; 8];
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::from_secs(1))
        .as_nanos();
    let u = uuid::Uuid::new_v4();
    let ub = u.as_bytes();
    for i in 0..8 {
        b[i] = ub[i] ^ ub[i + 8] ^ ((now >> ((i * 8) % 64)) as u8);
    }
    let v = i64::from_le_bytes(b);
    if v == 0 { 1 } else { v }
}

pub fn random_four_letters() -> String {
    let u = uuid::Uuid::new_v4();
    let b = u.as_bytes();
    (0..4).map(|i| (b'A' + (b[i] % 26)) as char).collect()
}

pub fn fnv1a_nonzero_u32(bytes: &[u8]) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for &b in bytes {
        hash ^= b as u32;
        hash = hash.wrapping_mul(0x0100_0193);
    }
    if hash == 0 { 1 } else { hash }
}
