//! IPSW firmware management, backup run/extract/export, profiles, and developer actions.

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IpswRelease {
    pub version: String,
    pub buildid: String,
    pub sha1sum: String,
    pub filesize: u64,
    pub signed: bool,
    pub url: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct FirmwareCatalog {
    pub product_type: String,
    pub signed_only: bool,
    pub count: usize,
    pub firmwares: Vec<IpswRelease>,
}

#[derive(Clone, Debug, Serialize)]
pub struct BackupDirInfo {
    pub path: String,
    pub exists: bool,
    pub has_manifest_db: bool,
    pub has_info_plist: bool,
    pub has_status_plist: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct ServiceCommandResult {
    pub command: String,
    pub ok: bool,
    pub output: String,
    /// Parsed `--json` payload when the underlying script supports it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report: Option<serde_json::Value>,
}

#[allow(dead_code)]
const DEFAULT_STREAM_IDLE_TIMEOUT_SECS: u64 = 600;

#[allow(dead_code)]
fn configured_timeout(default_secs: u64) -> std::time::Duration {
    std::env::var("LITUNES_CMD_TIMEOUT_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|&s| s > 0)
        .map(std::time::Duration::from_secs)
        .unwrap_or_else(|| std::time::Duration::from_secs(default_secs))
}

#[cfg(test)]
async fn output_with_timeout(
    mut cmd: tokio::process::Command,
    timeout: std::time::Duration,
    label: &str,
) -> Result<std::process::Output> {
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let child = cmd.spawn().with_context(|| format!("spawning ({label})"))?;
    match tokio::time::timeout(timeout, child.wait_with_output()).await {
        Ok(res) => res.with_context(|| format!("waiting for ({label})")),
        Err(_) => anyhow::bail!(
            "{label} timed out after {}s (process killed)",
            timeout.as_secs()
        ),
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IpswDeviceMatch {
    pub identifier: String,
    pub name: String,
}

/// Search `api.ipsw.me/v4/devices` by identifier or human-readable model name (e.g. `iPhone 15 Pro`).
pub async fn search_ipsw_device_catalog(query: &str) -> Result<Vec<IpswDeviceMatch>> {
    let q = query.trim().to_lowercase();
    let list: Vec<IpswDeviceMatch> = reqwest::Client::new()
        .get("https://api.ipsw.me/v4/devices")
        .header("User-Agent", "LiTunes/0.1")
        .send()
        .await
        .context("fetching ipsw.me device catalog")?
        .error_for_status()?
        .json()
        .await
        .context("decoding ipsw.me device catalog")?;

    Ok(list
        .into_iter()
        .filter(|d| {
            q.is_empty()
                || d.identifier.to_lowercase().contains(&q)
                || d.name.to_lowercase().contains(&q)
        })
        .collect())
}

/// Stream-download an IPSW URL into `dest_dir` with live progress and instant cancellation support.
pub async fn download_ipsw_url_cancellable<F>(
    url: &str,
    dest_dir: &Path,
    cancel: Arc<AtomicBool>,
    mut on_progress: F,
) -> Result<PathBuf>
where
    F: FnMut(u64, u64) + Send,
{
    tokio::fs::create_dir_all(dest_dir)
        .await
        .with_context(|| format!("creating {}", dest_dir.display()))?;

    let file_name = url
        .split('/')
        .next_back()
        .filter(|s| !s.is_empty())
        .unwrap_or("firmware.ipsw");
    let final_path = dest_dir.join(file_name);
    let part_path = dest_dir.join(format!("{file_name}.part"));

    let mut resp = reqwest::Client::new()
        .get(url)
        .header("User-Agent", "LiTunes/0.1")
        .send()
        .await
        .with_context(|| format!("starting IPSW download from {url}"))?
        .error_for_status()?;

    let total = resp.content_length().unwrap_or(0);
    let mut file = tokio::fs::File::create(&part_path)
        .await
        .with_context(|| format!("creating {}", part_path.display()))?;
    let mut downloaded: u64 = 0;

    use tokio::io::AsyncWriteExt;
    while let Some(chunk) = resp.chunk().await.context("reading IPSW stream chunk")? {
        if cancel.load(Ordering::Relaxed) {
            drop(file);
            let _ = tokio::fs::remove_file(&part_path).await;
            anyhow::bail!("IPSW letöltés megszakítva (cancelled)");
        }
        file.write_all(&chunk).await.context("writing IPSW chunk")?;
        downloaded = downloaded.saturating_add(chunk.len() as u64);
        on_progress(downloaded, total);
        if cancel.load(Ordering::Relaxed) {
            drop(file);
            let _ = tokio::fs::remove_file(&part_path).await;
            anyhow::bail!("IPSW letöltés megszakítva (cancelled)");
        }
    }
    file.flush().await?;
    drop(file);
    tokio::fs::rename(&part_path, &final_path)
        .await
        .with_context(|| {
            format!(
                "renaming {} -> {}",
                part_path.display(),
                final_path.display()
            )
        })?;
    Ok(final_path)
}

/// Query `api.ipsw.me` for available IPSW firmwares for a device (e.g. `iPhone16,2`).
pub async fn list_ipsw_firmwares(product_type: &str, signed_only: bool) -> Result<FirmwareCatalog> {
    #[derive(Deserialize)]
    struct ApiResponse {
        firmwares: Vec<IpswRelease>,
    }
    let url = format!("https://api.ipsw.me/v4/device/{product_type}?type=ipsw");
    let resp: ApiResponse = reqwest::Client::new()
        .get(&url)
        .header("User-Agent", "LiTunes/0.1")
        .send()
        .await
        .with_context(|| format!("fetching IPSW list from {url}"))?
        .error_for_status()?
        .json()
        .await
        .context("decoding ipsw.me JSON response")?;

    let firmwares: Vec<IpswRelease> = resp
        .firmwares
        .into_iter()
        .filter(|f| !signed_only || f.signed)
        .collect();
    Ok(FirmwareCatalog {
        product_type: product_type.to_string(),
        signed_only,
        count: firmwares.len(),
        firmwares,
    })
}

/// Inspect a local `idevicebackup2` directory.
pub fn inspect_backup_dir(path: &Path) -> BackupDirInfo {
    let exists = path.is_dir();
    BackupDirInfo {
        path: path.display().to_string(),
        exists,
        has_manifest_db: exists && path.join("Manifest.db").is_file(),
        has_info_plist: exists && path.join("Info.plist").is_file(),
        has_status_plist: exists && path.join("Status.plist").is_file(),
    }
}

pub async fn run_backup(
    udid: Option<&str>,
    backup_dir: &Path,
    full: bool,
) -> Result<ServiceCommandResult> {
    run_backup_streaming(udid, backup_dir, full, |_| {}).await
}

#[allow(dead_code)]
async fn run_streaming_cmd<F>(
    program: &str,
    args: &[String],
    label: &str,
    on_progress: F,
) -> Result<ServiceCommandResult>
where
    F: FnMut(String) + Send,
{
    run_streaming_cmd_with_idle_timeout(
        program,
        args,
        label,
        configured_timeout(DEFAULT_STREAM_IDLE_TIMEOUT_SECS),
        on_progress,
    )
    .await
}

#[allow(dead_code)]
async fn run_streaming_cmd_with_idle_timeout<F>(
    program: &str,
    args: &[String],
    label: &str,
    idle_timeout: std::time::Duration,
    mut on_progress: F,
) -> Result<ServiceCommandResult>
where
    F: FnMut(String) + Send,
{
    use tokio::io::AsyncReadExt;

    let mut child = tokio::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .with_context(|| format!("spawning {program}"))?;

    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();

    let tx_out = tx.clone();
    let h_out = tokio::spawn(async move {
        let mut all = String::new();
        if let Some(ref mut r) = stdout {
            let mut buf = [0u8; 512];
            let mut cur = Vec::new();
            while let Ok(n) = r.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                for &b in &buf[..n] {
                    if b == b'\n' || b == b'\r' {
                        let line = String::from_utf8_lossy(&cur).trim().to_string();
                        cur.clear();
                        if !line.is_empty() {
                            all.push_str(&line);
                            all.push('\n');
                            let _ = tx_out.send(line);
                        }
                    } else {
                        cur.push(b);
                    }
                }
            }
            if !cur.is_empty() {
                let line = String::from_utf8_lossy(&cur).trim().to_string();
                if !line.is_empty() {
                    all.push_str(&line);
                    let _ = tx_out.send(line);
                }
            }
        }
        all
    });

    let tx_err = tx.clone();
    let h_err = tokio::spawn(async move {
        let mut all = String::new();
        if let Some(ref mut r) = stderr {
            let mut buf = [0u8; 512];
            let mut cur = Vec::new();
            while let Ok(n) = r.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                for &b in &buf[..n] {
                    if b == b'\n' || b == b'\r' {
                        let line = String::from_utf8_lossy(&cur).trim().to_string();
                        cur.clear();
                        if !line.is_empty() {
                            all.push_str(&line);
                            all.push('\n');
                            let _ = tx_err.send(line);
                        }
                    } else {
                        cur.push(b);
                    }
                }
            }
        }
        all
    });
    drop(tx);

    loop {
        match tokio::time::timeout(idle_timeout, rx.recv()).await {
            Ok(Some(line)) => on_progress(line),
            Ok(None) => break,
            Err(_) => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                anyhow::bail!(
                    "{label} timed out after {}s of inactivity (process killed)",
                    idle_timeout.as_secs()
                );
            }
        }
    }

    let status = match tokio::time::timeout(std::time::Duration::from_secs(30), child.wait()).await
    {
        Ok(res) => res.with_context(|| format!("waiting for {program}"))?,
        Err(_) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            anyhow::bail!("{label} hung while exiting after closing output (process killed)");
        }
    };
    let out_txt = h_out.await.unwrap_or_default();
    let err_txt = h_err.await.unwrap_or_default();
    ensure!(
        status.success(),
        "{label} failed ({status}): {}",
        if err_txt.trim().is_empty() {
            out_txt.trim()
        } else {
            err_txt.trim()
        }
    );
    Ok(ServiceCommandResult {
        report: None,
        command: label.to_string(),
        ok: true,
        output: if out_txt.trim().is_empty() {
            err_txt.trim().to_string()
        } else {
            out_txt.trim().to_string()
        },
    })
}

fn check_mb2_reply(reply: Option<plist::Dictionary>, action: &str) -> Result<()> {
    if let Some(dict) = reply
        && let Some(code) = dict.get("ErrorCode").and_then(|v| v.as_signed_integer())
        && code != 0
    {
        let desc = dict
            .get("ErrorDescription")
            .and_then(|v| v.as_string())
            .unwrap_or("unknown mobilebackup2 error");
        anyhow::bail!("{action} failed (ErrorCode {code}): {desc}");
    }
    Ok(())
}

/// Categories supported by selective streaming `mobilebackup2` (`--only`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BackupCategory {
    Sms,
    Contacts,
    Calls,
    Notes,
    Calendar,
    Safari,
    Voicemail,
    Whatsapp,
}

