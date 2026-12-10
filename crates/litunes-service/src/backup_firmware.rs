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
}

fn litunes_py(name: &str) -> PathBuf {
    if let Some(dir) = std::env::var_os("LITUNES_SCRIPTS_DIR") {
        let candidate = PathBuf::from(dir).join(name);
        if candidate.is_file() {
            return candidate;
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        for anc in exe.ancestors() {
            let candidate = anc.join("scripts").join(name);
            if candidate.is_file() {
                return candidate;
            }
            let installed = anc.join("share/litunes/scripts").join(name);
            if installed.is_file() {
                return installed;
            }
        }
    }
    let cwd_candidate = PathBuf::from("scripts").join(name);
    if cwd_candidate.is_file() {
        return cwd_candidate;
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts")
        .join(name)
}

async fn run_cmd(program: &str, args: &[String], label: &str) -> Result<ServiceCommandResult> {
    let out = tokio::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .with_context(|| format!("running {program} ({label})"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    ensure!(
        out.status.success(),
        "{label} failed ({}): {}",
        out.status,
        if stderr.is_empty() { &stdout } else { &stderr }
    );
    Ok(ServiceCommandResult {
        command: label.to_string(),
        ok: true,
        output: if stdout.is_empty() { stderr } else { stdout },
    })
}

async fn run_python_script(script_name: &str, args: &[String], label: &str) -> Result<ServiceCommandResult> {
    let script = litunes_py(script_name);
    ensure!(script.is_file(), "script not found: {}", script.display());
    let mut full = Vec::with_capacity(args.len() + 1);
    full.push(script.display().to_string());
    full.extend(args.iter().cloned());
    #[cfg(windows)]
    let py = "python";
    #[cfg(not(windows))]
    let py = "python3";
    run_cmd(py, &full, label).await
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
        file.write_all(&chunk)
            .await
            .context("writing IPSW chunk")?;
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
        .with_context(|| format!("renaming {} -> {}", part_path.display(), final_path.display()))?;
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

pub async fn run_backup(udid: Option<&str>, backup_dir: &Path, full: bool) -> Result<ServiceCommandResult> {
    run_backup_streaming(udid, backup_dir, full, |_| {}).await
}

async fn run_streaming_cmd<F>(
    program: &str,
    args: &[String],
    label: &str,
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

    while let Some(line) = rx.recv().await {
        on_progress(line);
    }

    let status = child
        .wait()
        .await
        .with_context(|| format!("waiting for {program}"))?;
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

/// Run an incremental or full backup into `backup_dir` using pure-Rust `mobilebackup2`.
pub async fn run_backup_streaming<F>(
    udid: Option<&str>,
    backup_dir: &Path,
    full: bool,
    mut on_progress: F,
) -> Result<ServiceCommandResult>
where
    F: FnMut(String) + Send,
{
    use idevice::{
        IdeviceService,
        services::mobilebackup2::{FsBackupDelegate, MobileBackup2Client},
    };

    std::fs::create_dir_all(backup_dir)?;
    on_progress("Connecting to com.apple.mobilebackup2...".into());
    let (dev, provider) = litunes_core::connect_provider(udid).await?;
    let mut mb2 = MobileBackup2Client::connect(&*provider)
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
        "Starting {} backup for {} -> {}",
        if full { "full" } else { "incremental" },
        dev.udid,
        backup_dir.display()
    ));
    let reply = mb2
        .backup_from_path(backup_dir, Some(&dev.udid), options, &FsBackupDelegate)
        .await
        .context("running mobilebackup2 backup")?;
    check_mb2_reply(reply, "backup")?;
    on_progress("Backup completed.".into());

    Ok(ServiceCommandResult {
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
    use idevice::{
        IdeviceService,
        services::mobilebackup2::{FsBackupDelegate, MobileBackup2Client, RestoreOptions},
    };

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
    let (_dev, provider) = litunes_core::connect_provider(udid).await?;
    let mut mb2 = MobileBackup2Client::connect(&*provider)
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
    let label = if erase { "ipsw-erase-restore" } else { "ipsw-update" };
    run_streaming_cmd("idevicerestore", &args, label, on_progress).await
}

/// Factory reset (Erase All Content & Settings) over `com.apple.mobilebackup2` (`confirm_erase` must be true).
pub async fn erase_device_factory_reset(
    udid: Option<&str>,
    confirm_erase: bool,
) -> Result<ServiceCommandResult> {
    ensure!(confirm_erase, "Refusing to erase device without explicit confirmation");
    use idevice::{
        IdeviceService,
        services::mobilebackup2::{FsBackupDelegate, MobileBackup2Client},
    };
    let (_dev, provider) = litunes_core::connect_provider(udid).await?;
    let mut mb2 = MobileBackup2Client::connect(&*provider)
        .await
        .context("connecting com.apple.mobilebackup2")?;
    let tmp = std::env::temp_dir().join("litunes_erase_tmp");
    std::fs::create_dir_all(&tmp)?;
    let delegate = FsBackupDelegate;
    mb2.erase_device_from_path(&tmp, &delegate)
        .await
        .context("sending EraseDevice over mobilebackup2")?;
    Ok(ServiceCommandResult {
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
    let mut args = vec![
        "extract".into(),
        backup_dir.display().to_string(),
        output_dir.display().to_string(),
    ];
    if let Some(c) = category {
        args.push("-c".into());
        args.push(c.into());
    }
    if let Some(p) = password {
        args.push("-p".into());
        args.push(p.into());
    }
    run_python_script("litunes_backup.py", &args, "backup-extract").await
}

pub async fn export_backup_data(
    kind: &str,
    extracted_dir: &Path,
    output_dir: &Path,
) -> Result<ServiceCommandResult> {
    let args = vec![
        kind.to_string(),
        extracted_dir.display().to_string(),
        output_dir.display().to_string(),
    ];
    run_python_script("litunes_backup_export.py", &args, "backup-export").await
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
            command: "firmware-status".into(),
            ok: true,
            output,
        });
    }
    run_python_script("litunes_firmware.py", &["status".into()], "firmware-status").await
}

pub async fn firmware_download(version: &str, output_dir: &Path) -> Result<ServiceCommandResult> {
    let mut args = vec![
        "download".into(),
        version.to_string(),
        output_dir.display().to_string(),
    ];
    if let Ok(summary) = litunes_core::read_device_summary(None).await
        && !summary.product_type.is_empty()
    {
        args.push("--product".into());
        args.push(summary.product_type);
    }
    run_python_script("litunes_firmware.py", &args, "firmware-download").await
}

pub async fn firmware_apply(ipsw: &Path, restore_erase: bool) -> Result<ServiceCommandResult> {
    let sub = if restore_erase { "restore" } else { "update" };
    let args = vec![
        sub.into(),
        ipsw.display().to_string(),
        "--yes".into(),
    ];
    run_python_script("litunes_firmware.py", &args, sub).await
}

pub async fn list_profiles(udid: Option<&str>) -> Result<ServiceCommandResult> {
    use idevice::{IdeviceService, services::misagent::MisagentClient};

    let (_dev, provider) = litunes_core::connect_provider(udid).await?;
    let mut mis = MisagentClient::connect(&*provider)
        .await
        .context("connecting com.apple.misagent")?;
    let profiles = mis.copy_all().await.context("copying provisioning profiles")?;
    let mut lines = vec![format!("Found {} provisioning profile(s)", profiles.len())];
    for (idx, raw) in profiles.iter().enumerate() {
        let text = String::from_utf8_lossy(raw);
        let name = extract_plist_string(&text, "Name").unwrap_or_else(|| format!("Profile #{}", idx + 1));
        let uuid = extract_plist_string(&text, "UUID").unwrap_or_default();
        lines.push(format!("  - {name} ({uuid}, {} B)", raw.len()));
    }
    Ok(ServiceCommandResult {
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
        command: "screenshot".into(),
        ok: true,
        output: format!("Screenshot saved to {} ({} B)", output.display(), bytes.len()),
    })
}

pub async fn dev_set_location(udid: Option<&str>, lat: f64, lon: f64) -> Result<ServiceCommandResult> {
    let mut args = Vec::new();
    if let Some(u) = udid {
        args.push("-u".into());
        args.push(u.into());
    }
    args.push("--".into());
    args.push(lat.to_string());
    args.push(lon.to_string());
    run_cmd("idevicesetlocation", &args, "set-location").await
}

/// Pair or unpair the device with this host via `idevicepair`.
pub async fn pair_device(udid: Option<&str>, unpair: bool, yes: bool) -> Result<ServiceCommandResult> {
    if unpair {
        anyhow::ensure!(yes, "Refusing to unpair device without --yes");
    }
    let sub = if unpair { "unpair" } else { "pair" };
    let mut args = Vec::new();
    if let Some(u) = udid {
        args.push("-u".into());
        args.push(u.into());
    }
    args.push(sub.into());
    run_cmd("idevicepair", &args, sub).await
}

/// Enable or disable iOS backup encryption using pure-Rust `mobilebackup2`.
pub async fn backup_encryption(
    udid: Option<&str>,
    enable: bool,
    password: &str,
    backup_dir: Option<&Path>,
    yes: bool,
) -> Result<ServiceCommandResult> {
    use idevice::{
        IdeviceService,
        services::mobilebackup2::{FsBackupDelegate, MobileBackup2Client},
    };

    anyhow::ensure!(
        yes,
        "Refusing to change backup encryption state without --yes"
    );
    anyhow::ensure!(
        !password.is_empty(),
        "Backup encryption password cannot be empty"
    );

    let (_dev, provider) = litunes_core::connect_provider(udid).await?;
    let mut mb2 = MobileBackup2Client::connect(&*provider)
        .await
        .context("connecting com.apple.mobilebackup2")?;
    let root = backup_dir
        .map(Path::to_path_buf)
        .unwrap_or_else(|| std::env::temp_dir().join("litunes_mb2_enc"));
    std::fs::create_dir_all(&root)?;

    let (old_pw, new_pw) = if enable {
        (None, Some(password))
    } else {
        (Some(password), None)
    };
    mb2.change_password_from_path(&root, old_pw, new_pw, &FsBackupDelegate)
        .await
        .context("changing backup encryption via mobilebackup2")?;

    Ok(ServiceCommandResult {
        command: "backup-encryption".into(),
        ok: true,
        output: format!(
            "Backup encryption turned {}",
            if enable { "ON" } else { "OFF" }
        ),
    })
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

/// Lists Wi-Fi (Network) paired Apple devices via usbmuxd.
pub async fn discover_network_devices() -> Result<Vec<litunes_core::DiscoveredDevice>> {
    let devs = litunes_core::list_devices().await?;
    Ok(devs
        .into_iter()
        .filter(|d| d.transport == litunes_core::TransportKind::Network)
        .collect())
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
        assert_eq!(leftover, 0, "expected .part file to be cleaned up on cancel");
    }
}
