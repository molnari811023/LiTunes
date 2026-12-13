//! 4. iCloud client module (2FA auth, Storage, Find My, OSM Reverse Geocoding & Street Map, Drive, Photos, Contacts/Calendar/Reminders).

pub mod location_map;

pub use location_map::{GeoAddress, MapBuildResult, build_iphone_map, reverse_geocode};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

#[cfg(windows)]
const PYTHON_BIN: &str = "python";
#[cfg(not(windows))]
const PYTHON_BIN: &str = "python3";

/// Smart GPS movement threshold (~22 meters) before refreshing Nominatim / OSM tiles.
const GPS_CACHE_THRESHOLD_DEG: f64 = 0.0002;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IcloudStatus {
    pub signed_in: bool,
    pub apple_id: Option<String>,
    pub requires_2fa: bool,
    pub config_path: String,
    pub session_dir: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct IcloudCommandOutput {
    pub subcommand: String,
    pub output: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct IcloudStorageInfo {
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub available_bytes: u64,
    pub by_media: BTreeMap<String, u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IcloudDevice {
    pub index: usize,
    pub name: String,
    pub model: String,
    pub battery_percent: Option<u8>,
    pub battery_status: Option<String>,
    pub device_status: Option<String>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub accuracy: Option<f64>,
    pub position_type: Option<String>,
    pub address: Option<GeoAddress>,
    pub geocoded_from_cache: bool,
    pub map_path: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IcloudFetchReport {
    pub apple_id: Option<String>,
    pub storage: Option<IcloudStorageInfo>,
    pub devices: Vec<IcloudDevice>,
    pub map_built: Option<MapBuildResult>,
    pub warnings: Vec<String>,
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

fn config_file_path() -> PathBuf {
    home_dir().join(".config/litunes/icloud.json")
}

fn data_base_dir() -> PathBuf {
    #[cfg(windows)]
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local);
    }
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        return PathBuf::from(xdg);
    }
    home_dir().join(".local/share")
}

fn shared_cookie_store_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("PYICLOUD_SESSION_DIR") {
        let pb = PathBuf::from(p);
        if !pb.as_os_str().is_empty() {
            return pb;
        }
    }
    data_base_dir().join("pyicloud")
}

fn tmp_pyicloud_dir() -> PathBuf {
    let user = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "user".to_string());
    std::env::temp_dir().join("pyicloud").join(user)
}

