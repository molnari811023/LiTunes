//! Native Rust iCloud client module powered by `icloud-rs`
//! (SRP-6a + HSA2 WebSocket push 2FA, Storage, Find My + OSM Reverse Geocoding & Street Map,
//! Drive, Photos, Contacts, Calendar, Reminders, Notes, Mail, Hide My Email, Invites, Doctor).

pub mod location_map;

pub use icloud_rs;
pub use location_map::{GeoAddress, MapBuildResult, build_iphone_map, reverse_geocode};

use anyhow::{Context, Result, anyhow, bail, ensure};
use icloud_rs::auth::LoginOutcome;
use icloud_rs::{ClientConfig, IcloudClient};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{self, Write};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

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

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IcloudPhotoEntry {
    pub id: String,
    pub filename: String,
    pub size: u64,
    pub created: String,
    pub item_type: String,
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

/// Persistent session directory shared with the standalone `icloud-rs` CLI (never uses `/tmp`).
pub fn session_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("ICLOUD_SESSION_DIR") {
        let pb = PathBuf::from(p);
        if !pb.as_os_str().is_empty() {
            return pb;
        }
    }
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        return PathBuf::from(xdg).join("icloud-rs").join("sessions");
    }
    home_dir().join(".local/share/icloud-rs/sessions")
}

