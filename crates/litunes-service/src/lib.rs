//! 2. Service, Diagnostics, SpringBoard, Backup & Firmware module.

pub mod airplay;
pub mod backup_firmware;
pub mod backup_history;
pub mod diagnostics;
pub mod extra_diag;
pub mod pairing_files;
pub mod springboard;

pub use airplay::{
    AirPlayConfig, AirPlayEvent, AirPlayHandle, AirPlayPlayer, run_airplay_until_ctrl_c,
    start_airplay_receiver,
};
pub use backup_history::{
    BackupSnapshotReport, SystemdScheduleReport, create_backup_snapshot,
    generate_backup_systemd_units,
};

pub use backup_firmware::{
    BackupCategory, BackupDirInfo, FirmwareCatalog, IpswDeviceMatch, IpswRelease,
    MultiFlashDeviceResult, MultiFlashReport, ServiceCommandResult, UdevRuleReport,
    backup_encryption, backup_file_id, delete_backup_manifest_file, dev_screenshot,
    dev_set_location, diff_backup_snapshots, discover_network_devices,
    download_ipsw_url_cancellable, erase_device_factory_reset, export_backup_data,
    export_backup_person, extract_backup, extract_backup_filtered, firmware_apply,
    firmware_apply_multi, firmware_download, firmware_status, inspect_backup_dir,
    list_backup_people, list_ipsw_firmwares, list_profiles, pair_device, parse_backup_categories,
    replace_backup_manifest_file, run_backup, run_backup_filtered, run_backup_restore_streaming,
    run_backup_streaming, run_backup_streaming_filtered, run_idevicerestore_streaming,
    search_backup_export, search_backup_manifest_files, search_ipsw_device_catalog, udev_rule,
    verify_backup_dir,
};
pub use diagnostics::{
    CrashlogsReport, DeviceDateInfo, PowerAction, PowerActionReport, SpeedtestReport,
    SyslogSnapshot, afc_speedtest, capture_syslog, crashlogs, power_action, read_device_date,
    read_full_lockdown_info,
};
pub use extra_diag::{
    CableInfo, CheckItem, GalleryAlbumInfo, GallerySummary, JailbreakStatus, LockwatchEvent,
    PairCheckReport, TestAllReport, check_jailbreak, decode_signed_ma, get_wifi_connections,
    lockwatch, pair_check, read_cable_info, read_gallery_summary, reveal_developer_mode_menu,
    run_test_all, set_wifi_connections,
};
pub use pairing_files::{
    KNOWN_PAIRING_APPS, PairingAppTarget, PairingExportReport, PairingPushReport,
    export_pairing_file, known_pairing_target_path, list_pairing_target_apps,
    push_pairing_file_to_app,
};
pub use springboard::{
    AppIconReport, PreviewMode, SpringBoardLayoutReport, WallpaperPreviewReport, export_app_icon,
    preview_wallpaper, read_icon_layout,
};