fn icloud_script_path() -> PathBuf {
    if let Some(p) = std::env::var_os("LITUNES_ICLOUD_PY") {
        return PathBuf::from(p);
    }
    if let Some(dir) = std::env::var_os("LITUNES_SCRIPTS_DIR") {
        let candidate = PathBuf::from(dir).join("litunes_icloud.py");
        if candidate.is_file() {
            return candidate;
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        for anc in exe.ancestors() {
            let candidate = anc.join("scripts/litunes_icloud.py");
            if candidate.is_file() {
                return candidate;
            }
            let installed = anc.join("share/litunes/scripts/litunes_icloud.py");
            if installed.is_file() {
                return installed;
            }
        }
    }
    let cwd_candidate = PathBuf::from("scripts/litunes_icloud.py");
    if cwd_candidate.is_file() {
        return cwd_candidate;
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scripts/litunes_icloud.py")
}

#[cfg(unix)]
fn tighten_file_perms_0600(path: &Path) {
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn tighten_file_perms_0600(_path: &Path) {}

fn copy_newer_files(src: &Path, dst: &Path) {
    let Ok(entries) = std::fs::read_dir(src) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let target = dst.join(entry.file_name());
        let should_copy = match (std::fs::metadata(&path), std::fs::metadata(&target)) {
            (Ok(sm), Ok(dm)) => match (sm.modified(), dm.modified()) {
                (Ok(st), Ok(dt)) => st > dt,
                _ => false,
            },
            (Ok(_), Err(_)) => true,
            _ => false,
        };
        if should_copy && std::fs::copy(&path, &target).is_ok() {
            tighten_file_perms_0600(&target);
        } else if target.is_file() {
            tighten_file_perms_0600(&target);
        }
        tighten_file_perms_0600(&path);
    }
}

/// Bidirectionally syncs persistent pyicloud cookies (`~/.local/share/pyicloud`) with `/tmp/pyicloud/$USER` (mode `0700`).
pub fn sync_pyicloud_cookies() {
    let store = shared_cookie_store_dir();
    let tmp = tmp_pyicloud_dir();
    for dir in [&store, &tmp] {
        let _ = std::fs::create_dir_all(dir);
        #[cfg(unix)]
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    copy_newer_files(&store, &tmp);
    copy_newer_files(&tmp, &store);
}

fn read_apple_id_from_accounts_json(dir: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(dir.join("accounts.json")).ok()?;
    let val: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let accounts = val.get("accounts")?.as_object()?;
    for (key, entry) in accounts {
        let uname = entry
            .get("username")
            .and_then(|v| v.as_str())
            .unwrap_or(key.as_str());
        if uname.is_empty() {
            continue;
        }
        let sanitized: String = uname.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
        let has_session = dir.join(format!("{sanitized}.session")).is_file()
            || entry
                .get("session_path")
                .and_then(|v| v.as_str())
                .is_some_and(|p| Path::new(p).is_file());
        if has_session {
            return Some(uname.to_string());
        }
    }
    None
}

/// Check saved iCloud session status without touching network.
pub fn status() -> IcloudStatus {
    sync_pyicloud_cookies();
    let cfg = config_file_path();
    let mut apple_id = None;
    let mut signed_in = false;
    if let Ok(raw) = std::fs::read_to_string(&cfg)
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw)
    {
        apple_id = val
            .get("apple_id")
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned);
        signed_in = apple_id.as_ref().is_some_and(|s| !s.is_empty());
    }
    if !signed_in {
        if let Some(id) = read_apple_id_from_accounts_json(&tmp_pyicloud_dir())
            .or_else(|| read_apple_id_from_accounts_json(&shared_cookie_store_dir()))
        {
            apple_id = Some(id);
            signed_in = true;
        }
    }
    IcloudStatus {
        signed_in,
        apple_id,
        requires_2fa: false,
        config_path: cfg.display().to_string(),
        session_dir: shared_cookie_store_dir().display().to_string(),
    }
}

fn format_icloud_failure(subcommand: &str, stdout: &str, stderr: &str) -> String {
    let detail = if stderr.is_empty() { stdout } else { stderr };
    let lower = detail.to_lowercase();
    if lower.contains("eoferror")
        || lower.contains("eof when reading a line")
        || lower.contains("two-factor")
        || lower.contains("2fa")
        || lower.contains("interactive login")
    {
        format!(
            "iCloud '{subcommand}' requires interactive sign-in / 2FA — run `litunes icloud login` in a terminal ({detail})"
        )
    } else {
        format!("iCloud '{subcommand}' failed: {detail}")
    }
}

/// Run an iCloud subcommand (`storage`, `devices`, `drive-ls`, `photos`, `contacts`, `calendar`, `reminders`, `logout`, etc.).
pub async fn run_subcommand(
    apple_id: Option<&str>,
    subcommand: &str,
    args: &[String],
) -> Result<IcloudCommandOutput> {
    if subcommand == "login" {
        let st = login_interactive(apple_id, None).await?;
        return Ok(IcloudCommandOutput {
            subcommand: "login".to_string(),
            output: serde_json::to_string(&st).unwrap_or_default(),
        });
    }
    sync_pyicloud_cookies();
    let script = icloud_script_path();
    ensure!(
        script.is_file(),
        "iCloud backend script not found at {}",
        script.display()
    );
    let mut cmd = tokio::process::Command::new(PYTHON_BIN);
    cmd.arg(&script);
    let resolved_id = apple_id
        .map(ToOwned::to_owned)
        .or_else(|| status().apple_id);
    if let Some(id) = resolved_id.as_deref() {
        cmd.args(["-a", id]);
    }
    cmd.arg(subcommand).args(args);
    cmd.stdin(std::process::Stdio::null());
    let out = cmd
        .output()
        .await
        .with_context(|| format!("running {}", script.display()))?;
    sync_pyicloud_cookies();

    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    ensure!(
        out.status.success(),
        "{}",
        format_icloud_failure(subcommand, &stdout, &stderr)
    );
    Ok(IcloudCommandOutput {
        subcommand: subcommand.to_string(),
        output: stdout,
    })
}

fn parse_storage_json(raw: &str) -> Option<IcloudStorageInfo> {
    let val: serde_json::Value = serde_json::from_str(raw).ok()?;
    let usage = val.get("storageUsageInfo")?;
    let total_bytes = usage.get("totalStorageInBytes").and_then(|v| v.as_u64()).unwrap_or(0);
    let used_bytes = usage.get("usedStorageInBytes").and_then(|v| v.as_u64()).unwrap_or(0);
    let available_bytes = usage
        .get("availableStorageInBytes")
        .and_then(|v| v.as_u64())
        .unwrap_or_else(|| total_bytes.saturating_sub(used_bytes));

    let mut by_media = BTreeMap::new();
    if let Some(arr) = val.get("storageUsageByMedia").and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(key) = item.get("mediaKey").and_then(|v| v.as_str()) {
                let bytes = item
                    .get("usageInBytes")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                by_media.insert(key.to_string(), bytes);
            }
        }
    }

    Some(IcloudStorageInfo {
        total_bytes,
        used_bytes,
        available_bytes,
        by_media,
    })
}