fn save_apple_id_config(apple_id: &str) {
    let cfg = config_file_path();
    let Some(parent) = cfg.parent() else {
        return;
    };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    #[cfg(unix)]
    let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));

    // Refuse to follow an existing symlink target.
    if let Ok(meta) = std::fs::symlink_metadata(&cfg)
        && meta.file_type().is_symlink()
    {
        eprintln!(
            "Warning: refusing to overwrite symlinked iCloud config at {}",
            cfg.display()
        );
        return;
    }

    let body = serde_json::json!({ "apple_id": apple_id });
    let Ok(raw) = serde_json::to_string_pretty(&body) else {
        return;
    };
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = parent.join(format!(".icloud.json.{}.{nonce}.tmp", std::process::id()));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    if let Ok(mut f) = opts.open(&tmp) {
        let ok = (|| -> io::Result<()> {
            #[cfg(unix)]
            f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            f.write_all(raw.as_bytes())?;
            f.sync_all()?;
            Ok(())
        })()
        .is_ok();
        drop(f);
        if ok {
            if std::fs::rename(&tmp, &cfg).is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
        } else {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

fn read_configured_apple_id() -> Option<String> {
    if let Ok(env_id) = std::env::var("ICLOUD_APPLE_ID")
        && !env_id.trim().is_empty()
    {
        return Some(env_id.trim().to_string());
    }
    let raw = std::fs::read_to_string(config_file_path()).ok()?;
    let val: serde_json::Value = serde_json::from_str(&raw).ok()?;
    val.get("apple_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn has_saved_session_file(dir: &Path, apple_id: &str) -> bool {
    let stem = icloud_rs::session::sanitize_apple_id(apple_id);
    if !stem.is_empty()
        && (dir.join(format!("{stem}.session.json")).is_file()
            || dir.join(format!("{stem}.cookies.json")).is_file())
    {
        return true;
    }
    false
}

fn discover_any_session_file(dir: &Path) -> bool {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return false;
    };
    rd.flatten()
        .any(|e| e.file_name().to_string_lossy().ends_with(".session.json"))
}

/// Legacy no-op kept for API compatibility (`icloud-rs` stores sessions natively with `0600` perms, no `/tmp`).
pub fn sync_pyicloud_cookies() {}

/// Resolve Apple ID from explicit arg -> `ICLOUD_APPLE_ID` -> `~/.config/litunes/icloud.json`.
pub fn resolve_apple_id(apple_id: Option<&str>) -> Result<String> {
    if let Some(id) = apple_id.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(id.to_string());
    }
    read_configured_apple_id().ok_or_else(|| {
        anyhow!(
            "No Apple ID configured — run `litunes icloud login -a you@icloud.com` (or set ICLOUD_APPLE_ID)"
        )
    })
}

/// Construct an `icloud_rs::IcloudClient` configured with the shared persistent session directory.
pub fn open_client(apple_id: Option<&str>) -> Result<IcloudClient> {
    let id = resolve_apple_id(apple_id)?;
    let cfg = ClientConfig {
        apple_id: id,
        session_dir: Some(session_dir()),
        china_mainland: std::env::var("ICLOUD_CHINA")
            .map(|v| matches!(v.as_str(), "1" | "true" | "TRUE" | "yes"))
            .unwrap_or(false),
    };
    IcloudClient::new(cfg).map_err(|e| anyhow!("{e}"))
}

/// Check saved iCloud session status without touching the network.
pub fn status() -> IcloudStatus {
    let cfg = config_file_path();
    let sdir = session_dir();
    let apple_id = read_configured_apple_id();
    let signed_in = match apple_id.as_deref() {
        Some(id) => has_saved_session_file(&sdir, id),
        None => discover_any_session_file(&sdir),
    };
    IcloudStatus {
        signed_in,
        apple_id,
        requires_2fa: false,
        config_path: cfg.display().to_string(),
        session_dir: sdir.display().to_string(),
    }
}

async fn authenticated_client(apple_id: Option<&str>) -> Result<IcloudClient> {
    let mut client = open_client(apple_id)?;
    client.ensure_authenticated().await.map_err(|e| {
        anyhow!(
            "iCloud session not authenticated ({e}) — run `litunes icloud login` in a terminal"
        )
    })?;
    Ok(client)
}

fn prompt_line(prompt: &str) -> Result<String> {
    eprint!("{prompt}");
    io::stderr().flush()?;
    let mut buf = String::new();
    io::stdin().read_line(&mut buf)?;
    Ok(buf.trim().to_string())
}

fn prompt_2fa_code(prompt: &str, allow_sms: bool) -> Result<String> {
    loop {
        let input = prompt_line(prompt)?;
        if input.is_empty() {
            continue;
        }
        if allow_sms && input.eq_ignore_ascii_case("sms") {
            return Ok("sms".to_string());
        }
        if input.len() == 6 && input.chars().all(|c| c.is_ascii_digit()) {
            return Ok(input);
        }
        if allow_sms {
            eprintln!("Please enter the 6-digit code from your Apple device, or type 'sms'.");
        } else {
            eprintln!("Please enter a 6-digit numeric code.");
        }
    }
}

/// Interactive iCloud sign-in (pure-Rust SRP-6a + HSA2 WebSocket push 2FA / SMS fallback).
pub async fn login_interactive(
    apple_id: Option<&str>,
    save_session: Option<bool>,
) -> Result<IcloudStatus> {
    let resolved_id = match apple_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(read_configured_apple_id)
    {
        Some(id) => id,
        None => {
            let entered = prompt_line("Apple ID: ")?;
            ensure!(!entered.is_empty(), "Apple ID cannot be empty");
            entered
        }
    };

    let cfg = ClientConfig {
        apple_id: resolved_id.clone(),
        session_dir: Some(session_dir()),
        china_mainland: std::env::var("ICLOUD_CHINA")
            .map(|v| matches!(v.as_str(), "1" | "true" | "TRUE" | "yes"))
            .unwrap_or(false),
    };
    let mut client = IcloudClient::new(cfg).map_err(|e| anyhow!("{e}"))?;

    let password = rpassword::prompt_password(format!("Password for {resolved_id}: "))
        .context("reading Apple ID password")?;
    ensure!(!password.is_empty(), "Password cannot be empty");

    let save_pw = save_session.unwrap_or(true);
    match client
        .authenticate(Some(&password), true)
        .await
        .map_err(|e| anyhow!("{e}"))?
    {
        LoginOutcome::Authenticated(_) => {
            save_apple_id_config(&resolved_id);
            if save_pw
                && let Err(e) = icloud_rs::session::set_keyring_password(&resolved_id, &password)
            {
                eprintln!("Warning: could not save iCloud password to OS keyring: {e}");
            }
            eprintln!("Signed in to iCloud as {resolved_id}.");
        }
        LoginOutcome::TwoFactorRequired {
            delivery,
            trusted_phones,
            mut bridge,
        } => {
            if bridge.is_some() {
                eprintln!("2FA prompt sent to your trusted Apple device(s) ({delivery}).");
            } else {
                eprintln!("Two-factor authentication required ({delivery}).");
            }

            let can_sms = !trusted_phones.is_empty();
            if can_sms {
                eprintln!("Trusted phone numbers for SMS fallback:");
                for p in &trusted_phones {
                    eprintln!(
                        "  [{}] {}",
                        p.id,
                        p.number_with_dial_code.as_deref().unwrap_or("phone")
                    );
                }
            }

            let prompt = if can_sms {
                "Enter 6-digit 2FA code (or type 'sms' for SMS): "
            } else {
                "Enter 6-digit 2FA code: "
            };
            let input = prompt_2fa_code(prompt, can_sms)?;
            if input.eq_ignore_ascii_case("sms") && can_sms {
                let phone = &trusted_phones[0];
                client
                    .request_sms_2fa(phone)
                    .await
                    .map_err(|e| anyhow!("{e}"))?;
                let code = prompt_2fa_code("Enter 6-digit SMS code: ", false)?;
                client
                    .verify_sms_2fa(phone, &code)
                    .await
                    .map_err(|e| anyhow!("{e}"))?;
            } else if let Some(ref mut br) = bridge {
                client
                    .verify_bridge_2fa(br, &input)
                    .await
                    .map_err(|e| anyhow!("{e}"))?;
            } else {
                client
                    .verify_trusted_device_2fa(&input)
                    .await
                    .map_err(|e| anyhow!("{e}"))?;
            }

            save_apple_id_config(&resolved_id);
            if save_pw
                && let Err(e) = icloud_rs::session::set_keyring_password(&resolved_id, &password)
            {
                eprintln!("Warning: could not save iCloud password to OS keyring: {e}");
            }
            eprintln!(
                "2FA verified and trusted session saved to {}.",
                session_dir().display()
            );
        }
    }

    Ok(status())
}

/// Held state between TUI/GUI iCloud password login and 2FA code submission.
pub struct PendingIcloud2fa {
    apple_id: String,
    password: String,
    client: IcloudClient,
    bridge: Option<icloud_rs::hsa2_bridge::TrustedDeviceBridge>,
    trusted_phones: Vec<icloud_rs::auth::TrustedPhone>,
    sms_phone_idx: Option<usize>,
}

impl std::fmt::Debug for PendingIcloud2fa {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingIcloud2fa")
            .field("apple_id", &self.apple_id)
            .field("trusted_phones_count", &self.trusted_phones.len())
            .finish()
    }
}