/// Compute the 40-char lowercase SHA-1 fileID used by iOS 10+ `mobilebackup2` (`SHA1("Domain-RelativePath")`).
pub fn backup_file_id(domain: &str, rel_path: &str) -> String {
    use sha1::{Digest, Sha1};
    let mut h = Sha1::new();
    h.update(domain.as_bytes());
    h.update(b"-");
    h.update(rel_path.as_bytes());
    let digest = h.finalize();
    let mut hex = String::with_capacity(40);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

impl BackupCategory {
    fn db_specs(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Sms => &[("HomeDomain", "Library/SMS/sms.db")],
            Self::Contacts => &[
                ("HomeDomain", "Library/AddressBook/AddressBook.sqlitedb"),
                ("HomeDomain", "Library/AddressBook/AddressBookImages.sqlitedb"),
            ],
            Self::Calls => &[("HomeDomain", "Library/CallHistoryDB/CallHistory.storedata")],
            Self::Notes => &[("AppDomainGroup-group.com.apple.notes", "NoteStore.sqlite")],
            Self::Calendar => &[("HomeDomain", "Library/Calendar/Calendar.sqlitedb")],
            Self::Safari => &[
                ("HomeDomain", "Library/Safari/Bookmarks.db"),
                ("HomeDomain", "Library/Safari/History.db"),
            ],
            Self::Voicemail => &[("HomeDomain", "Library/Voicemail/voicemail.db")],
            Self::Whatsapp => &[(
                "AppDomainGroup-group.net.whatsapp.WhatsApp.shared",
                "ChatStorage.sqlite",
            )],
        }
    }

    pub fn file_ids(self) -> Vec<String> {
        let mut ids = Vec::new();
        for &(domain, rel) in self.db_specs() {
            ids.push(backup_file_id(domain, rel));
            ids.push(backup_file_id(domain, &format!("{rel}-wal")));
            ids.push(backup_file_id(domain, &format!("{rel}-shm")));
        }
        ids
    }
}

/// Parse a comma-separated `--only` category list (e.g. `"sms,contacts,calls,notes"`).
pub fn parse_backup_categories(spec: &str) -> Result<Vec<BackupCategory>> {
    let mut out = Vec::new();
    for raw in spec.split(',') {
        let token = raw.trim().to_ascii_lowercase();
        if token.is_empty() {
            continue;
        }
        let cat = match token.as_str() {
            "sms" | "messages" | "imessage" => BackupCategory::Sms,
            "contacts" | "addressbook" => BackupCategory::Contacts,
            "calls" | "callhistory" => BackupCategory::Calls,
            "notes" => BackupCategory::Notes,
            "calendar" | "calendars" => BackupCategory::Calendar,
            "safari" => BackupCategory::Safari,
            "voicemail" => BackupCategory::Voicemail,
            "whatsapp" => BackupCategory::Whatsapp,
            other => anyhow::bail!(
                "unknown backup category '{other}' (supported: sms, contacts, calls, notes, calendar, safari, voicemail, whatsapp)"
            ),
        };
        if !out.contains(&cat) {
            out.push(cat);
        }
    }
    ensure!(
        !out.is_empty(),
        "empty --only category list (supported: sms, contacts, calls, notes, calendar, safari, voicemail, whatsapp)"
    );
    Ok(out)
}

fn is_backup_metadata_file(name: &str) -> bool {
    matches!(
        name,
        "Info.plist"
            | "Manifest.plist"
            | "Status.plist"
            | "Manifest.db"
            | "Manifest.db-wal"
            | "Manifest.db-shm"
    )
}