/// Fetches iCloud storage + Find My devices, enriches coordinates with pure-Rust OSM Nominatim
/// reverse-geocoding (with smart `>= 0.0002` deg cache), and optionally renders a 3x3 OSM PNG map.
pub async fn fetch_icloud(
    apple_id: Option<&str>,
    force: bool,
    map_out: Option<&Path>,
    zoom: u8,
    prev_cache_json: Option<&Path>,
) -> Result<IcloudFetchReport> {
    let mut warnings = Vec::new();
    let prev_report: Option<IcloudFetchReport> = prev_cache_json
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|raw| serde_json::from_str(&raw).ok());

    let storage = match run_subcommand(apple_id, "storage", &["--json".to_string()]).await {
        Ok(out) => parse_storage_json(&out.output),
        Err(e) => {
            warnings.push(format!("Storage query failed: {e}"));
            None
        }
    };

    let dev_out = run_subcommand(apple_id, "devices", &["--json".to_string()]).await?;
    let raw_devs: Vec<serde_json::Value> = serde_json::from_str(&dev_out.output)
        .context("Failed to parse Find My devices JSON")?;

    let mut devices = Vec::with_capacity(raw_devs.len());
    let mut map_built: Option<MapBuildResult> = None;

    for (index, item) in raw_devs.into_iter().enumerate() {
        let name = item
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown")
            .to_string();
        let model = item
            .get("deviceDisplayName")
            .or_else(|| item.get("deviceModel"))
            .and_then(|v| v.as_str())
            .unwrap_or("Apple Device")
            .to_string();

        let battery_status = item
            .get("batteryStatus")
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned);
        let battery_percent = item
            .get("batteryLevel")
            .and_then(|v| v.as_f64())
            .filter(|&b| {
                b >= 0.0
                    && !(b <= 0.0 && battery_status.as_deref() == Some("Unknown"))
            })
            .map(|b| (b * 100.0).round().clamp(0.0, 100.0) as u8);
        let device_status = item
            .get("deviceStatus")
            .and_then(|v| v.as_str().map(ToOwned::to_owned).or_else(|| v.as_i64().map(|n| n.to_string())));

        let loc = item.get("location");
        let latitude = loc.and_then(|l| l.get("latitude")).and_then(|v| v.as_f64());
        let longitude = loc.and_then(|l| l.get("longitude")).and_then(|v| v.as_f64());
        let accuracy = loc
            .and_then(|l| l.get("horizontalAccuracy"))
            .and_then(|v| v.as_f64());
        let position_type = loc
            .and_then(|l| l.get("positionType"))
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned);

        let mut address = None;
        let mut geocoded_from_cache = false;
        let mut dev_map_path = None;

        if let (Some(lat), Some(lon)) = (latitude, longitude) {
            let cached_prev = prev_report.as_ref().and_then(|prev| {
                prev.devices.iter().find(|d| d.name == name).and_then(|d| {
                    match (d.latitude, d.longitude, &d.address) {
                        (Some(plat), Some(plon), Some(addr))
                            if !force
                                && (lat - plat).abs() < GPS_CACHE_THRESHOLD_DEG
                                && (lon - plon).abs() < GPS_CACHE_THRESHOLD_DEG =>
                        {
                            Some(addr.clone())
                        }
                        _ => None,
                    }
                })
            });

            if let Some(addr) = cached_prev {
                address = Some(addr);
                geocoded_from_cache = true;
            } else {
                match reverse_geocode(lat, lon).await {
                    Ok(addr) => address = Some(addr),
                    Err(e) => warnings.push(format!("Reverse geocode failed for {name}: {e}")),
                }
            }

            if map_built.is_none()
                && let Some(out_png) = map_out
            {
                let need_map = force || !out_png.exists() || !geocoded_from_cache;
                if need_map {
                    match build_iphone_map(lat, lon, zoom, out_png).await {
                        Ok(res) => {
                            dev_map_path = Some(res.output_path.clone());
                            map_built = Some(res);
                        }
                        Err(e) => warnings.push(format!("Map build failed for {name}: {e}")),
                    }
                } else {
                    dev_map_path = Some(out_png.display().to_string());
                }
            }
        }

        devices.push(IcloudDevice {
            index,
            name,
            model,
            battery_percent,
            battery_status,
            device_status,
            latitude,
            longitude,
            accuracy,
            position_type,
            address,
            geocoded_from_cache,
            map_path: dev_map_path,
        });
    }

    let st = status();
    Ok(IcloudFetchReport {
        apple_id: apple_id.map(ToOwned::to_owned).or(st.apple_id),
        storage,
        devices,
        map_built,
        warnings,
    })
}