#[derive(Debug)]
pub enum TuiIcloudLoginOutcome {
    Authenticated(IcloudStatus),
    TwoFactorRequired {
        delivery: String,
        trusted_phones: Vec<String>,
        pending: PendingIcloud2fa,
    },
}

/// Non-interactive iCloud login step 1 (never reads from stdin; safe for TUI/GUI).
pub async fn tui_login_start(apple_id: &str, password: &str) -> Result<TuiIcloudLoginOutcome> {
    let resolved_id = apple_id.trim().to_string();
    ensure!(!resolved_id.is_empty(), "Apple ID cannot be empty");
    ensure!(!password.is_empty(), "Password cannot be empty");

    let cfg = ClientConfig {
        apple_id: resolved_id.clone(),
        session_dir: Some(session_dir()),
        china_mainland: std::env::var("ICLOUD_CHINA")
            .map(|v| matches!(v.as_str(), "1" | "true" | "TRUE" | "yes"))
            .unwrap_or(false),
    };
    let mut client = IcloudClient::new(cfg).map_err(|e| anyhow!("{e}"))?;

    match client
        .authenticate(Some(password), true)
        .await
        .map_err(|e| anyhow!("{e}"))?
    {
        LoginOutcome::Authenticated(_) => {
            save_apple_id_config(&resolved_id);
            let _ = icloud_rs::session::set_keyring_password(&resolved_id, password);
            Ok(TuiIcloudLoginOutcome::Authenticated(status()))
        }
        LoginOutcome::TwoFactorRequired {
            delivery,
            trusted_phones,
            bridge,
        } => {
            let phone_labels = trusted_phones
                .iter()
                .map(|p| {
                    p.number_with_dial_code
                        .clone()
                        .unwrap_or_else(|| p.id.to_string())
                })
                .collect();
            Ok(TuiIcloudLoginOutcome::TwoFactorRequired {
                delivery,
                trusted_phones: phone_labels,
                pending: PendingIcloud2fa {
                    apple_id: resolved_id,
                    password: password.to_string(),
                    client,
                    bridge,
                    trusted_phones,
                    sms_phone_idx: None,
                },
            })
        }
    }
}

/// Request an SMS 2FA code for a pending TUI iCloud login (1-based index, defaults to 1).
pub async fn tui_login_request_sms(
    mut pending: PendingIcloud2fa,
    one_based_index: usize,
) -> Result<(String, PendingIcloud2fa)> {
    ensure!(
        !pending.trusted_phones.is_empty(),
        "No trusted phone numbers available for SMS 2FA"
    );
    let idx = one_based_index
        .saturating_sub(1)
        .min(pending.trusted_phones.len() - 1);
    let phone = pending.trusted_phones[idx].clone();
    pending
        .client
        .request_sms_2fa(&phone)
        .await
        .map_err(|e| anyhow!("{e}"))?;
    pending.sms_phone_idx = Some(idx);
    let label = phone
        .number_with_dial_code
        .unwrap_or_else(|| phone.id.to_string());
    Ok((label, pending))
}

/// Complete a pending TUI iCloud login with the 6-digit 2FA code.
pub async fn tui_login_verify_2fa(
    mut pending: PendingIcloud2fa,
    code: &str,
) -> Result<IcloudStatus> {
    let trimmed = code.trim();
    ensure!(
        trimmed.len() == 6 && trimmed.chars().all(|c| c.is_ascii_digit()),
        "Please enter a 6-digit numeric 2FA code"
    );
    if let Some(idx) = pending.sms_phone_idx {
        let phone = pending.trusted_phones[idx].clone();
        pending
            .client
            .verify_sms_2fa(&phone, trimmed)
            .await
            .map_err(|e| anyhow!("{e}"))?;
    } else if let Some(ref mut bridge) = pending.bridge {
        pending
            .client
            .verify_bridge_2fa(bridge, trimmed)
            .await
            .map_err(|e| anyhow!("{e}"))?;
    } else {
        pending
            .client
            .verify_trusted_device_2fa(trimmed)
            .await
            .map_err(|e| anyhow!("{e}"))?;
    }
    save_apple_id_config(&pending.apple_id);
    let _ = icloud_rs::session::set_keyring_password(&pending.apple_id, &pending.password);
    Ok(status())
}