fn is_two_hex_bucket(name: &str) -> bool {
    name.len() == 2 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Zero-disk-space sink that counts written bytes so selective streaming
/// backups can report accurate `DLFileSize` metadata in `DLContentsOfDirectory`
/// without writing discarded payloads to disk.
struct CountingSink {
    bytes: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl std::io::Write for CountingSink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.bytes
            .fetch_add(buf.len() as u64, std::sync::atomic::Ordering::Relaxed);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// `FsBackupDelegate` wrapper that streams throttled percentage/byte progress
/// lines to a channel and optionally discards non-selected files to a
/// zero-disk-space `CountingSink` during selective streaming `mobilebackup2`
/// runs (`--only`), while maintaining an in-memory virtual directory view so
/// iOS's end-of-backup `DLContentsOfDirectory` integrity check succeeds without
/// `MBErrorDomain/205`.
struct ProgressFsBackupDelegate {
    tx: tokio::sync::mpsc::UnboundedSender<String>,
    last_emit: std::sync::Mutex<std::time::Instant>,
    allowed_file_ids: Option<std::collections::HashSet<String>>,
    allowed_buckets: Option<std::collections::HashSet<String>>,
    kept_files: std::sync::atomic::AtomicU64,
    skipped_files: std::sync::atomic::AtomicU64,
    virtual_files: std::sync::Mutex<
        std::collections::HashMap<
            std::path::PathBuf,
            (
                std::sync::Arc<std::sync::atomic::AtomicU64>,
                std::time::SystemTime,
            ),
        >,
    >,
    virtual_dirs: std::sync::Mutex<std::collections::HashSet<std::path::PathBuf>>,
}

impl ProgressFsBackupDelegate {
    fn new(
        tx: tokio::sync::mpsc::UnboundedSender<String>,
        allowed_file_ids: Option<std::collections::HashSet<String>>,
    ) -> Self {
        let allowed_buckets = allowed_file_ids.as_ref().map(|ids| {
            ids.iter()
                .filter_map(|id| id.get(..2).map(|p| p.to_ascii_lowercase()))
                .collect()
        });
        Self {
            tx,
            last_emit: std::sync::Mutex::new(
                std::time::Instant::now()
                    .checked_sub(std::time::Duration::from_secs(5))
                    .unwrap_or_else(std::time::Instant::now),
            ),
            allowed_file_ids,
            allowed_buckets,
            kept_files: std::sync::atomic::AtomicU64::new(0),
            skipped_files: std::sync::atomic::AtomicU64::new(0),
            virtual_files: std::sync::Mutex::new(std::collections::HashMap::new()),
            virtual_dirs: std::sync::Mutex::new(std::collections::HashSet::new()),
        }
    }

    fn should_keep_file(&self, path: &Path) -> bool {
        let Some(ref allowed) = self.allowed_file_ids else {
            return true;
        };
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            return true;
        };
        if is_backup_metadata_file(name) {
            return true;
        }
        allowed.contains(&name.to_ascii_lowercase())
    }

    fn record_virtual_parents(&self, path: &Path) {
        if let Some(parent) = path.parent()
            && let Ok(mut dirs) = self.virtual_dirs.lock()
        {
            dirs.insert(parent.to_path_buf());
        }
    }

    fn counts(&self) -> (u64, u64) {
        use std::sync::atomic::Ordering;
        (
            self.kept_files.load(Ordering::Relaxed),
            self.skipped_files.load(Ordering::Relaxed),
        )
    }
}

impl idevice::services::mobilebackup2::BackupDelegate for ProgressFsBackupDelegate {
    fn get_free_disk_space(&self, path: &Path) -> u64 {
        idevice::services::mobilebackup2::FsBackupDelegate.get_free_disk_space(path)
    }
    fn open_file_read<'a>(
        &'a self,
        path: &'a Path,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = std::result::Result<Box<dyn std::io::Read + Send>, idevice::IdeviceError>,
                > + Send
                + 'a,
        >,
    > {
        idevice::services::mobilebackup2::FsBackupDelegate.open_file_read(path)
    }
    fn create_file_write<'a>(
        &'a self,
        path: &'a Path,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = std::result::Result<
                        Box<dyn std::io::Write + Send>,
                        idevice::IdeviceError,
                    >,
                > + Send
                + 'a,
        >,
    > {
        use std::sync::atomic::Ordering;
        if self.should_keep_file(path) {
            self.kept_files.fetch_add(1, Ordering::Relaxed);
            idevice::services::mobilebackup2::FsBackupDelegate.create_file_write(path)
        } else {
            self.skipped_files.fetch_add(1, Ordering::Relaxed);
            let bytes = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
            let now = std::time::SystemTime::now();
            if let Ok(mut files) = self.virtual_files.lock() {
                files.insert(path.to_path_buf(), (std::sync::Arc::clone(&bytes), now));
            }
            self.record_virtual_parents(path);
            Box::pin(async move {
                Ok(Box::new(CountingSink { bytes }) as Box<dyn std::io::Write + Send>)
            })
        }
    }
    fn create_dir_all<'a>(
        &'a self,
        path: &'a Path,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = std::result::Result<(), idevice::IdeviceError>> + Send + 'a>,
    > {
        if let Some(ref buckets) = self.allowed_buckets
            && let Some(name) = path.file_name().and_then(|s| s.to_str())
            && is_two_hex_bucket(name)
            && !buckets.contains(&name.to_ascii_lowercase())
        {
            if let Ok(mut dirs) = self.virtual_dirs.lock() {
                dirs.insert(path.to_path_buf());
            }
            return Box::pin(async { Ok(()) });
        }
        idevice::services::mobilebackup2::FsBackupDelegate.create_dir_all(path)
    }
    fn remove<'a>(
        &'a self,
        path: &'a Path,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = std::result::Result<(), idevice::IdeviceError>> + Send + 'a>,
    > {
        if self.allowed_file_ids.is_some() {
            if let Ok(mut files) = self.virtual_files.lock() {
                files.retain(|k, _| k != path && !k.starts_with(path));
            }
            if let Ok(mut dirs) = self.virtual_dirs.lock() {
                dirs.retain(|k| k != path && !k.starts_with(path));
            }
            if !path.exists() {
                return Box::pin(async { Ok(()) });
            }
        }
        idevice::services::mobilebackup2::FsBackupDelegate.remove(path)
    }
    fn rename<'a>(
        &'a self,
        from: &'a Path,
        to: &'a Path,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = std::result::Result<(), idevice::IdeviceError>> + Send + 'a>,
    > {
        if self.allowed_file_ids.is_some() {
            let mut moved_virtual = false;
            if let Ok(mut files) = self.virtual_files.lock() {
                if let Some(entry) = files.remove(from) {
                    files.insert(to.to_path_buf(), entry);
                    moved_virtual = true;
                } else {
                    let matching: Vec<_> = files
                        .keys()
                        .filter(|k| k.starts_with(from))
                        .cloned()
                        .collect();
                    for old_k in matching {
                        if let Some(entry) = files.remove(&old_k)
                            && let Ok(rel) = old_k.strip_prefix(from)
                        {
                            files.insert(to.join(rel), entry);
                            moved_virtual = true;
                        }
                    }
                }
            }
            if let Ok(mut dirs) = self.virtual_dirs.lock() {
                let matching: Vec<_> = dirs
                    .iter()
                    .filter(|k| k.as_path() == from || k.starts_with(from))
                    .cloned()
                    .collect();
                for old_d in matching {
                    dirs.remove(&old_d);
                    if let Ok(rel) = old_d.strip_prefix(from) {
                        dirs.insert(to.join(rel));
                    }
                }
            }
            if moved_virtual {
                self.record_virtual_parents(to);
            }
            if !from.exists() {
                return Box::pin(async { Ok(()) });
            }
            if !self.should_keep_file(from) || !self.should_keep_file(to) {
                return Box::pin(async { Ok(()) });
            }
        }
        idevice::services::mobilebackup2::FsBackupDelegate.rename(from, to)
    }
    fn copy<'a>(
        &'a self,
        src: &'a Path,
        dst: &'a Path,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = std::result::Result<(), idevice::IdeviceError>> + Send + 'a>,
    > {
        if self.allowed_file_ids.is_some() {
            if let Ok(mut files) = self.virtual_files.lock()
                && let Some((counter, mtime)) = files.get(src).cloned()
            {
                let sz = counter.load(std::sync::atomic::Ordering::Relaxed);
                files.insert(
                    dst.to_path_buf(),
                    (
                        std::sync::Arc::new(std::sync::atomic::AtomicU64::new(sz)),
                        mtime,
                    ),
                );
                drop(files);
                self.record_virtual_parents(dst);
                return Box::pin(async { Ok(()) });
            }
            if !src.exists() || !self.should_keep_file(src) || !self.should_keep_file(dst) {
                return Box::pin(async { Ok(()) });
            }
        }
        idevice::services::mobilebackup2::FsBackupDelegate.copy(src, dst)
    }
    fn exists<'a>(
        &'a self,
        path: &'a Path,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + 'a>> {
        if self.allowed_file_ids.is_some() {
            let in_files = self
                .virtual_files
                .lock()
                .map(|f| f.contains_key(path))
                .unwrap_or(false);
            if in_files {
                return Box::pin(async { true });
            }
            let in_dirs = self
                .virtual_dirs
                .lock()
                .map(|d| d.contains(path))
                .unwrap_or(false);
            if in_dirs {
                return Box::pin(async { true });
            }
        }
        idevice::services::mobilebackup2::FsBackupDelegate.exists(path)
    }
    fn is_dir<'a>(
        &'a self,
        path: &'a Path,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + 'a>> {
        if self.allowed_file_ids.is_some() {
            let in_dirs = self
                .virtual_dirs
                .lock()
                .map(|d| d.contains(path))
                .unwrap_or(false);
            if in_dirs {
                return Box::pin(async { true });
            }
        }
        idevice::services::mobilebackup2::FsBackupDelegate.is_dir(path)
    }
    fn list_dir<'a>(
        &'a self,
        path: &'a Path,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = std::result::Result<
                        Vec<idevice::services::mobilebackup2::DirEntryInfo>,
                        idevice::IdeviceError,
                    >,
                > + Send
                + 'a,
        >,
    > {
        if self.allowed_file_ids.is_none() {
            return idevice::services::mobilebackup2::FsBackupDelegate.list_dir(path);
        }
        let target = path.to_path_buf();
        let virt_dirs: Vec<String> = self
            .virtual_dirs
            .lock()
            .map(|dirs| {
                dirs.iter()
                    .filter(|d| d.parent() == Some(target.as_path()))
                    .filter_map(|d| d.file_name().and_then(|s| s.to_str()).map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let virt_files: Vec<(String, u64, std::time::SystemTime)> = self
            .virtual_files
            .lock()
            .map(|files| {
                files
                    .iter()
                    .filter(|(p, _)| p.parent() == Some(target.as_path()))
                    .filter_map(|(p, (cnt, mtime))| {
                        let name = p.file_name()?.to_str()?.to_string();
                        Some((
                            name,
                            cnt.load(std::sync::atomic::Ordering::Relaxed),
                            *mtime,
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();

        Box::pin(async move {
            let mut merged: std::collections::BTreeMap<
                String,
                idevice::services::mobilebackup2::DirEntryInfo,
            > = std::collections::BTreeMap::new();
            if let Ok(real_entries) =
                idevice::services::mobilebackup2::FsBackupDelegate
                    .list_dir(&target)
                    .await
            {
                for entry in real_entries {
                    merged.insert(entry.name.clone(), entry);
                }
            }
            for name in virt_dirs {
                merged
                    .entry(name.clone())
                    .or_insert(idevice::services::mobilebackup2::DirEntryInfo {
                        name,
                        is_dir: true,
                        is_file: false,
                        size: 0,
                        modified: None,
                    });
            }
            for (name, size, modified) in virt_files {
                merged.insert(
                    name.clone(),
                    idevice::services::mobilebackup2::DirEntryInfo {
                        name,
                        is_dir: false,
                        is_file: true,
                        size,
                        modified: Some(modified),
                    },
                );
            }
            Ok(merged.into_values().collect())
        })
    }
    fn on_progress(&self, p: idevice::services::mobilebackup2::BackupProgress) {
        let should_emit = self
            .last_emit
            .lock()
            .map(|mut last| {
                if last.elapsed() >= std::time::Duration::from_millis(800) {
                    *last = std::time::Instant::now();
                    true
                } else {
                    false
                }
            })
            .unwrap_or(true);
        if !should_emit {
            return;
        }
        let mb = p.session_bytes_done as f64 / (1024.0 * 1024.0);
        let filter_suffix = if self.allowed_file_ids.is_some() {
            let (kept, skipped) = self.counts();
            format!(" [kept {kept}, discarded {skipped}]")
        } else {
            String::new()
        };
        let msg = if p.overall_progress >= 0.0 {
            format!(
                "Backup progress: {:.0}% ({mb:.1} MB){filter_suffix}",
                p.overall_progress.clamp(0.0, 100.0)
            )
        } else {
            format!("Backup transferring... ({mb:.1} MB){filter_suffix}")
        };
        let _ = self.tx.send(msg);
    }
}

/// Connect to `com.apple.mobilebackup2` the same way `idevicebackup2` does:
/// start the service with the pairing record's **escrow bag**
/// (`lockdownd_start_service_with_escrow_bag`), which lets the device unlock
/// data protection for this service session. Without it an encrypted backup
/// cannot read `BackupAgent:BackupPassword` from the keychain while the phone
/// is locked (`MBErrorDomain/208`).
async fn connect_mobilebackup2(
    provider: &dyn idevice::provider::IdeviceProvider,
    udid: &str,
) -> Result<idevice::services::mobilebackup2::MobileBackup2Client> {
    use idevice::{
        IdeviceService,
        lockdown::LockdownClient,
        services::mobilebackup2::MobileBackup2Client,
    };

    let mut lockdown = LockdownClient::connect(provider)
        .await
        .context("connecting lockdownd")?;
    let pairing = provider
        .get_pairing_file()
        .await
        .context("reading pairing record")?;
    let legacy = lockdown
        .start_session(&pairing)
        .await
        .context("starting lockdown session")?;
    let (port, ssl) = lockdown
        .start_service_with_escrow(
            MobileBackup2Client::service_name(),
            pairing.escrow_bag.clone(),
        )
        .await
        .context("starting com.apple.mobilebackup2 with escrow bag")?;
    let mut idevice = provider
        .connect(port)
        .await
        .context("connecting to the mobilebackup2 port")?;
    if ssl {
        idevice
            .start_session(&pairing, legacy)
            .await
            .context("starting the mobilebackup2 SSL session")?;
    }
    let effective_udid = pairing
        .udid
        .clone()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| udid.to_string());
    if !effective_udid.is_empty() {
        idevice.set_udid(effective_udid);
    }
    MobileBackup2Client::from_stream(idevice)
        .await
        .context("mobilebackup2 handshake")
}

// Sync notifications used by `idevicebackup2` (see libimobiledevice's
// notification_proxy.h).
const NP_SYNC_WILL_START: &str = "com.apple.itunes-mobdev.syncWillStart";
const NP_SYNC_LOCK_REQUEST: &str = "com.apple.itunes-mobdev.syncLockRequest";
const NP_SYNC_DID_START: &str = "com.apple.itunes-mobdev.syncDidStart";
const NP_SYNC_DID_FINISH: &str = "com.apple.itunes-mobdev.syncDidFinish";
// iOS >= 16.1 presents the device passcode UI instead of failing immediately
// when a backup needs the keychain while the device is locked.
const NP_PASSCODE_PRESENTED: &str = "com.apple.LocalAuthentication.ui.presented";

/// Posts a notification through a short-lived `notification_proxy` connection,
/// exactly like `idevicebackup2`'s `do_post_notification()`.
async fn post_sync_notification(provider: &dyn idevice::provider::IdeviceProvider, name: &str) {
    use idevice::{IdeviceService, services::notification_proxy::NotificationProxyClient};

    match NotificationProxyClient::connect(provider).await {
        Ok(mut np) => {
            if let Err(e) = np.post_notification(name).await {
                eprintln!("notification_proxy: could not post '{name}': {e}");
            }
        }
        Err(e) => eprintln!("notification_proxy unavailable for '{name}': {e}"),
    }
}

/// Build an iTunes-compatible `<backup_dir>/<udid>/Info.plist` before starting
/// `mobilebackup2`, so both USB and Wi-Fi backups produce a complete, valid snapshot.
async fn write_itunes_info_plist(
    provider: &dyn idevice::provider::IdeviceProvider,
    udid: &str,
    backup_dir: &Path,
) -> Result<()> {
    use idevice::{
        IdeviceService,
        services::{
            installation_proxy::InstallationProxyClient,
            lockdown::LockdownClient,
        },
    };

    let mut lc = LockdownClient::connect(provider)
        .await
        .context("connecting lockdownd for Info.plist")?;
    let pairing = provider
        .get_pairing_file()
        .await
        .context("reading pairing file for Info.plist")?;
    lc.start_session(&pairing)
        .await
        .context("starting lockdown session for Info.plist")?;

    let all_vals = lc.get_value(None, None).await.ok();
    let dict = all_vals.as_ref().and_then(|v| v.as_dictionary());
    let get_str = |k: &str| -> Option<String> {
        dict.and_then(|d| d.get(k))
            .and_then(|v| v.as_string())
            .map(ToOwned::to_owned)
    };

    let mut info = plist::Dictionary::new();
    let dev_name = get_str("DeviceName").unwrap_or_else(|| "iPhone".into());
    info.insert("Device Name".into(), plist::Value::String(dev_name.clone()));
    info.insert("Display Name".into(), plist::Value::String(dev_name));
    if let Some(v) = get_str("ProductType") {
        info.insert("Product Type".into(), plist::Value::String(v));
    }
    if let Some(v) = get_str("ProductVersion") {
        info.insert("Product Version".into(), plist::Value::String(v));
    }
    if let Some(v) = get_str("BuildVersion") {
        info.insert("Build Version".into(), plist::Value::String(v));
    }
    if let Some(v) = get_str("SerialNumber") {
        info.insert("Serial Number".into(), plist::Value::String(v));
    }
    if let Some(v) = get_str("InternationalMobileEquipmentIdentity") {
        info.insert("IMEI".into(), plist::Value::String(v));
    }
    if let Some(v) = get_str("PhoneNumber") {
        info.insert("Phone Number".into(), plist::Value::String(v));
    }
    if let Some(v) = get_str("IntegratedCircuitCardIdentity") {
        info.insert("ICCID".into(), plist::Value::String(v));
    }
    info.insert("Target Identifier".into(), plist::Value::String(udid.to_string()));
    info.insert("Unique Identifier".into(), plist::Value::String(udid.to_uppercase()));
    info.insert("Target Type".into(), plist::Value::String("Device".into()));
    info.insert("GUID".into(), plist::Value::String(udid.to_uppercase()));
    info.insert(
        "Last Backup Date".into(),
        plist::Value::Date(plist::Date::from(std::time::SystemTime::now())),
    );
    info.insert("iTunes Version".into(), plist::Value::String("12.13.0".into()));

    if let Ok(mut inst) = InstallationProxyClient::connect(provider).await
        && let Ok(apps) = inst.get_apps(Some("User".into()), None).await
    {
        let mut installed: Vec<plist::Value> = apps
            .keys()
            .map(|id| plist::Value::String(id.clone()))
            .collect();
        installed.sort_by(|a, b| a.as_string().cmp(&b.as_string()));
        info.insert("Installed Applications".into(), plist::Value::Array(installed));
    }

    let device_dir = backup_dir.join(udid);
    std::fs::create_dir_all(&device_dir)?;
    let info_path = device_dir.join("Info.plist");
    let tmp_path = device_dir.join("Info.plist.tmp");
    let mut buf = Vec::new();
    plist::Value::Dictionary(info)
        .to_writer_xml(&mut buf)
        .context("serializing Info.plist")?;
    std::fs::write(&tmp_path, buf)?;
    std::fs::rename(&tmp_path, &info_path)?;
    Ok(())
}

fn verify_backup_status_plist(backup_dir: &Path, udid: &str) -> Result<()> {
    let status_path = backup_dir.join(udid).join("Status.plist");
    if !status_path.is_file() {
        return Ok(());
    }
    let bytes = std::fs::read(&status_path)?;
    if let Ok(val) = plist::from_bytes::<plist::Value>(&bytes)
        && let Some(state) = val
            .as_dictionary()
            .and_then(|d| d.get("SnapshotState"))
            .and_then(|v| v.as_string())
    {
        ensure!(
            state == "finished",
            "Backup Status.plist reported SnapshotState='{state}' (expected 'finished')"
        );
    }
    Ok(())
}

/// Run an incremental or full backup into `backup_dir` using the pure-Rust `mobilebackup2` client
/// (both USB and Wi-Fi, with iTunes-compatible `Info.plist`, AFC sync lock, and NotificationProxy).
pub async fn run_backup_streaming<F>(
    udid: Option<&str>,
    backup_dir: &Path,
    full: bool,
    on_progress: F,
) -> Result<ServiceCommandResult>
where
    F: FnMut(String) + Send,
{
    run_backup_streaming_filtered(udid, backup_dir, full, None, on_progress).await
}

/// Run a full or selective (`only`) streaming `mobilebackup2` backup.
/// When `only` is `Some`, non-matching files are discarded in-flight via `std::io::sink()`
/// so only the selected databases and backup metadata are written to disk.
pub async fn run_backup_streaming_filtered<F>(
    udid: Option<&str>,
    backup_dir: &Path,
    full: bool,
    only: Option<&[BackupCategory]>,
    mut on_progress: F,
) -> Result<ServiceCommandResult>
where
    F: FnMut(String) + Send,
{
    let allowed_file_ids: Option<std::collections::HashSet<String>> = only.map(|cats| {
        cats.iter()
            .flat_map(|c| c.file_ids())
            .collect()
    });
    if let Some(cats) = only {
        on_progress(format!(
            "Selective streaming backup enabled for categories: {:?} (unmatched files discarded in-flight)",
            cats
        ));
    }
    let (dev, provider) = litunes_core::connect_provider(udid).await?;
    let transport_label = match dev.transport {
        litunes_core::TransportKind::Usb => "USB",
        litunes_core::TransportKind::Network => "Wi-Fi",
    };
    on_progress(format!(
        "{transport_label} connection detected — using the built-in pure-Rust mobilebackup2 client"
    ));

    let _wifi_assertion = if dev.transport == litunes_core::TransportKind::Network {
        match litunes_core::acquire_wireless_sync_assertion(
            &*provider,
            "LiTunesBackup",
            "LiTunes wireless backup power assertion",
        )
        .await
        {
            Ok(guard) => {
                on_progress("Acquired AMDPowerAssertionTypeWirelessSync (keeping iPhone Wi-Fi awake)".into());
                Some(guard)
            }
            Err(e) => {
                on_progress(format!("Note: wireless power assertion unavailable ({e:#}); continuing..."));
                None
            }
        }
    } else {
        None
    };

    use idevice::{
        IdeviceService,
        afc::{
            AfcClient,
            errors::AfcError,
            opcode::{AfcFopenMode, AfcLockOp},
        },
        services::notification_proxy::NotificationProxyClient,
    };

    std::fs::create_dir_all(backup_dir)?;
    if let Err(e) = write_itunes_info_plist(&*provider, &dev.udid, backup_dir).await {
        on_progress(format!("Warning: could not pre-generate Info.plist ({e:#}); continuing..."));
    }
    on_progress("Connecting to com.apple.mobilebackup2...".into());

    // Mirror `idevicebackup2`: announce the sync over notification_proxy and
    // watch for the passcode UI *before* starting mobilebackup2. On a device
    // that was booted but not yet unlocked, iOS answers an encrypted backup's
    // keychain request by presenting the device passcode prompt; the backup
    // must then simply keep waiting for the user instead of erroring out.
    let mut np_observer = match NotificationProxyClient::connect(&*provider).await {
        Ok(mut np) => {
            let observed = [
                "com.apple.itunes-client.syncCancelRequest",
                "com.apple.itunes-client.syncSuspendRequest",
                "com.apple.itunes-client.syncResumeRequest",
                "com.apple.mobile.backup.domain_changed",
                NP_PASSCODE_PRESENTED,
                "com.apple.LocalAuthentication.ui.dismissed",
            ];
            if let Err(e) = np.observe_notifications(&observed).await {
                eprintln!("notification_proxy: could not observe notifications: {e}");
            }
            Some(np)
        }
        Err(e) => {
            eprintln!("notification_proxy unavailable: {e}");
            None
        }
    };

    post_sync_notification(&*provider, NP_SYNC_WILL_START).await;

    // Take the exclusive AFC sync lock (`/com.apple.itunes.lock_sync`), as
    // `idevicebackup2` does. It tells the device a sync session is active and
    // keeps other sync clients out while we run.
    let mut afc = AfcClient::connect(&*provider)
        .await
        .context("connecting com.apple.afc for the sync lock")?;
    let mut lockfile = afc
        .open("/com.apple.itunes.lock_sync", AfcFopenMode::Rw)
        .await
        .context("opening /com.apple.itunes.lock_sync")?;
    post_sync_notification(&*provider, NP_SYNC_LOCK_REQUEST).await;
    let mut passcode_prompted = false;
    // Everything that touches the sync lock runs in this block so the lock is
    // always released and the AFC fd always closed (dropping an AFC fd
    // unclosed panics), even when the backup fails.
    let outcome: Result<(Option<plist::Dictionary>, (u64, u64))> = async {
        for attempt in 0..50u32 {
            match lockfile.lock(AfcLockOp::ExclusiveLock).await {
                Ok(()) => break,
                Err(idevice::IdeviceError::Afc(AfcError::OpWouldBlock)) => {
                    if attempt == 49 {
                        anyhow::bail!("timeout while locking for sync");
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                }
                Err(e) => return Err(e).context("locking /com.apple.itunes.lock_sync"),
            }
        }
        post_sync_notification(&*provider, NP_SYNC_DID_START).await;

        let mut mb2 = connect_mobilebackup2(&*provider, &dev.udid)
            .await
            .context("connecting com.apple.mobilebackup2")?;

        let options = if full {
            let mut dict = plist::Dictionary::new();
            dict.insert("ForceFullBackup".into(), plist::Value::Boolean(true));
            Some(dict)
        } else {
            None
        };

        on_progress(format!(
            "Starting {} backup for {} -> {} (enter the device passcode on the iPhone if asked)",
            if full { "full" } else { "incremental" },
            dev.udid,
            backup_dir.display()
        ));

        // Relay notifications and transfer progress while the backup runs, so
        // the passcode prompt and live transfer percentage show up in the output
        // instead of looking like a hang.
        let (notify_tx, mut notify_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let (prog_tx, mut prog_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let mut observer_alive = false;
        if let Some(mut np) = np_observer.take() {
            observer_alive = true;
            tokio::spawn(async move {
                loop {
                    match np.receive_notification().await {
                        Ok(name) => {
                            if notify_tx.send(name).is_err() {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
            });
        }
        let delegate = ProgressFsBackupDelegate::new(prog_tx, allowed_file_ids);
        let backup = mb2.backup_from_path(backup_dir, Some(&dev.udid), options, &delegate);
        tokio::pin!(backup);
        let mut prog_open = true;
        let reply = loop {
            tokio::select! {
                result = &mut backup => break result.context("running mobilebackup2 backup")?,
                maybe_prog = prog_rx.recv(), if prog_open => match maybe_prog {
                    Some(line) => on_progress(line),
                    None => prog_open = false,
                },
                maybe_name = notify_rx.recv(), if observer_alive => match maybe_name {
                    Some(name) if name == NP_PASSCODE_PRESENTED => {
                        passcode_prompted = true;
                        on_progress(
                            "*** Waiting for passcode to be entered on the device ***".into(),
                        );
                    }
                    Some(name) if name == "com.apple.itunes-client.syncCancelRequest" => {
                        anyhow::bail!("Backup cancelled on the device");
                    }
                    Some(name) => {
                        on_progress(format!("device notification: {name}"));
                    }
                    None => observer_alive = false,
                },
            }
        };
        let counts = delegate.counts();
        Ok((reply, counts))
    }
    .await;

    if let Err(e) = lockfile.lock(AfcLockOp::Unlock).await {
        eprintln!("could not release the sync lock: {e}");
    }
    if let Err(e) = lockfile.close().await {
        eprintln!("could not close the sync lock file: {e}");
    }
    drop(afc);
    post_sync_notification(&*provider, NP_SYNC_DID_FINISH).await;

    let (reply, (kept, skipped)) = outcome?;
    if passcode_prompted {
        on_progress("Device passcode accepted, finishing backup...".into());
    }
    check_mb2_reply(reply, "backup")?;
    verify_backup_status_plist(backup_dir, &dev.udid)?;
    on_progress("Backup completed.".into());

    let summary = if only.is_some() {
        format!(
            "Selective backup completed for {} at {} (kept {kept} files, discarded {skipped} files)",
            dev.udid,
            backup_dir.join(&dev.udid).display()
        )
    } else {
        format!(
            "Backup completed for {} at {}",
            dev.udid,
            backup_dir.join(&dev.udid).display()
        )
    };

    Ok(ServiceCommandResult {
        report: None,
        command: "backup".into(),
        ok: true,
        output: summary,
    })
}

pub async fn run_backup_filtered(
    udid: Option<&str>,
    backup_dir: &Path,
    full: bool,
    only_spec: Option<&str>,
) -> Result<ServiceCommandResult> {
    let cats = match only_spec {
        Some(spec) => Some(parse_backup_categories(spec)?),
        None => None,
    };
    run_backup_streaming_filtered(udid, backup_dir, full, cats.as_deref(), |_| {}).await
}

/// Restore a backup from `backup_dir` onto the connected device using pure-Rust `mobilebackup2`.
pub async fn run_backup_restore_streaming<F>(
    udid: Option<&str>,
    backup_dir: &Path,
    password: Option<&str>,
    system: bool,
    settings: bool,
    mut on_progress: F,
) -> Result<ServiceCommandResult>
where
    F: FnMut(String) + Send,
{
    use idevice::services::mobilebackup2::{FsBackupDelegate, RestoreOptions};

    ensure!(
        inspect_backup_dir(backup_dir).has_manifest_db,
        "No valid Manifest.db found in {}",
        backup_dir.display()
    );

    let (backup_root, source_id): (&Path, String) = if backup_dir.join("Manifest.db").is_file() {
        let parent = backup_dir
            .parent()
            .context("backup directory has no parent root")?;
        let name = backup_dir
            .file_name()
            .and_then(|s| s.to_str())
            .context("invalid backup directory name")?
            .to_string();
        (parent, name)
    } else {
        let (dev, _) = litunes_core::connect_provider(udid).await?;
        (backup_dir, dev.udid)
    };

    on_progress("Connecting to com.apple.mobilebackup2...".into());
    let (dev, provider) = litunes_core::connect_provider(udid).await?;
    let mut mb2 = connect_mobilebackup2(&*provider, &dev.udid)
        .await
        .context("connecting com.apple.mobilebackup2")?;

    let mut opts = RestoreOptions::new()
        .with_system_files(system)
        .with_preserve_settings(settings);
    if let Some(pw) = password.filter(|s| !s.is_empty()) {
        opts = opts.with_password(pw);
    }

    on_progress(format!("Restoring backup '{source_id}'..."));
    let reply = mb2
        .restore_from_path(backup_root, Some(&source_id), Some(opts), &FsBackupDelegate)
        .await
        .context("running mobilebackup2 restore")?;
    check_mb2_reply(reply, "backup-restore")?;
    on_progress("Restore completed.".into());

    Ok(ServiceCommandResult {
        report: None,
        command: "backup-restore".into(),
        ok: true,
        output: format!("Backup restore completed for {source_id}"),
    })
}

/// Update or clean-restore iOS using a local `.ipsw` file via pure-Rust `idevice::services::restore`.
pub async fn run_idevicerestore_streaming<F>(
    udid: Option<&str>,
    ipsw_path: &Path,
    erase: bool,
    mut on_progress: F,
) -> Result<ServiceCommandResult>
where
    F: FnMut(String) + Send,
{
    use idevice::services::restore::{
        ProviderDataPorts, RestoreContext, RestoreOptions, RestoreProgressEvent, RestoredClient,
        ipsw::{Ipsw, component_path},
        progress_channel, run_restore,
    };
    use idevice::tss::{TSSRequest, extract_img4_ticket, select_build_identity};

    ensure!(
        ipsw_path.is_file(),
        "IPSW file not found: {}",
        ipsw_path.display()
    );
    let label = if erase {
        "ipsw-erase-restore"
    } else {
        "ipsw-update"
    };
    let behavior = if erase { "Erase" } else { "Update" };

    on_progress(format!(
        "Opening IPSW {} ({behavior} mode via native idevice restore)...",
        ipsw_path.display()
    ));
    let ipsw_file = tokio::fs::File::open(ipsw_path)
        .await
        .with_context(|| format!("opening IPSW {}", ipsw_path.display()))?;
    let mut ipsw = Ipsw::new(tokio::io::BufReader::new(ipsw_file))
        .await
        .context("parsing IPSW archive")?;
    let build_manifest = ipsw
        .build_manifest()
        .await
        .context("reading BuildManifest.plist from IPSW")?;

    on_progress("Connecting to restore-mode device (com.apple.mobile.restored)...".into());
    let (_dev, provider) = litunes_core::connect_provider(udid)
        .await
        .context("connecting to device for restore")?;
    let idev = provider
        .connect(RestoredClient::SERVICE_PORT)
        .await
        .context("connecting to restore port 62078")?;
    let mut restored = RestoredClient::connect(idev).await.context(
        "connecting to com.apple.mobile.restored (device must be in Restore/Recovery mode)",
    )?;

    let hw_info = restored
        .hardware_info()
        .await
        .context("querying restored HardwareInfo")?;
    let board_id = hw_info
        .get("BoardID")
        .and_then(|v| v.as_unsigned_integer())
        .context("HardwareInfo missing BoardID")?;
    let chip_id = hw_info
        .get("ChipID")
        .and_then(|v| v.as_unsigned_integer())
        .context("HardwareInfo missing ChipID")?;
    let ecid = restored.ecid().await.context("querying device ECID")?;
    on_progress(format!(
        "Restore device identified: ChipID=0x{chip_id:X}, BoardID=0x{board_id:X}, ECID=0x{ecid:X}"
    ));

    let build_identity = select_build_identity(&build_manifest, board_id, chip_id, Some(behavior))
        .or_else(|_| select_build_identity(&build_manifest, board_id, chip_id, None))
        .context("matching BuildIdentity not found in IPSW BuildManifest.plist")?;

    on_progress("Requesting personalized ApImg4Ticket from Apple TSS...".into());
    let mut tss_params = plist::Dictionary::new();
    tss_params.insert("ApBoardID".into(), board_id.into());
    tss_params.insert("ApChipID".into(), chip_id.into());
    tss_params.insert("ApECID".into(), ecid.into());
    let mut ap_nonce_bytes: Option<Vec<u8>> = None;
    if let Ok(nonce) = restored.query_value("ApNonce").await {
        if let Some(d) = nonce.as_data() {
            ap_nonce_bytes = Some(d.to_vec());
        }
        tss_params.insert("ApNonce".into(), nonce);
    }
    let mut sep_nonce_bytes: Option<Vec<u8>> = None;
    if let Ok(sep_nonce) = restored.query_value("SEPNonce").await {
        if let Some(d) = sep_nonce.as_data() {
            sep_nonce_bytes = Some(d.to_vec());
        }
        tss_params.insert("ApSepNonce".into(), sep_nonce);
    }
    if let Ok(prod) = restored.query_value("ProductionMode").await {
        tss_params.insert("ApProductionMode".into(), prod);
    }
    if let Ok(sec) = restored.query_value("SecurityMode").await {
        tss_params.insert("ApSecurityMode".into(), sec);
    }
    if let Ok(dom) = restored.query_value("SecurityDomain").await {
        tss_params.insert("ApSecurityDomain".into(), dom);
    }

    let mut tss_req = TSSRequest::new();
    tss_req.set_ap_img4_ticket(true);
    tss_req.add_common_tags(board_id, chip_id, ecid, ap_nonce_bytes, sep_nonce_bytes);
    tss_req.add_ap_tags(build_identity);
    tss_req
        .populate_from_manifest(build_identity, &tss_params, None)
        .context("populating TSS request from BuildManifest")?;
    let tss_resp = tss_req
        .send()
        .await
        .context("sending TSS personalization request")?;
    let tss_dict = tss_resp
        .as_dictionary()
        .context("TSS response was not a plist dictionary")?;
    let tss_ticket = extract_img4_ticket(tss_dict).context("extracting ApImg4Ticket")?;

    // Extract root filesystem DMG to a temporary file so ASR can seek/stream it.
    let tmp_os_path = std::env::temp_dir().join(format!(
        "litunes-restore-os-{}.dmg",
        std::process::id()
    ));
    let mut os_file_opt: Option<tokio::fs::File> = None;
    if let Ok(os_entry) = component_path(build_identity, "OS") {
        on_progress(format!("Extracting filesystem image ({os_entry})..."));
        let mut out_file = tokio::fs::File::create(&tmp_os_path)
            .await
            .with_context(|| format!("creating temp DMG {}", tmp_os_path.display()))?;
        ipsw.extract_to_writer(&os_entry, &mut out_file)
            .await
            .with_context(|| format!("extracting {os_entry} from IPSW"))?;
        drop(out_file);
        os_file_opt = Some(tokio::fs::File::open(&tmp_os_path).await?);
    }

    let mut restore_opts = RestoreOptions::new();
    restore_opts.update_baseband = false;
    let mut opts_dict = restore_opts.build();
    if !erase {
        opts_dict.insert("UpdateInstall".into(), true.into());
    }

    let (prog_tx, mut prog_rx) = progress_channel();
    let mut data_ports = ProviderDataPorts {
        provider: &*provider,
    };

    let restore_res = {
        let ctx = RestoreContext {
            restored: &mut restored,
            build_identity,
            board_id,
            chip_id,
            ecid,
            tss_ticket: &tss_ticket,
            components: &mut ipsw,
            filesystem: os_file_opt
                .as_mut()
                .map(|f| f as &mut dyn idevice::services::restore::FilesystemImage),
            data_ports: &mut data_ports,
            progress: Some(prog_tx),
            cancel: None,
        };

        let restore_fut = run_restore(ctx, opts_dict);
        tokio::pin!(restore_fut);

        loop {
            tokio::select! {
                res = &mut restore_fut => break res,
                ev = prog_rx.recv() => {
                    if let Some(event) = ev {
                        match event {
                            RestoreProgressEvent::Operation { operation, progress } => {
                                on_progress(format!("Restore operation {operation}: {progress}%"));
                            }
                            RestoreProgressEvent::Step(step) => {
                                on_progress(format!("Restore step: {step}"));
                            }
                            RestoreProgressEvent::Transfer { component, sent, total } => {
                                if let Some(tot) = total {
                                    on_progress(format!("Streaming {component}: {sent}/{tot} bytes"));
                                } else {
                                    on_progress(format!("Streaming {component}: {sent} bytes"));
                                }
                            }
                        }
                    }
                }
            }
        }
    };

    let _ = tokio::fs::remove_file(&tmp_os_path).await;
    restore_res.context("native idevice restore failed")?;
    on_progress("Restore completed.".into());

    Ok(ServiceCommandResult {
        report: None,
        command: label.into(),
        ok: true,
        output: format!(
            "Native IPSW {behavior} restore completed ({})",
            ipsw_path.display()
        ),
    })
}

#[derive(Clone, Debug, Serialize)]
pub struct MultiFlashDeviceResult {
    pub udid: String,
    pub ok: bool,
    pub detail: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct MultiFlashReport {
    pub ipsw: String,
    pub erase: bool,
    pub total: usize,
    pub succeeded: usize,
    pub failed: usize,
    pub devices: Vec<MultiFlashDeviceResult>,
}

/// Apply an IPSW update or clean restore in parallel across all connected USB iOS devices.
pub async fn firmware_apply_multi(
    ipsw_path: &Path,
    erase: bool,
    yes: bool,
) -> Result<MultiFlashReport> {
    ensure!(
        yes,
        "Refusing multi-device firmware flash without --yes confirmation"
    );
    ensure!(
        ipsw_path.is_file(),
        "IPSW file not found: {}",
        ipsw_path.display()
    );
    let devices: Vec<String> = litunes_core::list_devices()
        .await?
        .into_iter()
        .filter(|d| d.transport == litunes_core::TransportKind::Usb)
        .map(|d| d.udid)
        .collect();
    ensure!(
        !devices.is_empty(),
        "No USB iOS devices detected for multi-device flash"
    );

    let mut set = tokio::task::JoinSet::new();
    for dev_udid in devices {
        let ipsw = ipsw_path.to_path_buf();
        set.spawn(async move {
            let res = run_idevicerestore_streaming(Some(&dev_udid), &ipsw, erase, |_| {}).await;
            match res {
                Ok(r) => MultiFlashDeviceResult {
                    udid: dev_udid,
                    ok: true,
                    detail: r.output,
                },
                Err(e) => MultiFlashDeviceResult {
                    udid: dev_udid,
                    ok: false,
                    detail: format!("{e:#}"),
                },
            }
        });
    }

    let mut results = Vec::new();
    while let Some(joined) = set.join_next().await {
        match joined {
            Ok(item) => results.push(item),
            Err(e) => results.push(MultiFlashDeviceResult {
                udid: String::new(),
                ok: false,
                detail: format!("flash task panicked: {e}"),
            }),
        }
    }
    results.sort_by(|a, b| a.udid.cmp(&b.udid));
    let succeeded = results.iter().filter(|r| r.ok).count();
    let failed = results.len().saturating_sub(succeeded);

    Ok(MultiFlashReport {
        ipsw: ipsw_path.display().to_string(),
        erase,
        total: results.len(),
        succeeded,
        failed,
        devices: results,
    })
}

pub async fn diff_backup_snapshots(
    older_dir: &Path,
    newer_dir: &Path,
    password: Option<&str>,
    max_entries: usize,
) -> Result<litunes_backup::BackupDiffReport> {
    let o = older_dir.to_path_buf();
    let n = newer_dir.to_path_buf();
    let pw = password.map(str::to_string);
    tokio::task::spawn_blocking(move || litunes_backup::diff_backups(&o, &n, pw.as_deref(), max_entries))
        .await
        .context("backup-diff worker panicked")?
}

pub async fn search_backup_export(
    export_dir: &Path,
    query: &str,
    limit: usize,
) -> Result<litunes_backup::BackupSearchReport> {
    let dir = export_dir.to_path_buf();
    let q = query.to_string();
    tokio::task::spawn_blocking(move || litunes_backup::search_exported_backup(&dir, &q, limit))
        .await
        .context("backup-search worker panicked")?
}

pub async fn list_backup_people(export_dir: &Path) -> Result<litunes_backup::PeopleListReport> {
    let dir = export_dir.to_path_buf();
    tokio::task::spawn_blocking(move || litunes_backup::list_people(&dir))
        .await
        .context("backup-people worker panicked")?
}

pub async fn export_backup_person(
    export_dir: &Path,
    person: &str,
    output_dir: &Path,
) -> Result<litunes_backup::PersonExportReport> {
    let dir = export_dir.to_path_buf();
    let p = person.to_string();
    let out = output_dir.to_path_buf();
    tokio::task::spawn_blocking(move || litunes_backup::export_person_timeline(&dir, &p, &out))
        .await
        .context("backup-person worker panicked")?
}

/// Search `Manifest.db` files using SQLite `LIKE` syntax, optionally sorted largest-first.
pub async fn search_backup_manifest_files(
    backup_dir: &Path,
    password: Option<&str>,
    domain_like: Option<&str>,
    path_like: Option<&str>,
    sort_by_size: bool,
    limit: usize,
) -> Result<litunes_backup::BackupFileSearchReport> {
    let dir = backup_dir.to_path_buf();
    let pw = password.map(str::to_string);
    let dom = domain_like.map(str::to_string);
    let pat = path_like.map(str::to_string);
    tokio::task::spawn_blocking(move || {
        litunes_backup::search_backup_files(
            &dir,
            pw.as_deref(),
            dom.as_deref(),
            pat.as_deref(),
            sort_by_size,
            limit,
        )
    })
    .await
    .context("backup-files worker panicked")?
}

/// Replace a single file inside a plain or encrypted backup, updating Size/SHA-1 Digest and re-encrypting `Manifest.db`.
pub async fn replace_backup_manifest_file(
    backup_dir: &Path,
    password: Option<&str>,
    target: &str,
    new_file: &Path,
    yes: bool,
) -> Result<litunes_backup::BackupFileReplaceReport> {
    let dir = backup_dir.to_path_buf();
    let pw = password.map(str::to_string);
    let tgt = target.to_string();
    let nf = new_file.to_path_buf();
    tokio::task::spawn_blocking(move || {
        litunes_backup::replace_backup_file(&dir, pw.as_deref(), &tgt, &nf, yes)
    })
    .await
    .context("backup-replace worker panicked")?
}

/// Delete a single file from a plain or encrypted backup and re-encrypt `Manifest.db`.
pub async fn delete_backup_manifest_file(
    backup_dir: &Path,
    password: Option<&str>,
    target: &str,
    yes: bool,
) -> Result<litunes_backup::BackupFileDeleteReport> {
    let dir = backup_dir.to_path_buf();
    let pw = password.map(str::to_string);
    let tgt = target.to_string();
    tokio::task::spawn_blocking(move || {
        litunes_backup::delete_backup_file(&dir, pw.as_deref(), &tgt, yes)
    })
    .await
    .context("backup-delete worker panicked")?
}

/// Verify structural and SHA-1 integrity of a plain or encrypted backup (missing blobs, orphans, digests).
pub async fn verify_backup_dir(
    backup_dir: &Path,
    password: Option<&str>,
    check_sha1: bool,
    max_issues: usize,
) -> Result<litunes_backup::BackupVerifyReport> {
    let dir = backup_dir.to_path_buf();
    let pw = password.map(str::to_string);
    tokio::task::spawn_blocking(move || {
        litunes_backup::verify_backup_integrity(&dir, pw.as_deref(), check_sha1, max_issues)
    })
    .await
    .context("backup-verify worker panicked")?
}

/// Factory reset (Erase All Content & Settings) over `com.apple.mobilebackup2` (`confirm_erase` must be true).
pub async fn erase_device_factory_reset(
    udid: Option<&str>,
    confirm_erase: bool,
) -> Result<ServiceCommandResult> {
    ensure!(
        confirm_erase,
        "Refusing to erase device without explicit confirmation"
    );
    use idevice::services::mobilebackup2::FsBackupDelegate;
    let (dev, provider) = litunes_core::connect_provider(udid).await?;
    let mut mb2 = connect_mobilebackup2(&*provider, &dev.udid)
        .await
        .context("connecting com.apple.mobilebackup2")?;
    let tmp = std::env::temp_dir().join("litunes_erase_tmp");
    std::fs::create_dir_all(&tmp)?;
    let delegate = FsBackupDelegate;
    mb2.erase_device_from_path(&tmp, &delegate)
        .await
        .context("sending EraseDevice over mobilebackup2")?;
    Ok(ServiceCommandResult {
        report: None,
        command: "erase-device".into(),
        ok: true,
        output: "EraseDevice (gyári visszaállítás) elküldve a készüléknek.".into(),
    })
}

pub async fn extract_backup(
    backup_dir: &Path,
    output_dir: &Path,
    category: Option<&str>,
    password: Option<&str>,
) -> Result<ServiceCommandResult> {
    let bdir = backup_dir.to_path_buf();
    let odir = output_dir.to_path_buf();
    let cat = category.map(str::to_string);
    let pw = password.map(str::to_string);
    let res = tokio::task::spawn_blocking(move || {
        litunes_backup::extract_backup(&bdir, &odir, cat.as_deref(), pw.as_deref(), None)
    })
    .await
    .context("backup-extract worker panicked")??;
    Ok(ServiceCommandResult {
        report: Some(res.report),
        command: "backup-extract".into(),
        ok: true,
        output: res.human_log,
    })
}

pub async fn extract_backup_filtered(
    backup_dir: &Path,
    output_dir: &Path,
    password: Option<&str>,
    file_pattern: Option<&str>,
    domain_pattern: Option<&str>,
    preserve_relative: bool,
    workers: usize,
) -> Result<ServiceCommandResult> {
    let bdir = backup_dir.to_path_buf();
    let odir = output_dir.to_path_buf();
    let pw = password.map(str::to_string);
    let fp = file_pattern.map(str::to_string);
    let dp = domain_pattern.map(str::to_string);
    let res = tokio::task::spawn_blocking(move || {
        let filter = litunes_backup::CustomExtractFilter {
            file_pattern: fp.as_deref(),
            domain_pattern: dp.as_deref(),
            preserve_relative,
            workers,
        };
        litunes_backup::extract_backup_filtered(&bdir, None, pw.as_deref(), &odir, &filter)
    })
    .await
    .context("backup-extract worker panicked")??;
    Ok(ServiceCommandResult {
        report: Some(res.report),
        command: "backup-extract".into(),
        ok: true,
        output: res.human_log,
    })
}

pub async fn export_backup_data(
    kind: &str,
    extracted_dir: &Path,
    output_dir: &Path,
) -> Result<ServiceCommandResult> {
    let kind_owned = kind.to_string();
    let edir = extracted_dir.to_path_buf();
    let odir = output_dir.to_path_buf();
    let res = tokio::task::spawn_blocking(move || {
        litunes_backup::export_backup(&kind_owned, &edir, &odir)
    })
    .await
    .context("backup-export worker panicked")??;
    Ok(ServiceCommandResult {
        report: Some(res.report),
        command: "backup-export".into(),
        ok: true,
        output: res.human_log,
    })
}

pub async fn firmware_status() -> Result<ServiceCommandResult> {
    if let Ok(summary) = litunes_core::read_device_summary(None).await {
        let output = format!(
            "Mode: Normal\n  udid: {}\n  product_type: {}\n  marketing_name: {}\n  ios_version: {}\n  build_version: {}",
            summary.udid,
            summary.product_type,
            summary.model_name,
            summary.product_version,
            summary.build_version,
        );
        return Ok(ServiceCommandResult {
            report: None,
            command: "firmware-status".into(),
            ok: true,
            output,
        });
    }

    // Pure-Rust Linux sysfs USB scan for Apple Recovery (0x1281), DFU (0x1227), or WTF (0x1222) modes.
    let mut recovery_lines = Vec::new();
    if let Ok(entries) = std::fs::read_dir("/sys/bus/usb/devices") {
        for ent in entries.flatten() {
            let p = ent.path();
            let vid = std::fs::read_to_string(p.join("idVendor"))
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase();
            if vid != "05ac" {
                continue;
            }
            let pid = std::fs::read_to_string(p.join("idProduct"))
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase();
            let mode = match pid.as_str() {
                "1281" => "Recovery Mode",
                "1227" => "DFU Mode",
                "1222" => "WTF Mode",
                "1280" => "iBoot / Recovery",
                _ => continue,
            };
            let serial = std::fs::read_to_string(p.join("serial"))
                .unwrap_or_default()
                .trim()
                .to_string();
            let prod = std::fs::read_to_string(p.join("product"))
                .unwrap_or_default()
                .trim()
                .to_string();
            recovery_lines.push(format!(
                "Mode: {mode} (USB 05ac:{pid})\nProduct: {}\nSerial: {}",
                if prod.is_empty() { "Apple Mobile Device" } else { &prod },
                if serial.is_empty() { "-" } else { &serial }
            ));
        }
    }

    if !recovery_lines.is_empty() {
        return Ok(ServiceCommandResult {
            report: None,
            command: "firmware-status".into(),
            ok: true,
            output: recovery_lines.join("\n\n"),
        });
    }

    Ok(ServiceCommandResult {
        report: None,
        command: "firmware-status".into(),
        ok: false,
        output: "No iOS device detected in Normal, Recovery, or DFU mode.".into(),
    })
}

pub async fn firmware_download(version: &str, output_dir: &Path) -> Result<ServiceCommandResult> {
    let summary = litunes_core::read_device_summary(None)
        .await
        .context("connecting device to determine ProductType for IPSW download")?;
    ensure!(
        !summary.product_type.is_empty(),
        "Connected device did not report a ProductType"
    );
    let catalog = list_ipsw_firmwares(&summary.product_type, false).await?;
    let chosen = if version.eq_ignore_ascii_case("latest") {
        catalog
            .firmwares
            .iter()
            .find(|f| f.signed)
            .or_else(|| catalog.firmwares.first())
    } else {
        catalog
            .firmwares
            .iter()
            .find(|f| f.version == version || f.buildid.eq_ignore_ascii_case(version))
    }
    .ok_or_else(|| {
        anyhow::anyhow!(
            "No IPSW firmware matching '{version}' found for {}",
            summary.product_type
        )
    })?;

    let cancel = Arc::new(AtomicBool::new(false));
    let last_pct = Arc::new(std::sync::atomic::AtomicU64::new(u64::MAX));
    let last_pct_cb = Arc::clone(&last_pct);
    let dest = download_ipsw_url_cancellable(&chosen.url, output_dir, cancel, move |dl, total| {
        if total > 0 {
            let pct = (dl.saturating_mul(100)) / total;
            let prev = last_pct_cb.swap(pct, Ordering::Relaxed);
            if prev != pct {
                let dl_mb = dl as f64 / (1024.0 * 1024.0);
                let tot_mb = total as f64 / (1024.0 * 1024.0);
                eprintln!("IPSW download: {pct}% ({dl_mb:.1} / {tot_mb:.1} MB)");
            }
        }
    })
    .await?;
    Ok(ServiceCommandResult {
        report: None,
        command: "firmware-download".into(),
        ok: true,
        output: format!(
            "Downloaded iOS {} ({}) for {} -> {}",
            chosen.version,
            chosen.buildid,
            summary.product_type,
            dest.display()
        ),
    })
}

pub async fn firmware_apply(ipsw: &Path, restore_erase: bool) -> Result<ServiceCommandResult> {
    run_idevicerestore_streaming(None, ipsw, restore_erase, |_| {}).await
}

pub async fn list_profiles(udid: Option<&str>) -> Result<ServiceCommandResult> {
    use idevice::{IdeviceService, services::misagent::MisagentClient};

    let (_dev, provider) = litunes_core::connect_provider(udid).await?;
    let mut mis = MisagentClient::connect(&*provider)
        .await
        .context("connecting com.apple.misagent")?;
    let profiles = mis
        .copy_all()
        .await
        .context("copying provisioning profiles")?;
    let mut lines = vec![format!("Found {} provisioning profile(s)", profiles.len())];
    for (idx, raw) in profiles.iter().enumerate() {
        let text = String::from_utf8_lossy(raw);
        let name =
            extract_plist_string(&text, "Name").unwrap_or_else(|| format!("Profile #{}", idx + 1));
        let uuid = extract_plist_string(&text, "UUID").unwrap_or_default();
        lines.push(format!("  - {name} ({uuid}, {} B)", raw.len()));
    }
    Ok(ServiceCommandResult {
        report: None,
        command: "profiles".into(),
        ok: true,
        output: lines.join("\n"),
    })
}

fn extract_plist_string(xml: &str, key: &str) -> Option<String> {
    let needle = format!("<key>{key}</key>");
    let pos = xml.find(&needle)?;
    let rest = &xml[pos + needle.len()..];
    let s_start = rest.find("<string>")? + "<string>".len();
    let s_end = rest[s_start..].find("</string>")?;
    Some(rest[s_start..s_start + s_end].trim().to_string())
}

pub async fn dev_screenshot(udid: Option<&str>, output: &Path) -> Result<ServiceCommandResult> {
    use idevice::{IdeviceService, services::screenshotr::ScreenshotService};

    let (_dev, provider) = litunes_core::connect_provider(udid).await?;
    let mut scr = ScreenshotService::connect(&*provider)
        .await
        .context("connecting com.apple.mobile.screenshotr (requires Developer Mode + DDI)")?;
    let bytes = scr.take_screenshot().await.context("taking screenshot")?;
    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(output, &bytes)
        .with_context(|| format!("writing screenshot to {}", output.display()))?;
    Ok(ServiceCommandResult {
        report: None,
        command: "screenshot".into(),
        ok: true,
        output: format!(
            "Screenshot saved to {} ({} B)",
            output.display(),
            bytes.len()
        ),
    })
}

/// Simulate GPS location on the connected iOS device using pure-Rust `LocationSimulationService`.
pub async fn dev_set_location(
    udid: Option<&str>,
    lat: f64,
    lon: f64,
) -> Result<ServiceCommandResult> {
    use idevice::{IdeviceService, services::simulate_location::LocationSimulationService};

    let (dev, provider) = litunes_core::connect_provider(udid).await?;
    let mut loc = LocationSimulationService::connect(&*provider)
        .await
        .context("connecting com.apple.dt.simulatelocation (Developer Disk Image may be required)")?;
    loc.set(&lat.to_string(), &lon.to_string())
        .await
        .context("sending simulated GPS coordinates")?;
    Ok(ServiceCommandResult {
        report: None,
        command: "set-location".into(),
        ok: true,
        output: format!("Simulated location set to {lat:.6}, {lon:.6} on {}", dev.udid),
    })
}

/// Pair or unpair the USB device with this host using pure-Rust `LockdownClient` + `UsbmuxdConnection`.
pub async fn pair_device(
    udid: Option<&str>,
    unpair: bool,
    yes: bool,
) -> Result<ServiceCommandResult> {
    use idevice::{
        IdeviceService,
        provider::UsbmuxdProvider,
        services::lockdown::LockdownClient,
        usbmuxd::{UsbmuxdAddr, UsbmuxdConnection},
    };

    if unpair {
        anyhow::ensure!(yes, "Refusing to unpair device without --yes");
    }

    let mut mux = UsbmuxdConnection::default()
        .await
        .context("connecting to usbmuxd")?;
    let devs = mux.get_devices().await.context("listing USB devices from usbmuxd")?;
    let target = if let Some(u) = udid {
        devs.into_iter()
            .find(|d| d.udid.eq_ignore_ascii_case(u))
            .ok_or_else(|| anyhow::anyhow!("USB device '{u}' not found in usbmuxd"))?
    } else {
        devs.into_iter()
            .next()
            .ok_or_else(|| anyhow::anyhow!("No USB iOS device connected (usbmuxd returned 0 devices)"))?
    };

    let buid = mux.get_buid().await.context("reading usbmuxd SystemBUID")?;
    let provider = UsbmuxdProvider {
        addr: UsbmuxdAddr::from_env_var().unwrap_or_default(),
        tag: target.device_id,
        udid: target.udid.clone(),
        device_id: target.device_id,
        label: "LiTunes".into(),
    };

    if unpair {
        let host_id = mux
            .get_pair_record(&target.udid)
            .await
            .ok()
            .map(|p| p.host_id)
            .unwrap_or_else(|| buid.clone());
        if let Ok(mut lc) = LockdownClient::connect(&provider).await {
            let _ = lc.unpair(&host_id).await;
        }
        let _ = mux.delete_pair_record(&target.udid).await;
        return Ok(ServiceCommandResult {
            report: None,
            command: "unpair".into(),
            ok: true,
            output: format!("Unpaired device {} and removed local pairing record.", target.udid),
        });
    }

    let mut lc = LockdownClient::connect(&provider)
        .await
        .context("connecting to lockdownd for pairing")?;
    let host_id = uuid::Uuid::new_v4().to_string().to_uppercase();
    let pairing = lc
        .pair(&host_id, &buid, Some("LiTunes"))
        .await
        .context("pairing with device (unlock iPhone and tap 'Trust This Computer')")?;
    let record_bytes = pairing
        .serialize()
        .context("serializing new pairing record")?;
    mux.save_pair_record(&target.udid, record_bytes)
        .await
        .context("saving pairing record to usbmuxd")?;

    Ok(ServiceCommandResult {
        report: None,
        command: "pair".into(),
        ok: true,
        output: format!("Successfully paired with {} and saved pairing record.", target.udid),
    })
}

/// Enable or disable iOS backup encryption using pure-Rust `mobilebackup2`
/// and verify the resulting `WillEncrypt` state via `lockdownd`.
pub async fn backup_encryption(
    udid: Option<&str>,
    enable: bool,
    password: &str,
    backup_dir: Option<&Path>,
    yes: bool,
) -> Result<ServiceCommandResult> {
    use idevice::{
        IdeviceService,
        services::{lockdown::LockdownClient, mobilebackup2::FsBackupDelegate},
    };

    anyhow::ensure!(
        yes,
        "Refusing to change backup encryption state without --yes"
    );
    anyhow::ensure!(
        !password.is_empty(),
        "Backup encryption password cannot be empty"
    );

    let (dev, provider) = litunes_core::connect_provider(udid).await?;
    let root = backup_dir
        .map(Path::to_path_buf)
        .unwrap_or_else(|| std::env::temp_dir().join("litunes_mb2_enc"));
    std::fs::create_dir_all(&root)?;

    let mut mb2 = connect_mobilebackup2(&*provider, &dev.udid)
        .await
        .context("connecting com.apple.mobilebackup2")?;
    let (old_pw, new_pw) = if enable {
        (None, Some(password))
    } else {
        (Some(password), None)
    };
    mb2.change_password_from_path(&root, old_pw, new_pw, &FsBackupDelegate)
        .await
        .context("changing backup encryption state (enter device passcode on iPhone if prompted)")?;
    drop(mb2);

    // Verify actual device state via lockdownd com.apple.mobile.backup -> WillEncrypt
    let mut verified = false;
    if let Ok(mut lc) = LockdownClient::connect(&*provider).await
        && let Ok(pair) = provider.get_pairing_file().await
        && lc.start_session(&pair).await.is_ok()
        && let Ok(val) = lc
            .get_value(Some("com.apple.mobile.backup"), Some("WillEncrypt"))
            .await
        && let Some(will_encrypt) = val.as_boolean()
    {
        anyhow::ensure!(
            will_encrypt == enable,
            "device rejected backup encryption change: WillEncrypt = {will_encrypt} (expected {enable}); check passcode/password on iPhone"
        );
        verified = true;
    }

    let manifest = root.join(&dev.udid).join("Manifest.plist");
    if !verified && manifest.is_file() {
        let encrypted = read_manifest_is_encrypted(&manifest)?;
        anyhow::ensure!(
            encrypted == enable,
            "device accepted the request but Manifest.plist says IsEncrypted = {encrypted} (expected {enable})"
        );
        verified = true;
    }

    Ok(ServiceCommandResult {
        report: None,
        command: "backup-encryption".into(),
        ok: true,
        output: format!(
            "Backup encryption turned {} ({})",
            if enable { "ON" } else { "OFF" },
            if verified {
                "verified via device lockdown WillEncrypt"
            } else {
                "request completed on device"
            }
        ),
    })
}

fn read_manifest_is_encrypted(path: &Path) -> Result<bool> {
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let value: plist::Value =
        plist::from_bytes(&bytes).with_context(|| format!("parsing {}", path.display()))?;
    value
        .as_dictionary()
        .and_then(|d| d.get("IsEncrypted"))
        .and_then(|v| v.as_boolean())
        .context("Manifest.plist has no IsEncrypted")
}

#[derive(Clone, Debug, Serialize)]
pub struct UdevRuleReport {
    pub target_file: &'static str,
    pub rules: &'static str,
    pub install_hint: &'static str,
}

/// Returns udev rules allowing non-root USB access to Apple Normal, Recovery, and DFU devices.
pub fn udev_rule() -> UdevRuleReport {
    const RULES: &str = r#"# Apple iPhone/iPad (Normal, Recovery, DFU, WTF) non-root USB access
SUBSYSTEM=="usb", ATTR{idVendor}=="05ac", ATTR{idProduct}=="12a8", MODE="0660", GROUP="plugdev", TAG+="uaccess"
SUBSYSTEM=="usb", ATTR{idVendor}=="05ac", ATTR{idProduct}=="1281", MODE="0660", GROUP="plugdev", TAG+="uaccess"
SUBSYSTEM=="usb", ATTR{idVendor}=="05ac", ATTR{idProduct}=="1227", MODE="0660", GROUP="plugdev", TAG+="uaccess"
SUBSYSTEM=="usb", ATTR{idVendor}=="05ac", ATTR{idProduct}=="1222", MODE="0660", GROUP="plugdev", TAG+="uaccess"
SUBSYSTEM=="usb", ATTR{idVendor}=="05ac", MODE="0660", GROUP="plugdev", TAG+="uaccess""#;
    UdevRuleReport {
        target_file: "/etc/udev/rules.d/39-apple-mobile-device.rules",
        rules: RULES,
        install_hint: "sudo tee /etc/udev/rules.d/39-apple-mobile-device.rules && sudo udevadm control --reload-rules && sudo udevadm trigger",
    }
}

/// Lists Wi-Fi (Network) Apple devices via direct mDNS (`_apple-mobdev2._tcp`) + lockdown TCP 62078 probe.
pub async fn discover_network_devices() -> Result<Vec<litunes_core::WifiEndpoint>> {
    litunes_core::wifi::browse_wifi_endpoints().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "Live network test (starts IPSW download and cancels on first chunk)"]
    async fn live_ipsw_start_and_immediate_cancel() {
        let matches = search_ipsw_device_catalog("iPhone 15 Pro Max")
            .await
            .expect("device catalog lookup");
        assert!(!matches.is_empty(), "expected iPhone 15 Pro Max in catalog");
        let cat = list_ipsw_firmwares(&matches[0].identifier, true)
            .await
            .expect("signed IPSW lookup");
        let first = cat.firmwares.first().expect("at least one signed IPSW");
        println!(
            "Found signed IPSW: {} iOS {} ({}) -> {}",
            matches[0].identifier, first.version, first.buildid, first.url
        );

        let dest_dir = std::env::temp_dir().join("litunes_ipsw_cancel_test");
        let _ = std::fs::remove_dir_all(&dest_dir);
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_cb = cancel.clone();
        let res = download_ipsw_url_cancellable(&first.url, &dest_dir, cancel, move |dl, tot| {
            println!("First chunk received: {dl} / {tot} bytes -> cancelling immediately");
            cancel_cb.store(true, Ordering::Relaxed);
        })
        .await;
        assert!(res.is_err(), "expected cancellation error, got {res:?}");
        let leftover = std::fs::read_dir(&dest_dir)
            .map(|rd| rd.count())
            .unwrap_or(0);
        let _ = std::fs::remove_dir_all(&dest_dir);
        assert_eq!(
            leftover, 0,
            "expected .part file to be cleaned up on cancel"
        );
    }

    /// P0.5 regression: `backup-encryption` must be able to tell the real
    /// encryption state from `Manifest.plist` instead of reporting success
    /// unconditionally.
    #[test]
    fn manifest_is_encrypted_is_read_correctly() {
        let dir = std::env::temp_dir().join(format!(
            "litunes-manifest-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        for expected in [true, false] {
            let mut dict = plist::Dictionary::new();
            dict.insert("IsEncrypted".into(), plist::Value::Boolean(expected));
            let path = dir.join(format!("Manifest-{expected}.plist"));
            plist::Value::Dictionary(dict)
                .to_file_xml(&path)
                .expect("write Manifest.plist fixture");
            assert_eq!(
                read_manifest_is_encrypted(&path).expect("read IsEncrypted"),
                expected
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn manifest_without_is_encrypted_is_rejected() {
        let path = std::env::temp_dir().join(format!(
            "litunes-manifest-missing-{}.plist",
            std::process::id()
        ));
        let mut dict = plist::Dictionary::new();
        dict.insert("Version".into(), plist::Value::String("10.0".into()));
        plist::Value::Dictionary(dict)
            .to_file_xml(&path)
            .expect("write Manifest.plist fixture");
        assert!(read_manifest_is_encrypted(&path).is_err());
        let _ = std::fs::remove_file(&path);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn output_with_timeout_kills_stalled_subprocess() {
        let mut cmd = tokio::process::Command::new("sleep");
        cmd.arg("30");
        let start = std::time::Instant::now();
        let err = output_with_timeout(cmd, std::time::Duration::from_millis(150), "sleep-test")
            .await
            .expect_err("stalled process must time out");
        assert!(err.to_string().contains("timed out"), "unexpected err: {err}");
        assert!(start.elapsed() < std::time::Duration::from_secs(5));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn streaming_cmd_watchdog_kills_idle_subprocess() {
        let start = std::time::Instant::now();
        let err = run_streaming_cmd_with_idle_timeout(
            "sleep",
            &["30".to_string()],
            "stream-idle-test",
            std::time::Duration::from_millis(150),
            |_| {},
        )
        .await
        .expect_err("idle streaming process must time out");
        assert!(
            err.to_string().contains("inactivity"),
            "unexpected err: {err}"
        );
        assert!(start.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn backup_file_id_matches_known_ios_hashes() {
        assert_eq!(
            backup_file_id("HomeDomain", "Library/SMS/sms.db"),
            "3d0d7e5fb2ce288813306e4d4636395e047a3d28"
        );
        assert_eq!(
            backup_file_id("HomeDomain", "Library/AddressBook/AddressBook.sqlitedb"),
            "31bb7ba8914766d4ba40d6dfb6113c8b614be442"
        );
        assert_eq!(
            backup_file_id("HomeDomain", "Library/CallHistoryDB/CallHistory.storedata"),
            "5a4935c78a5255723f707230a451d79c540d2741"
        );
        assert_eq!(
            backup_file_id("AppDomainGroup-group.com.apple.notes", "NoteStore.sqlite"),
            "4f98687d8ab0d6d1a371110e6b7300f6e465bef2"
        );
        let cats = parse_backup_categories("sms, contacts, notes").unwrap();
        assert_eq!(
            cats,
            vec![BackupCategory::Sms, BackupCategory::Contacts, BackupCategory::Notes]
        );
        assert!(parse_backup_categories("unknown_cat").is_err());
    }

    #[tokio::test]
    async fn selective_backup_delegate_discards_unmatched_files_in_flight() {
        use idevice::services::mobilebackup2::BackupDelegate;
        let tmp = std::env::temp_dir().join(format!("litunes-selective-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let allowed: std::collections::HashSet<String> = BackupCategory::Sms
            .file_ids()
            .into_iter()
            .collect();
        let delegate = ProgressFsBackupDelegate::new(tx, Some(allowed));

        // Allowed SMS DB is written to disk.
        let sms_path = tmp.join("3d").join("3d0d7e5fb2ce288813306e4d4636395e047a3d28");
        delegate.create_dir_all(sms_path.parent().unwrap()).await.unwrap();
        let mut w = delegate.create_file_write(&sms_path).await.unwrap();
        w.write_all(b"sms-data").unwrap();
        drop(w);
        assert_eq!(std::fs::read(&sms_path).unwrap(), b"sms-data");

        // Root metadata file is always written to disk.
        let manifest = tmp.join("Manifest.plist");
        let mut mw = delegate.create_file_write(&manifest).await.unwrap();
        mw.write_all(b"plist").unwrap();
        drop(mw);
        assert_eq!(std::fs::read(&manifest).unwrap(), b"plist");

        // Unrelated file is discarded to sink() and never created on disk.
        let other_dir = tmp.join("aa");
        delegate.create_dir_all(&other_dir).await.unwrap();
        assert!(!other_dir.exists());
        let other_file = other_dir.join("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
        let mut ow = delegate.create_file_write(&other_file).await.unwrap();
        ow.write_all(b"huge-unwanted-payload").unwrap();
        drop(ow);
        assert!(!other_file.exists());
        assert_eq!(delegate.counts(), (2, 1));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