use anyhow::{Context, Result};
use idevice::{
    Idevice, IdeviceError, IdeviceService, ReadWrite,
    afc::AfcClient,
    lockdown::LockdownClient,
};
use litunes_core::connect_provider;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::{Duration, Instant, timeout_at},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BatteryInfo {
    pub current_capacity: Option<u64>,
    pub is_charging: Option<bool>,
    pub external_connected: Option<bool>,
    pub fully_charged: Option<bool>,
    pub cycle_count: Option<u64>,
    pub design_capacity: Option<u64>,
    pub nominal_charge_capacity: Option<u64>,
    pub health_percent: Option<f64>,
    pub temperature_c: Option<f64>,
    pub instant_amperage_ma: Option<i64>,
    pub voltage_mv: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StorageInfo {
    pub total_disk_capacity: Option<u64>,
    pub total_system_capacity: Option<u64>,
    pub total_system_available: Option<u64>,
    pub total_data_capacity: Option<u64>,
    pub total_data_available: Option<u64>,
    pub amount_data_reserved: Option<u64>,
    pub amount_data_available: Option<u64>,
    pub mobile_application_usage: Option<u64>,
    pub photo_usage: Option<u64>,
    pub media_usage: Option<u64>,
}

fn as_u64(dict: &plist::Dictionary, key: &str) -> Option<u64> {
    dict.get(key).and_then(|v| {
        v.as_unsigned_integer()
            .or_else(|| v.as_signed_integer().and_then(|i| u64::try_from(i).ok()))
            .or_else(|| v.as_real().map(|f| f.max(0.0) as u64))
    })
}

fn as_bool(dict: &plist::Dictionary, key: &str) -> Option<bool> {
    dict.get(key).and_then(|v| v.as_boolean())
}

/// Read battery diagnostics (`com.apple.mobile.battery` + `IOKit` via lockdownd).
pub async fn read_battery(udid: Option<&str>) -> Result<BatteryInfo> {
    let (_dev, provider) = connect_provider(udid).await?;
    let mut lockdown = LockdownClient::connect(&*provider)
        .await
        .context("connecting to lockdownd")?;
    lockdown
        .start_session(&provider.get_pairing_file().await?)
        .await
        .context("starting lockdown session")?;

    let val = lockdown
        .get_value(None, Some("com.apple.mobile.battery"))
        .await
        .context("reading com.apple.mobile.battery")?;
    let dict = val.as_dictionary().cloned().unwrap_or_default();

    let current_capacity = as_u64(&dict, "BatteryCurrentCapacity");
    let is_charging = as_bool(&dict, "BatteryIsCharging");
    let external_connected = as_bool(&dict, "ExternalConnected");
    let fully_charged = as_bool(&dict, "FullyCharged");

    // Optional IORegistry battery details via DiagnosticsRelay if available
    let mut cycle_count = None;
    let mut design_capacity = None;
    let mut nominal_charge_capacity = None;
    let mut temperature_c = None;
    let mut instant_amperage_ma = None;
    let mut voltage_mv = None;

    if let Ok(mut diag) =
        idevice::diagnostics_relay::DiagnosticsRelayClient::connect(&*provider).await
        && let Ok(Some(ioreg)) =
            diag.ioregistry(None, Some("AppleSmartBattery"), None).await
    {
        cycle_count = as_u64(&ioreg, "CycleCount");
        design_capacity = as_u64(&ioreg, "DesignCapacity");
        nominal_charge_capacity = as_u64(&ioreg, "NominalChargeCapacity");
        temperature_c = as_u64(&ioreg, "Temperature").map(|t| (t as f64) / 100.0);
        instant_amperage_ma = ioreg
            .get("InstantAmperage")
            .and_then(|v| {
                v.as_signed_integer()
                    .or_else(|| v.as_unsigned_integer().map(|u| u as i64))
            })
            .map(decode_signed_ma);
        voltage_mv = ioreg.get("Voltage").and_then(|v| {
            v.as_signed_integer()
                .or_else(|| v.as_unsigned_integer().map(|u| u as i64))
        });
    }

    let health_percent = match (nominal_charge_capacity, design_capacity) {
        (Some(nom), Some(des)) if des > 0 => Some(((nom as f64 / des as f64) * 1000.0).round() / 10.0),
        _ => None,
    };

    Ok(BatteryInfo {
        current_capacity,
        is_charging,
        external_connected,
        fully_charged,
        cycle_count,
        design_capacity,
        nominal_charge_capacity,
        health_percent,
        temperature_c,
        instant_amperage_ma,
        voltage_mv,
    })
}

/// Read storage breakdown (`com.apple.disk_usage` domain via lockdownd).
pub async fn read_storage(udid: Option<&str>) -> Result<StorageInfo> {
    let (_dev, provider) = connect_provider(udid).await?;
    let mut lockdown = LockdownClient::connect(&*provider)
        .await
        .context("connecting to lockdownd")?;
    lockdown
        .start_session(&provider.get_pairing_file().await?)
        .await
        .context("starting lockdown session")?;

    let val = lockdown
        .get_value(None, Some("com.apple.disk_usage"))
        .await
        .context("reading com.apple.disk_usage")?;
    let dict = val.as_dictionary().cloned().unwrap_or_default();

    Ok(StorageInfo {
        total_disk_capacity: as_u64(&dict, "TotalDiskCapacity"),
        total_system_capacity: as_u64(&dict, "TotalSystemCapacity"),
        total_system_available: as_u64(&dict, "TotalSystemAvailable"),
        total_data_capacity: as_u64(&dict, "TotalDataCapacity"),
        total_data_available: as_u64(&dict, "TotalDataAvailable"),
        amount_data_reserved: as_u64(&dict, "AmountDataReserved"),
        amount_data_available: as_u64(&dict, "AmountDataAvailable"),
        mobile_application_usage: as_u64(&dict, "MobileApplicationUsage"),
        photo_usage: as_u64(&dict, "PhotoUsage"),
        media_usage: as_u64(&dict, "MediaUsage"),
    })
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AppStorageUsage {
    pub bundle_id: String,
    pub name: String,
    pub app_type: String,
    pub static_bytes: u64,
    pub dynamic_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AtcAssetMetrics {
    pub application_bytes: Option<u64>,
    pub photo_bytes: Option<u64>,
    pub media_bytes: Option<u64>,
    pub books_bytes: Option<u64>,
    pub ringtones_bytes: Option<u64>,
    pub logs_bytes: Option<u64>,
    pub userdata_bytes: Option<u64>,
}

struct AtcStorageService {
    stream: Box<dyn ReadWrite>,
}

impl IdeviceService for AtcStorageService {
    fn service_name() -> Cow<'static, str> {
        "com.apple.atc".into()
    }

    async fn from_stream(idevice: Idevice) -> Result<Self, IdeviceError> {
        let stream = idevice
            .get_socket()
            .ok_or(IdeviceError::NoEstablishedConnection)?;
        Ok(Self { stream })
    }
}

async fn read_atc_asset_metrics(
    provider: &dyn idevice::provider::IdeviceProvider,
) -> AtcAssetMetrics {
    let mut metrics = AtcAssetMetrics::default();
    let Ok(mut atc) = AtcStorageService::connect(provider).await else {
        return metrics;
    };
    let deadline = Instant::now() + Duration::from_secs(4);
    for _ in 0..16 {
        let mut len_buf = [0u8; 4];
        let Ok(Ok(_)) = timeout_at(deadline, atc.stream.read_exact(&mut len_buf)).await else {
            break;
        };
        let len = u32::from_le_bytes(len_buf) as usize;
        if len == 0 || len > 16 * 1024 * 1024 {
            break;
        }
        let mut body = vec![0u8; len];
        let Ok(Ok(_)) = timeout_at(deadline, atc.stream.read_exact(&mut body)).await else {
            break;
        };
        let Ok(val) = plist::from_bytes::<plist::Value>(&body) else {
            continue;
        };
        let Some(dict) = val.as_dictionary() else {
            continue;
        };
        if dict.get("Command").and_then(|v| v.as_string()) != Some("AssetMetrics") {
            continue;
        }
        if let Some(params) = dict.get("Params").and_then(|v| v.as_dictionary()) {
            let am = params
                .get("AssetMetrics")
                .and_then(|v| v.as_dictionary())
                .unwrap_or(params);
            let phys = |key: &str| -> Option<u64> {
                am.get(key)
                    .and_then(|v| v.as_dictionary())
                    .and_then(|d| as_u64(d, "_PhysicalSize"))
            };
            metrics.application_bytes = phys("Application");
            metrics.photo_bytes = phys("Photo");
            metrics.media_bytes = phys("Media");
            metrics.books_bytes = phys("Book");
            metrics.ringtones_bytes = phys("Ringtone");
            metrics.logs_bytes = phys("Logs");
            metrics.userdata_bytes = phys("UserData");
        }
        break;
    }
    metrics
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DetailedStorageReport {
    pub summary: StorageInfo,
    pub music_bytes: u64,
    pub podcasts_bytes: u64,
    pub books_bytes: u64,
    pub ringtones_bytes: u64,
    pub logs_bytes: u64,
    pub apps_total_bytes: u64,
    pub app_count: usize,
    pub apps: Vec<AppStorageUsage>,
}

struct InstallationProxyRaw {
    stream: Box<dyn ReadWrite>,
}

impl IdeviceService for InstallationProxyRaw {
    fn service_name() -> Cow<'static, str> {
        "com.apple.mobile.installation_proxy".into()
    }

    async fn from_stream(idevice: Idevice) -> Result<Self, IdeviceError> {
        let stream = idevice
            .get_socket()
            .ok_or(IdeviceError::NoEstablishedConnection)?;
        Ok(Self { stream })
    }
}

async fn lookup_apps_with_sizes(
    provider: &dyn idevice::provider::IdeviceProvider,
) -> Result<plist::Dictionary> {
    let mut proxy = InstallationProxyRaw::connect(provider)
        .await
        .context("connecting installation_proxy for storage breakdown")?;

    let mut client_opts = plist::Dictionary::new();
    client_opts.insert(
        "ApplicationType".to_string(),
        plist::Value::String("Any".to_string()),
    );
    client_opts.insert("CalculateSizes".to_string(), plist::Value::Boolean(true));
    client_opts.insert(
        "ReturnAttributes".to_string(),
        plist::Value::Array(
            [
                "CFBundleIdentifier",
                "CFBundleDisplayName",
                "CFBundleName",
                "ApplicationType",
                "StaticDiskUsage",
                "DynamicDiskUsage",
            ]
            .into_iter()
            .map(|s| plist::Value::String(s.to_string()))
            .collect(),
        ),
    );
    let mut req = plist::Dictionary::new();
    req.insert(
        "Command".to_string(),
        plist::Value::String("Lookup".to_string()),
    );
    req.insert(
        "ClientOptions".to_string(),
        plist::Value::Dictionary(client_opts),
    );

    let mut body = Vec::new();
    plist::Value::Dictionary(req)
        .to_writer_xml(&mut body)
        .context("encoding installation_proxy Lookup plist")?;
    let len = (body.len() as u32).to_be_bytes();
    proxy.stream.write_all(&len).await?;
    proxy.stream.write_all(&body).await?;
    proxy.stream.flush().await?;

    let mut len_buf = [0u8; 4];
    proxy.stream.read_exact(&mut len_buf).await?;
    let resp_len = u32::from_be_bytes(len_buf) as usize;
    anyhow::ensure!(
        resp_len > 0 && resp_len <= 64 * 1024 * 1024,
        "invalid installation_proxy response length {resp_len}"
    );
    let mut resp_buf = vec![0u8; resp_len];
    proxy.stream.read_exact(&mut resp_buf).await?;
    let mut res = plist::from_bytes::<plist::Dictionary>(&resp_buf)
        .context("decoding installation_proxy Lookup response")?;

    Ok(match res.remove("LookupResult") {
        Some(plist::Value::Dictionary(map)) => map,
        _ => plist::Dictionary::new(),
    })
}

async fn afc_dir_size_bytes(afc: &mut AfcClient, roots: &[&str]) -> u64 {
    let mut stack: Vec<String> = roots.iter().map(|s| (*s).to_string()).collect();
    let mut total = 0u64;
    let mut visited = 0usize;
    while let Some(dir) = stack.pop() {
        if visited > 4000 {
            break;
        }
        visited += 1;
        let Ok(entries) = afc.list_dir(&dir).await else {
            continue;
        };
        for name in entries {
            if name == "." || name == ".." {
                continue;
            }
            let path = if dir == "/" {
                format!("/{name}")
            } else {
                format!("{dir}/{name}")
            };
            let Ok(info) = afc.get_file_info(&path).await else {
                continue;
            };
            if info.st_ifmt == "S_IFDIR" {
                stack.push(path);
            } else if info.st_ifmt == "S_IFREG" {
                total = total.saturating_add(info.size as u64);
            }
        }
    }
    total
}

/// Reads disk_usage, `com.apple.atc` AssetMetrics, AFC media/photo usage, and per-app disk usage.
pub async fn read_detailed_storage(udid: Option<&str>) -> Result<DetailedStorageReport> {
    let mut summary = read_storage(udid).await?;
    let (_dev, provider) = connect_provider(udid).await?;

    let atc_metrics = read_atc_asset_metrics(&*provider).await;
    if summary.photo_usage.is_none() {
        summary.photo_usage = atc_metrics.photo_bytes;
    }
    if summary.media_usage.is_none() {
        summary.media_usage = atc_metrics.media_bytes;
    }
    if summary.mobile_application_usage.is_none() {
        summary.mobile_application_usage = atc_metrics.application_bytes;
    }

    let mut music_bytes = 0u64;
    let mut podcasts_bytes = 0u64;
    let mut ringtones_bytes = atc_metrics.ringtones_bytes.unwrap_or(0);

    if let Ok(mut afc) = AfcClient::connect(&*provider).await {
        if summary.photo_usage.unwrap_or(0) == 0 {
            let bytes = afc_dir_size_bytes(&mut afc, &["/DCIM", "/PhotoData/Sync"]).await;
            if bytes > 0 {
                summary.photo_usage = Some(bytes);
            }
        }
        music_bytes = afc_dir_size_bytes(&mut afc, &["/iTunes_Control/Music"]).await;
        podcasts_bytes = afc_dir_size_bytes(&mut afc, &["/Podcasts"]).await;
        if ringtones_bytes == 0 {
            ringtones_bytes = afc_dir_size_bytes(&mut afc, &["/iTunes_Control/Ringtones"]).await;
        }
        if summary.media_usage.unwrap_or(0) == 0 {
            let total_media = music_bytes
                .saturating_add(podcasts_bytes)
                .saturating_add(ringtones_bytes);
            if total_media > 0 {
                summary.media_usage = Some(total_media);
            }
        }
    }

    let raw = lookup_apps_with_sizes(&*provider).await?;

    let mut apps = Vec::with_capacity(raw.len());
    let mut apps_total_bytes = 0u64;
    for (bundle_id, val) in raw {
        let Some(dict) = val.as_dictionary() else {
            continue;
        };
        let name = dict
            .get("CFBundleDisplayName")
            .or_else(|| dict.get("CFBundleName"))
            .and_then(|v| v.as_string())
            .unwrap_or(&bundle_id)
            .to_string();
        let app_type = dict
            .get("ApplicationType")
            .and_then(|v| v.as_string())
            .unwrap_or("User")
            .to_string();
        let static_bytes = as_u64(dict, "StaticDiskUsage").unwrap_or(0);
        let dynamic_bytes = as_u64(dict, "DynamicDiskUsage").unwrap_or(0);
        let total_bytes = static_bytes.saturating_add(dynamic_bytes);
        if total_bytes == 0 {
            continue;
        }
        apps_total_bytes = apps_total_bytes.saturating_add(total_bytes);
        apps.push(AppStorageUsage {
            bundle_id,
            name,
            app_type,
            static_bytes,
            dynamic_bytes,
            total_bytes,
        });
    }
    apps.sort_by(|a, b| b.total_bytes.cmp(&a.total_bytes));
    if apps_total_bytes > 0 {
        summary.mobile_application_usage = Some(apps_total_bytes);
    }

    Ok(DetailedStorageReport {
        summary,
        music_bytes,
        podcasts_bytes,
        books_bytes: atc_metrics.books_bytes.unwrap_or(0),
        ringtones_bytes,
        logs_bytes: atc_metrics.logs_bytes.unwrap_or(0),
        apps_total_bytes,
        app_count: apps.len(),
        apps,
    })
}