/// Sign out of iCloud and clear saved session + OS keyring password.
pub async fn tui_logout() -> Result<String> {
    let Some(apple_id) = read_configured_apple_id() else {
        return Ok("Not signed in to iCloud.".to_string());
    };
    let cfg = ClientConfig::new(&apple_id).with_session_dir(Some(session_dir()));
    let mut client = IcloudClient::new(cfg).map_err(|e| anyhow!("{e}"))?;
    let _ = client.auth_status().await;
    let outcome = client
        .logout(false, false)
        .await
        .map_err(|e| anyhow!("{e}"))?;
    let _ = icloud_rs::session::delete_keyring_password(&apple_id);
    Ok(format!(
        "Signed out of iCloud ({apple_id}, remote_confirmed={}).",
        outcome.remote_confirmed
    ))
}

/// Query typed iCloud storage breakdown (`IcloudStorageInfo`).
pub async fn storage_info(apple_id: Option<&str>) -> Result<IcloudStorageInfo> {
    let client = authenticated_client(apple_id).await?;
    let info = client
        .account()
        .map_err(|e| anyhow!("{e}"))?
        .storage_usage()
        .await
        .map_err(|e| anyhow!("{e}"))?;
    let mut by_media = BTreeMap::new();
    for m in info.media_breakdown {
        by_media.insert(m.key, m.bytes);
    }
    Ok(IcloudStorageInfo {
        total_bytes: info.total_bytes,
        used_bytes: info.used_bytes,
        available_bytes: info.available_bytes,
        by_media,
    })
}