/// Interactive iCloud sign-in (with 2FA prompt on terminal).
pub async fn login_interactive(apple_id: Option<&str>, save_session: Option<bool>) -> Result<IcloudStatus> {
    sync_pyicloud_cookies();
    let script = icloud_script_path();
    ensure!(
        script.is_file(),
        "iCloud backend script not found at {}",
        script.display()
    );
    let mut cmd = tokio::process::Command::new(PYTHON_BIN);
    cmd.arg(&script);
    let resolved_id = apple_id
        .map(ToOwned::to_owned)
        .or_else(|| status().apple_id);
    if let Some(id) = resolved_id.as_deref() {
        cmd.args(["-a", id]);
    }
    cmd.arg("login");
    match save_session {
        Some(true) => {
            cmd.arg("--save");
        }
        Some(false) => {
            cmd.arg("--no-save");
        }
        None => {}
    }
    let st = cmd
        .status()
        .await
        .with_context(|| format!("running interactive login via {}", script.display()))?;
    sync_pyicloud_cookies();
    if st.code() == Some(130) {
        anyhow::bail!("iCloud login cancelled");
    }
    ensure!(st.success(), "iCloud login failed");
    Ok(status())
}

/// Query typed iCloud storage breakdown (`IcloudStorageInfo`).
pub async fn storage_info(apple_id: Option<&str>) -> Result<IcloudStorageInfo> {
    let out = run_subcommand(apple_id, "storage", &["--json".to_string()]).await?;
    parse_storage_json(&out.output).context("Failed to parse iCloud storage JSON response")
}

