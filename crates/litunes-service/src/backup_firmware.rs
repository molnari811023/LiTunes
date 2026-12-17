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

const DEFAULT_STREAM_IDLE_TIMEOUT_SECS: u64 = 600;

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

/// `FsBackupDelegate` wrapper that streams throttled percentage/byte progress
/// lines to a channel so CLI and TUI show live progress during built-in
/// `mobilebackup2` runs (especially over Wi-Fi).
struct ProgressFsBackupDelegate {
    tx: tokio::sync::mpsc::UnboundedSender<String>,
    last_emit: std::sync::Mutex<std::time::Instant>,
}

impl ProgressFsBackupDelegate {
    fn new(tx: tokio::sync::mpsc::UnboundedSender<String>) -> Self {
        Self {
            tx,
            last_emit: std::sync::Mutex::new(
                std::time::Instant::now()
                    .checked_sub(std::time::Duration::from_secs(5))
                    .unwrap_or_else(std::time::Instant::now),
            ),
        }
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
        idevice::services::mobilebackup2::FsBackupDelegate.create_file_write(path)
    }
    fn create_dir_all<'a>(
        &'a self,
        path: &'a Path,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = std::result::Result<(), idevice::IdeviceError>> + Send + 'a>,
    > {
        idevice::services::mobilebackup2::FsBackupDelegate.create_dir_all(path)
    }
    fn remove<'a>(
        &'a self,
        path: &'a Path,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = std::result::Result<(), idevice::IdeviceError>> + Send + 'a>,
    > {
        idevice::services::mobilebackup2::FsBackupDelegate.remove(path)
    }
    fn rename<'a>(
        &'a self,
        from: &'a Path,
        to: &'a Path,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = std::result::Result<(), idevice::IdeviceError>> + Send + 'a>,
    > {
        idevice::services::mobilebackup2::FsBackupDelegate.rename(from, to)
    }
    fn copy<'a>(
        &'a self,
        src: &'a Path,
        dst: &'a Path,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = std::result::Result<(), idevice::IdeviceError>> + Send + 'a>,
    > {
        idevice::services::mobilebackup2::FsBackupDelegate.copy(src, dst)
    }
    fn exists<'a>(
        &'a self,
        path: &'a Path,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + 'a>> {
        idevice::services::mobilebackup2::FsBackupDelegate.exists(path)
    }
    fn is_dir<'a>(
        &'a self,
        path: &'a Path,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + 'a>> {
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
        idevice::services::mobilebackup2::FsBackupDelegate.list_dir(path)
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
        let msg = if p.overall_progress >= 0.0 {
            format!("Backup progress: {:.0}% ({mb:.1} MB)", p.overall_progress.clamp(0.0, 100.0))
        } else {
            format!("Backup transferring... ({mb:.1} MB)")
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
    mut on_progress: F,
) -> Result<ServiceCommandResult>
where
    F: FnMut(String) + Send,
{
    let (dev, provider) = litunes_core::connect_provider(udid).await?;
    let transport_label = match dev.transport {
        litunes_core::TransportKind::Usb => "USB",
        litunes_core::TransportKind::Network => "Wi-Fi",
    };
    on_progress(format!(
        "{transport_label} connection detected — using the built-in pure-Rust mobilebackup2 client"
    ));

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
    let outcome: Result<Option<plist::Dictionary>> = async {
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
        let delegate = ProgressFsBackupDelegate::new(prog_tx);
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
        Ok(reply)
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

    let reply = outcome?;
    if passcode_prompted {
        on_progress("Device passcode accepted, finishing backup...".into());
    }
    check_mb2_reply(reply, "backup")?;
    verify_backup_status_plist(backup_dir, &dev.udid)?;
    on_progress("Backup completed.".into());

    Ok(ServiceCommandResult {
        report: None,
        command: "backup".into(),
        ok: true,
        output: format!(
            "Backup completed for {} at {}",
            dev.udid,
            backup_dir.join(&dev.udid).display()
        ),
    })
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

/// Update or clean-restore iOS using a local `.ipsw` file via `idevicerestore`.
pub async fn run_idevicerestore_streaming<F>(
    udid: Option<&str>,
    ipsw_path: &Path,
    erase: bool,
    on_progress: F,
) -> Result<ServiceCommandResult>
where
    F: FnMut(String) + Send,
{
    ensure!(
        ipsw_path.is_file(),
        "IPSW file not found: {}",
        ipsw_path.display()
    );
    let mut args = Vec::new();
    if let Some(u) = udid {
        args.push("--udid".into());
        args.push(u.into());
    }
    if erase {
        args.push("--erase".into());
    }
    args.push("--no-input".into());
    args.push(ipsw_path.display().to_string());
    let label = if erase {
        "ipsw-erase-restore"
    } else {
        "ipsw-update"
    };
    run_streaming_cmd("idevicerestore", &args, label, on_progress).await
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
    let dest = download_ipsw_url_cancellable(&chosen.url, output_dir, cancel, |_, _| {}).await?;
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
SUBSYSTEM=="usb", ATTR{idVendor}=="05ac", ATTR{idProduct}=="12a8", MODE="0666", TAG+="uaccess"
SUBSYSTEM=="usb", ATTR{idVendor}=="05ac", ATTR{idProduct}=="1281", MODE="0666", TAG+="uaccess"
SUBSYSTEM=="usb", ATTR{idVendor}=="05ac", ATTR{idProduct}=="1227", MODE="0666", TAG+="uaccess"
SUBSYSTEM=="usb", ATTR{idVendor}=="05ac", ATTR{idProduct}=="1222", MODE="0666", TAG+="uaccess"
SUBSYSTEM=="usb", ATTR{idVendor}=="05ac", MODE="0666", TAG+="uaccess""#;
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
}