/// Fetches iCloud storage + Find My devices (with auto-poll), enriches coordinates with pure-Rust
/// OSM Nominatim reverse-geocoding (with smart `>= 0.0002` deg cache), and optionally renders a 3x3 OSM PNG map.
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

    let client = authenticated_client(apple_id).await?;

    let storage = match client.account().map_err(|e| anyhow!("{e}")) {
        Ok(svc) => match svc.storage_usage().await {
            Ok(info) => {
                let mut by_media = BTreeMap::new();
                for m in info.media_breakdown {
                    by_media.insert(m.key, m.bytes);
                }
                Some(IcloudStorageInfo {
                    total_bytes: info.total_bytes,
                    used_bytes: info.used_bytes,
                    available_bytes: info.available_bytes,
                    by_media,
                })
            }
            Err(e) => {
                warnings.push(format!("Storage query failed: {e}"));
                None
            }
        },
        Err(e) => {
            warnings.push(format!("Storage service unavailable: {e}"));
            None
        }
    };

    let raw_devs = client
        .devices()
        .map_err(|e| anyhow!("{e}"))?
        .list(true, true)
        .await
        .map_err(|e| anyhow!("{e}"))?;

    let mut devices = Vec::with_capacity(raw_devs.len());
    let mut map_built: Option<MapBuildResult> = None;

    for (index, dev) in raw_devs.into_iter().enumerate() {
        let battery_status = dev.battery_status.clone();
        let battery_percent = dev
            .battery_level
            .filter(|&b| {
                b >= 0.0 && !(b <= 0.0 && battery_status.as_deref() == Some("Unknown"))
            })
            .map(|b| (b * 100.0).round().clamp(0.0, 100.0) as u8);

        let (latitude, longitude, accuracy, position_type) = match dev.location {
            Some(loc) => (
                Some(loc.latitude),
                Some(loc.longitude),
                loc.horizontal_accuracy,
                loc.position_type,
            ),
            None => (None, None, None, None),
        };

        let mut address = None;
        let mut geocoded_from_cache = false;
        let mut dev_map_path = None;

        if let (Some(lat), Some(lon)) = (latitude, longitude) {
            let cached_prev = prev_report.as_ref().and_then(|prev| {
                prev.devices.iter().find(|d| d.name == dev.name).and_then(|d| {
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
                    Err(e) => warnings.push(format!("Reverse geocode failed for {}: {e}", dev.name)),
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
                        Err(e) => {
                            warnings.push(format!("Map build failed for {}: {e}", dev.name))
                        }
                    }
                } else {
                    dev_map_path = Some(out_png.display().to_string());
                }
            }
        }

        devices.push(IcloudDevice {
            index,
            name: dev.name,
            model: dev.model_display_name,
            battery_percent,
            battery_status,
            device_status: Some(dev.device_status),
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

/// Plays a Find My sound on the given device index (requires `--yes`).
pub async fn play_findmy_sound(
    apple_id: Option<&str>,
    device_index: usize,
    yes: bool,
) -> Result<IcloudCommandOutput> {
    ensure!(yes, "Refusing to play Find My sound without --yes");
    let client = authenticated_client(apple_id).await?;
    let svc = client.devices().map_err(|e| anyhow!("{e}"))?;
    let devs = svc.list(true, false).await.map_err(|e| anyhow!("{e}"))?;
    let target = devs
        .get(device_index)
        .ok_or_else(|| anyhow!("Find My device index {device_index} out of range (found {})", devs.len()))?;
    svc.play_sound(&target.id, "Find My iPhone Alert")
        .await
        .map_err(|e| anyhow!("{e}"))?;
    Ok(IcloudCommandOutput {
        subcommand: "sound".to_string(),
        output: format!("Played Find My alert sound on {} ({}).", target.name, target.model_display_name),
    })
}

/// List an iCloud Drive directory as structured entries.
pub async fn drive_list(apple_id: Option<&str>, path: &str) -> Result<DriveListing> {
    let clean = if path.trim().is_empty() { "/" } else { path };
    let client = authenticated_client(apple_id).await?;
    let items = client
        .drive()
        .map_err(|e| anyhow!("{e}"))?
        .list(clean)
        .await
        .map_err(|e| anyhow!("{e}"))?;
    let entries = items
        .into_iter()
        .map(|it| DriveEntry {
            name: it.name,
            kind: if it.item_type.eq_ignore_ascii_case("FOLDER")
                || it.item_type.eq_ignore_ascii_case("APP_LIBRARY")
            {
                "folder".to_string()
            } else {
                "file".to_string()
            },
            size: it.size,
        })
        .collect();
    Ok(DriveListing {
        path: clean.to_string(),
        entries,
    })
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
    let client = authenticated_client(apple_id).await?;
    client
        .drive()
        .map_err(|e| anyhow!("{e}"))?
        .download(remote_path, local_path)
        .await
        .map_err(|e| anyhow!("{e}"))?;
    Ok(local_path.to_path_buf())
}

/// Move an iCloud Drive file or folder to Trash (requires `--yes`).
pub async fn drive_delete(
    apple_id: Option<&str>,
    remote_path: &str,
    yes: bool,
) -> Result<String> {
    ensure!(yes, "Refusing to delete iCloud Drive item without --yes");
    let client = authenticated_client(apple_id).await?;
    client
        .drive()
        .map_err(|e| anyhow!("{e}"))?
        .delete(remote_path)
        .await
        .map_err(|e| anyhow!("{e}"))?;
    Ok(format!("Moved {remote_path} to iCloud Drive Trash."))
}

/// Upload one or more local files/folders recursively into an iCloud Drive directory.
pub async fn drive_push_paths(
    apple_id: Option<&str>,
    paths: &[PathBuf],
    remote_dir: &str,
) -> Result<String> {
    ensure!(!paths.is_empty(), "No local paths selected for upload");
    let client = authenticated_client(apple_id).await?;
    let svc = client.drive().map_err(|e| anyhow!("{e}"))?;
    let base_remote = if remote_dir.trim().is_empty() {
        "/".to_string()
    } else {
        remote_dir.trim_end_matches('/').to_string()
    };
    let mut uploaded = 0usize;
    let mut stack: Vec<(PathBuf, String)> = paths
        .iter()
        .map(|p| (p.clone(), if base_remote.is_empty() { "/".to_string() } else { base_remote.clone() }))
        .collect();

    while let Some((local, target_dir)) = stack.pop() {
        if local.is_dir() {
            let name = local
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("folder");
            let _ = svc.mkdir(&target_dir, name).await;
            let child_remote = if target_dir == "/" {
                format!("/{name}")
            } else {
                format!("{target_dir}/{name}")
            };
            if let Ok(rd) = std::fs::read_dir(&local) {
                for ent in rd.flatten() {
                    stack.push((ent.path(), child_remote.clone()));
                }
            }
        } else if local.is_file() {
            svc.upload(&local, &target_dir)
                .await
                .map_err(|e| anyhow!("uploading {}: {e}", local.display()))?;
            uploaded += 1;
        }
    }
    Ok(format!("Uploaded {uploaded} file(s) to iCloud Drive {remote_dir}."))
}

/// List recent iCloud Photos as structured entries.
pub async fn photos_list(apple_id: Option<&str>, limit: usize) -> Result<Vec<IcloudPhotoEntry>> {
    let client = authenticated_client(apple_id).await?;
    let assets = client
        .photos()
        .map_err(|e| anyhow!("{e}"))?
        .list(limit)
        .await
        .map_err(|e| anyhow!("{e}"))?;
    Ok(assets
        .into_iter()
        .map(|a| {
            let ext = Path::new(&a.filename)
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            let item_type = if matches!(ext.as_str(), "mov" | "mp4" | "m4v") {
                "video".to_string()
            } else {
                "image".to_string()
            };
            IcloudPhotoEntry {
                id: a.id,
                filename: a.filename,
                size: a.size.unwrap_or(0),
                created: a
                    .asset_date_ms
                    .map(|ms| {
                        chrono::DateTime::from_timestamp_millis(ms)
                            .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string())
                            .unwrap_or_else(|| ms.to_string())
                    })
                    .unwrap_or_default(),
                item_type,
            }
        })
        .collect())
}

/// Download a single iCloud Photo by ID or filename to a local destination path.
pub async fn photo_download(
    apple_id: Option<&str>,
    photo_id: &str,
    local_path: &Path,
) -> Result<PathBuf> {
    if let Some(parent) = local_path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    let client = authenticated_client(apple_id).await?;
    let photos = client.photos().map_err(|e| anyhow!("{e}"))?;
    let download_url = if photo_id.starts_with("https://") || photo_id.starts_with("http://") {
        photo_id.to_string()
    } else {
        let assets = photos.list(200).await.map_err(|e| anyhow!("{e}"))?;
        assets
            .into_iter()
            .find(|a| a.id == photo_id || a.filename == photo_id)
            .and_then(|a| a.download_url)
            .ok_or_else(|| anyhow!("No download URL found for iCloud photo '{photo_id}'"))?
    };
    photos
        .download(&download_url, local_path)
        .await
        .map_err(|e| anyhow!("{e}"))?;
    Ok(local_path.to_path_buf())
}

/// Move an iCloud Photo to Recently Deleted (requires `--yes`).
pub async fn photo_delete(
    apple_id: Option<&str>,
    photo_id: &str,
    yes: bool,
) -> Result<String> {
    ensure!(yes, "Refusing to delete iCloud photo without --yes");
    let client = authenticated_client(apple_id).await?;
    client
        .photos()
        .map_err(|e| anyhow!("{e}"))?
        .delete(photo_id)
        .await
        .map_err(|e| anyhow!("{e}"))?;
    Ok(format!("Moved photo {photo_id} to Recently Deleted."))
}

/// Upload one or more local photos/videos (or folders) into iCloud Photos.
pub async fn photos_push_paths(apple_id: Option<&str>, paths: &[PathBuf]) -> Result<String> {
    ensure!(!paths.is_empty(), "No local paths selected for upload");
    let client = authenticated_client(apple_id).await?;
    let svc = client.photos().map_err(|e| anyhow!("{e}"))?;
    let mut uploaded = 0usize;
    let mut stack: Vec<PathBuf> = paths.to_vec();
    while let Some(p) = stack.pop() {
        if p.is_dir() {
            if let Ok(rd) = std::fs::read_dir(&p) {
                for ent in rd.flatten() {
                    stack.push(ent.path());
                }
            }
        } else if p.is_file() {
            svc.upload(&p)
                .await
                .map_err(|e| anyhow!("uploading photo {}: {e}", p.display()))?;
            uploaded += 1;
        }
    }
    Ok(format!("Uploaded {uploaded} photo/video file(s) to iCloud Photos."))
}

fn flag_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.windows(2)
        .find(|w| w[0] == flag)
        .map(|w| w[1].as_str())
}

fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

/// Run an iCloud subcommand natively via `icloud-rs` (`storage`, `devices`, `drive-ls`, `photos`,
/// `contacts`, `calendar`, `reminders`, `notes`, `mail`, `hidemyemail`, `invites`, `doctor`, `logout`, etc.).
pub async fn run_subcommand(
    apple_id: Option<&str>,
    subcommand: &str,
    args: &[String],
) -> Result<IcloudCommandOutput> {
    let want_json = has_flag(args, "--json");

    if subcommand == "login" {
        let st = login_interactive(apple_id, None).await?;
        return Ok(IcloudCommandOutput {
            subcommand: "login".to_string(),
            output: serde_json::to_string_pretty(&st).unwrap_or_default(),
        });
    }

    if subcommand == "logout" {
        let mut client = open_client(apple_id)?;
        client.logout(false, false).await.map_err(|e| anyhow!("{e}"))?;
        let _ = std::fs::remove_file(config_file_path());
        return Ok(IcloudCommandOutput {
            subcommand: "logout".to_string(),
            output: "Signed out and cleared local iCloud session.".to_string(),
        });
    }

    let mut client = authenticated_client(apple_id).await?;
    let output = match subcommand {
        "storage" => {
            let info = storage_info(apple_id).await?;
            if want_json {
                serde_json::to_string_pretty(&info)?
            } else {
                let gb = |b: u64| b as f64 / (1024.0 * 1024.0 * 1024.0);
                let mut lines = vec![format!(
                    "Used: {:.2} GiB / {:.2} GiB ({:.2} GiB available)",
                    gb(info.used_bytes),
                    gb(info.total_bytes),
                    gb(info.available_bytes)
                )];
                for (k, v) in &info.by_media {
                    lines.push(format!("  - {k}: {:.2} GiB", gb(*v)));
                }
                lines.join("\n")
            }
        }
        "devices" => {
            let devs = client
                .devices()
                .map_err(|e| anyhow!("{e}"))?
                .list(true, true)
                .await
                .map_err(|e| anyhow!("{e}"))?;
            if want_json {
                serde_json::to_string_pretty(&devs)?
            } else {
                devs.iter()
                    .enumerate()
                    .map(|(i, d)| {
                        let bat = d
                            .battery_level
                            .map(|b| format!("{}%", (b * 100.0).round() as u8))
                            .unwrap_or_else(|| "?".into());
                        let loc = d
                            .location
                            .as_ref()
                            .map(|l| format!("{:.5}, {:.5}", l.latitude, l.longitude))
                            .unwrap_or_else(|| "no location".into());
                        format!("[{i}] {} ({}) | Battery: {bat} | {loc}", d.name, d.model_display_name)
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        }
        "drive-ls" => {
            let path = args
                .iter()
                .find(|a| !a.starts_with('-'))
                .map(String::as_str)
                .unwrap_or("/");
            let listing = drive_list(apple_id, path).await?;
            if want_json {
                serde_json::to_string_pretty(&listing)?
            } else if listing.entries.is_empty() {
                "(empty folder)".to_string()
            } else {
                listing
                    .entries
                    .iter()
                    .map(|e| format!("[{:6}] {} ({})", e.kind, e.name, e.size.unwrap_or(0)))
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        }
        "drive-pull" => {
            let pos: Vec<&str> = args
                .iter()
                .filter(|a| !a.starts_with('-'))
                .map(String::as_str)
                .collect();
            ensure!(pos.len() >= 2, "drive-pull requires <remote_path> <local_path>");
            let dest = drive_download(apple_id, pos[0], Path::new(pos[1])).await?;
            format!("Downloaded {} -> {}", pos[0], dest.display())
        }
        "drive-push" => {
            let remote_dir = flag_value(args, "--dir").unwrap_or("/");
            let mut local_paths = Vec::new();
            let mut skip_next = false;
            for a in args {
                if skip_next {
                    skip_next = false;
                    continue;
                }
                if a == "--dir" {
                    skip_next = true;
                    continue;
                }
                if !a.starts_with('-') {
                    local_paths.push(PathBuf::from(a));
                }
            }
            drive_push_paths(apple_id, &local_paths, remote_dir).await?
        }
        "drive-delete" => {
            let remote = args
                .iter()
                .find(|a| !a.starts_with('-'))
                .ok_or_else(|| anyhow!("drive-delete requires <remote_path>"))?;
            drive_delete(apple_id, remote, has_flag(args, "--yes")).await?
        }
        "photos" => {
            let limit = flag_value(args, "--limit")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(30);
            let rows = photos_list(apple_id, limit).await?;
            if want_json {
                serde_json::to_string_pretty(&rows)?
            } else {
                rows.iter()
                    .map(|p| format!("- {} ({} bytes, {}) [{}]", p.filename, p.size, p.created, p.id))
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        }
        "photo-pull" => {
            let id = flag_value(args, "--id")
                .ok_or_else(|| anyhow!("photo-pull requires --id <PHOTO_ID> <LOCAL_PATH>"))?;
            let dest = args
                .iter()
                .rev()
                .find(|a| !a.starts_with('-') && a.as_str() != id)
                .ok_or_else(|| anyhow!("photo-pull requires <LOCAL_PATH>"))?;
            let out = photo_download(apple_id, id, Path::new(dest)).await?;
            format!("Downloaded photo {id} -> {}", out.display())
        }
        "photo-delete" => {
            let id = flag_value(args, "--id")
                .ok_or_else(|| anyhow!("photo-delete requires --id <PHOTO_ID>"))?;
            photo_delete(apple_id, id, has_flag(args, "--yes")).await?
        }
        "photos-push" => {
            let paths: Vec<PathBuf> = args
                .iter()
                .filter(|a| !a.starts_with('-'))
                .map(PathBuf::from)
                .collect();
            photos_push_paths(apple_id, &paths).await?
        }
        "contacts" => {
            let query = flag_value(args, "--search").map(|s| s.to_ascii_lowercase());
            let mut list = client
                .contacts()
                .map_err(|e| anyhow!("{e}"))?
                .list()
                .await
                .map_err(|e| anyhow!("{e}"))?;
            if let Some(ref q) = query {
                list.retain(|c| {
                    let hay = format!(
                        "{} {} {} {}",
                        c.first_name.as_deref().unwrap_or(""),
                        c.last_name.as_deref().unwrap_or(""),
                        c.phones.join(" "),
                        c.emails.join(" ")
                    )
                    .to_ascii_lowercase();
                    hay.contains(q)
                });
            }
            if want_json {
                serde_json::to_string_pretty(&list)?
            } else if list.is_empty() {
                "No contacts found.".to_string()
            } else {
                list.iter()
                    .map(|c| {
                        format!(
                            "- {} {} | {} | {}",
                            c.first_name.as_deref().unwrap_or(""),
                            c.last_name.as_deref().unwrap_or(""),
                            c.phones.join(", "),
                            c.emails.join(", ")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        }
        "calendar" => {
            let days = flag_value(args, "--days")
                .and_then(|v| v.parse::<i64>().ok())
                .unwrap_or(14);
            let events = client
                .calendar()
                .map_err(|e| anyhow!("{e}"))?
                .events(days)
                .await
                .map_err(|e| anyhow!("{e}"))?;
            if want_json {
                serde_json::to_string_pretty(&events)?
            } else if events.is_empty() {
                format!("No calendar events in the next {days} day(s).")
            } else {
                events
                    .iter()
                    .map(|e| {
                        format!(
                            "- {} | {} -> {}",
                            e.title,
                            e.start_date.as_deref().unwrap_or("-"),
                            e.end_date.as_deref().unwrap_or("-")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        }
        "reminders" => {
            let items = client
                .reminders()
                .map_err(|e| anyhow!("{e}"))?
                .items(has_flag(args, "--include-completed"), 100)
                .await
                .map_err(|e| anyhow!("{e}"))?;
            if want_json {
                serde_json::to_string_pretty(&items)?
            } else if items.is_empty() {
                "No reminders found.".to_string()
            } else {
                items
                    .iter()
                    .map(|r| format!("- [{}] {}", if r.completed { "x" } else { " " }, r.title))
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        }
        "notes" => {
            let notes = client
                .notes()
                .map_err(|e| anyhow!("{e}"))?
                .list(false, 50)
                .await
                .map_err(|e| anyhow!("{e}"))?;
            if want_json {
                serde_json::to_string_pretty(&notes)?
            } else if notes.is_empty() {
                "No notes found.".to_string()
            } else {
                notes
                    .iter()
                    .map(|n| format!("- {} ({})", n.title, n.id))
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        }
        "mail" => {
            let folder_arg = flag_value(args, "--folder").unwrap_or("INBOX");
            let mail_svc = client.mail().map_err(|e| anyhow!("{e}"))?;
            let folders = mail_svc.folders().await.map_err(|e| anyhow!("{e}"))?;
            let resolved_id = folders
                .iter()
                .find(|f| f.id == folder_arg || f.name.eq_ignore_ascii_case(folder_arg))
                .map(|f| f.id.clone())
                .unwrap_or_else(|| folder_arg.to_string());
            let msgs = mail_svc
                .messages(&resolved_id, 25)
                .await
                .map_err(|e| anyhow!("{e}"))?;
            if want_json {
                serde_json::to_string_pretty(&msgs)?
            } else if msgs.is_empty() {
                format!("No mail messages in {folder_arg}.")
            } else {
                msgs.iter()
                    .map(|m| {
                        format!(
                            "- [{}] [uid={}] {} — {}",
                            if m.unread { "*" } else { " " },
                            m.uid,
                            m.from,
                            m.subject
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        }
        "hidemyemail" => {
            let aliases = client
                .hidemyemail()
                .map_err(|e| anyhow!("{e}"))?
                .list()
                .await
                .map_err(|e| anyhow!("{e}"))?;
            if want_json {
                serde_json::to_string_pretty(&aliases)?
            } else if aliases.is_empty() {
                "No Hide My Email aliases.".to_string()
            } else {
                aliases
                    .iter()
                    .map(|a| {
                        format!(
                            "- {} [{}] ({})",
                            a.hme,
                            if a.is_active { "active" } else { "inactive" },
                            a.label
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        }
        "invites" => {
            let events = client
                .invites()
                .map_err(|e| anyhow!("{e}"))?
                .list()
                .await
                .map_err(|e| anyhow!("{e}"))?;
            if want_json {
                serde_json::to_string_pretty(&events)?
            } else if events.is_empty() {
                "No Apple Invites events found.".to_string()
            } else {
                events
                    .iter()
                    .map(|e| format!("- {} ({})", e.title, e.location.as_deref().unwrap_or("-")))
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        }
        "doctor" => {
            let rep = client.doctor().await;
            serde_json::to_string_pretty(&rep)?
        }
        "sound" => {
            let idx = flag_value(args, "--index")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(0);
            let out = play_findmy_sound(apple_id, idx, has_flag(args, "--yes")).await?;
            out.output
        }
        other => bail!("Unsupported iCloud subcommand '{other}'"),
    };

    Ok(IcloudCommandOutput {
        subcommand: subcommand.to_string(),
        output,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_dir_never_uses_tmp() {
        let dir = session_dir();
        assert!(
            !dir.to_string_lossy().starts_with("/tmp/pyicloud"),
            "session_dir must not use /tmp/pyicloud: {}",
            dir.display()
        );
    }

    #[test]
    fn flag_helpers_extract_values() {
        let args = vec![
            "--limit".to_string(),
            "25".to_string(),
            "--json".to_string(),
        ];
        assert_eq!(flag_value(&args, "--limit"), Some("25"));
        assert!(has_flag(&args, "--json"));
        assert!(!has_flag(&args, "--yes"));
    }
}