/// Plays a Find My sound on the given device index (requires `--yes`).
pub async fn play_findmy_sound(
    apple_id: Option<&str>,
    device_index: usize,
    yes: bool,
) -> Result<IcloudCommandOutput> {
    ensure!(yes, "Refusing to play Find My sound without --yes");
    run_subcommand(
        apple_id,
        "sound",
        &[
            "--index".to_string(),
            device_index.to_string(),
            "--yes".to_string(),
        ],
    )
    .await
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DriveEntry {
    pub name: String,
    pub kind: String,
    pub size: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DriveListing {
    pub path: String,
    pub entries: Vec<DriveEntry>,
}

/// List an iCloud Drive directory as structured entries.
pub async fn drive_list(apple_id: Option<&str>, path: &str) -> Result<DriveListing> {
    let clean = if path.trim().is_empty() { "/" } else { path };
    let out = run_subcommand(
        apple_id,
        "drive-ls",
        &[clean.to_string(), "--json".to_string()],
    )
    .await?;
    serde_json::from_str(&out.output).context("Failed to parse iCloud Drive listing JSON")
}

/// Download a file from iCloud Drive to a local destination path.
pub async fn drive_download(
    apple_id: Option<&str>,
    remote_path: &str,
    local_path: &Path,
) -> Result<PathBuf> {
    if let Some(parent) = local_path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    let _ = run_subcommand(
        apple_id,
        "drive-pull",
        &[remote_path.to_string(), local_path.display().to_string()],
    )
    .await?;
    Ok(local_path.to_path_buf())
}

/// Move an iCloud Drive file or folder to Trash (requires `--yes`).
pub async fn drive_delete(
    apple_id: Option<&str>,
    remote_path: &str,
    yes: bool,
) -> Result<String> {
    anyhow::ensure!(yes, "Refusing to delete iCloud Drive item without --yes");
    let out = run_subcommand(
        apple_id,
        "drive-delete",
        &[remote_path.to_string(), "--yes".to_string()],
    )
    .await?;
    Ok(out.output)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IcloudPhotoEntry {
    pub id: String,
    pub filename: String,
    pub size: u64,
    pub created: String,
    pub item_type: String,
}

/// List recent iCloud Photos as structured entries.
pub async fn photos_list(apple_id: Option<&str>, limit: usize) -> Result<Vec<IcloudPhotoEntry>> {
    let out = run_subcommand(
        apple_id,
        "photos",
        &[
            "--limit".to_string(),
            limit.to_string(),
            "--json".to_string(),
        ],
    )
    .await?;
    serde_json::from_str(&out.output).context("Failed to parse iCloud Photos JSON")
}

/// Download a single iCloud Photo by ID to a local destination path.
pub async fn photo_download(
    apple_id: Option<&str>,
    photo_id: &str,
    local_path: &Path,
) -> Result<PathBuf> {
    if let Some(parent) = local_path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    let _ = run_subcommand(
        apple_id,
        "photo-pull",
        &[
            "--id".to_string(),
            photo_id.to_string(),
            local_path.display().to_string(),
        ],
    )
    .await?;
    Ok(local_path.to_path_buf())
}

/// Move an iCloud Photo to Recently Deleted (requires `--yes`).
pub async fn photo_delete(
    apple_id: Option<&str>,
    photo_id: &str,
    yes: bool,
) -> Result<String> {
    anyhow::ensure!(yes, "Refusing to delete iCloud photo without --yes");
    let out = run_subcommand(
        apple_id,
        "photo-delete",
        &[
            "--id".to_string(),
            photo_id.to_string(),
            "--yes".to_string(),
        ],
    )
    .await?;
    Ok(out.output)
}

/// Upload one or more local files/folders recursively into an iCloud Drive directory.
pub async fn drive_push_paths(
    apple_id: Option<&str>,
    paths: &[PathBuf],
    remote_dir: &str,
) -> Result<String> {
    anyhow::ensure!(!paths.is_empty(), "No local paths selected for upload");
    let mut args = vec!["--dir".to_string(), remote_dir.to_string()];
    for p in paths {
        args.push(p.display().to_string());
    }
    let out = run_subcommand(apple_id, "drive-push", &args).await?;
    Ok(out.output)
}

/// Upload one or more local photos/videos (or folders) into iCloud Photos.
pub async fn photos_push_paths(apple_id: Option<&str>, paths: &[PathBuf]) -> Result<String> {
    anyhow::ensure!(!paths.is_empty(), "No local paths selected for upload");
    let args: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
    let out = run_subcommand(apple_id, "photos-push", &args).await?;
    Ok(out.output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_icloud_failure_hints_interactive_login_on_eof_or_2fa() {
        let msg = format_icloud_failure("devices", "", "EOFError: EOF when reading a line");
        assert!(msg.contains("litunes icloud login"), "unexpected: {msg}");
        let msg2 = format_icloud_failure("storage", "", "network timeout");
        assert!(msg2.contains("iCloud 'storage' failed: network timeout"));
    }

    #[cfg(unix)]
    #[test]
    fn copy_newer_files_sets_0600_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("litunes_icloud_perm_{}", std::process::id()));
        let src = base.join("src");
        let dst = base.join("dst");
        std::fs::create_dir_all(&src).expect("create src");
        std::fs::create_dir_all(&dst).expect("create dst");
        let f = src.join("demo.cookiejar");
        std::fs::write(&f, b"secret-cookie").expect("write cookie");
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).expect("chmod 644");

        copy_newer_files(&src, &dst);

        let copied = dst.join("demo.cookiejar");
        let mode_dst = std::fs::metadata(&copied)
            .expect("stat dst")
            .permissions()
            .mode()
            & 0o777;
        let mode_src = std::fs::metadata(&f)
            .expect("stat src")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode_dst, 0o600);
        assert_eq!(mode_src, 0o600);
        let _ = std::fs::remove_dir_all(&base);
    }
}
