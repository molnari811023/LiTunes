//! UI-agnostic core models, navigation layout, JSON response envelopes,
//! and USB/Wi-Fi iPhone discovery for LiTunes.

pub mod assertion;
pub mod direct_usb;
pub mod mounts;
pub mod openroot;
pub mod report;
pub mod wifi;

use std::collections::HashMap;

use anyhow::{Context, Result};
use idevice::{
    IdeviceService,
    lockdown::LockdownClient,
    provider::IdeviceProvider,
    usbmuxd::{Connection, UsbmuxdConnection},
};
use serde::{Deserialize, Serialize};

pub use assertion::{WirelessSyncAssertion, acquire_wireless_sync_assertion};
pub use wifi::{LockdownDirStatus, WifiEndpoint, WifiSource};

/// Top-level header sections shared by TUI and future GUI frontends.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Section {
    Home,
    Media,
    Service,
    Apps,
    Icloud,
}

impl Section {
    pub const ALL: [Self; 5] = [
        Self::Home,
        Self::Media,
        Self::Service,
        Self::Apps,
        Self::Icloud,
    ];

    pub fn index(self) -> usize {
        match self {
            Self::Home => 0,
            Self::Media => 1,
            Self::Service => 2,
            Self::Apps => 3,
            Self::Icloud => 4,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Home => "0. Home",
            Self::Media => "1. Media",
            Self::Service => "2. Service",
            Self::Apps => "3. IPA / Apps",
            Self::Icloud => "4. iCloud",
        }
    }

    pub fn sidebar_items(self) -> &'static [SidebarItem] {
        const HOME: &[SidebarItem] = &[
            SidebarItem::new("overview", "Device Overview"),
            SidebarItem::new("storage", "Storage Breakdown"),
        ];
        const MEDIA: &[SidebarItem] = &[
            SidebarItem::new("music", "Music"),
            SidebarItem::new("audiobooks", "Audiobooks"),
            SidebarItem::new("books", "Books (EPUB / PDF)"),
            SidebarItem::new("movies", "Movies (Apple TV)"),
            SidebarItem::new("podcasts", "Podcasts"),
            SidebarItem::new("ringtones", "Ringtones"),
            SidebarItem::new("photos", "Synced Photos"),
            SidebarItem::new("camera", "Camera Roll (DCIM)"),
            SidebarItem::new("app_docs", "App Files (VLC, etc.)"),
            SidebarItem::new("playlists", "Playlists"),
        ];
        const SERVICE: &[SidebarItem] = &[
            SidebarItem::new("info", "Device Info & Battery"),
            SidebarItem::new("storage", "Storage & Diagnostics"),
            SidebarItem::new("springboard", "SpringBoard & Lockwatch"),
            SidebarItem::new("logs", "Syslog & Crashlogs"),
            SidebarItem::new("backup", "Backup, Export & Restore"),
            SidebarItem::new("firmware", "Firmware / IPSW / DFU"),
            SidebarItem::new("airplay", "AirPlay Mirror"),
        ];
        const APPS: &[SidebarItem] = &[
            SidebarItem::new("installed", "Installed Apps"),
            SidebarItem::new("install", "IPA Install / Uninstall"),
            SidebarItem::new("store", "App Store Search & Download"),
            SidebarItem::new("purchases", "Purchased Apps"),
        ];
        const ICLOUD: &[SidebarItem] = &[
            SidebarItem::new("account", "Account & Storage (2FA)"),
            SidebarItem::new("findmy", "Find My / Locator"),
            SidebarItem::new("drive", "iCloud Drive"),
            SidebarItem::new("photos", "iCloud Photos"),
            SidebarItem::new("mail", "iCloud Mail"),
            SidebarItem::new("notes", "iCloud Notes"),
            SidebarItem::new("contacts", "Contacts"),
            SidebarItem::new("calendar", "Calendar"),
            SidebarItem::new("reminders", "Reminders"),
            SidebarItem::new("hidemyemail", "Hide My Email"),
            SidebarItem::new("invites", "Apple Invites"),
            SidebarItem::new("doctor", "Doctor & Session"),
        ];
        match self {
            Self::Home => HOME,
            Self::Media => MEDIA,
            Self::Service => SERVICE,
            Self::Apps => APPS,
            Self::Icloud => ICLOUD,
        }
    }
}

/// A sidebar item under a top header [`Section`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct SidebarItem {
    pub id: &'static str,
    pub label: &'static str,
}

impl SidebarItem {
    pub const fn new(id: &'static str, label: &'static str) -> Self {
        Self { id, label }
    }
}

/// Complete navigation tree exported for TUI, GUI, or JSON inspection.
#[derive(Clone, Debug, Serialize)]
pub struct NavigationSection {
    pub index: usize,
    pub section: Section,
    pub label: &'static str,
    pub sidebar: Vec<SidebarItem>,
}

pub fn navigation_tree() -> Vec<NavigationSection> {
    Section::ALL
        .iter()
        .map(|&section| NavigationSection {
            index: section.index(),
            section,
            label: section.label(),
            sidebar: section.sidebar_items().to_vec(),
        })
        .collect()
}

/// Connection transport reported by usbmuxd.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransportKind {
    Usb,
    Network,
}

/// Minimal discovered device record.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DiscoveredDevice {
    pub udid: String,
    pub device_id: u32,
    pub transport: TransportKind,
}

/// Device overview shown on `0. Home` and returned by `litunes device info --json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeviceSummary {
    pub udid: String,
    pub transport: TransportKind,
    pub device_name: String,
    pub product_type: String,
    pub model_name: String,
    pub device_class: String,
    pub activation_state: String,
    pub product_version: String,
    pub build_version: String,
    pub serial_number: String,
    pub hardware_model: String,
    pub hardware_platform: String,
    pub cpu_name: String,
    pub cpu_architecture: String,
    pub developer_mode: Option<bool>,
    pub wifi_address: Option<String>,
}

/// Map Apple `ProductType` identifier (iPhone, iPad, iPod touch) to a marketing model name.
///
/// The table covers every identifier Apple has shipped up to the 2026 iPhone 18 /
/// iPad Pro M5 generation. iPad identifiers include the connectivity variant
/// (`Wi-Fi` / `Wi-Fi + Cellular`); `litunes` reads `DeviceClass` alongside this
/// name so the dashboard works for iPads and iPods as well as iPhones.
pub fn product_type_to_model_name(product_type: &str) -> &'static str {
    match product_type.trim() {
        // iPhone
        "iPhone1,1" => "iPhone (1st gen)",
        "iPhone1,2" => "iPhone 3G",
        "iPhone2,1" => "iPhone 3GS",
        "iPhone3,1" | "iPhone3,2" | "iPhone3,3" => "iPhone 4",
        "iPhone4,1" | "iPhone4,2" | "iPhone4,3" => "iPhone 4S",
        "iPhone5,1" | "iPhone5,2" => "iPhone 5",
        "iPhone5,3" | "iPhone5,4" => "iPhone 5c",
        "iPhone6,1" | "iPhone6,2" => "iPhone 5s",
        "iPhone7,1" => "iPhone 6 Plus",
        "iPhone7,2" => "iPhone 6",
        "iPhone8,1" => "iPhone 6s",
        "iPhone8,2" => "iPhone 6s Plus",
        "iPhone8,4" => "iPhone SE (1st gen)",
        "iPhone9,1" | "iPhone9,3" => "iPhone 7",
        "iPhone9,2" | "iPhone9,4" => "iPhone 7 Plus",
        "iPhone10,1" => "iPhone 8 (Global)",
        "iPhone10,4" => "iPhone 8 (GSM)",
        "iPhone10,2" => "iPhone 8 Plus (Global)",
        "iPhone10,5" => "iPhone 8 Plus (GSM)",
        "iPhone10,3" => "iPhone X (Global)",
        "iPhone10,6" => "iPhone X (GSM)",
        "iPhone11,2" => "iPhone XS",
        "iPhone11,4" => "iPhone XS Max (China / Dual-SIM)",
        "iPhone11,6" => "iPhone XS Max (Global)",
        "iPhone11,8" => "iPhone XR",
        "iPhone12,1" => "iPhone 11",
        "iPhone12,3" => "iPhone 11 Pro",
        "iPhone12,5" => "iPhone 11 Pro Max",
        "iPhone12,8" => "iPhone SE (2nd gen)",
        "iPhone13,1" => "iPhone 12 mini",
        "iPhone13,2" => "iPhone 12",
        "iPhone13,3" => "iPhone 12 Pro",
        "iPhone13,4" => "iPhone 12 Pro Max",
        "iPhone14,2" => "iPhone 13 Pro",
        "iPhone14,3" => "iPhone 13 Pro Max",
        "iPhone14,4" => "iPhone 13 mini",
        "iPhone14,5" => "iPhone 13",
        "iPhone14,6" => "iPhone SE (3rd gen)",
        "iPhone14,7" => "iPhone 14",
        "iPhone14,8" => "iPhone 14 Plus",
        "iPhone15,2" => "iPhone 14 Pro",
        "iPhone15,3" => "iPhone 14 Pro Max",
        "iPhone15,4" => "iPhone 15",
        "iPhone15,5" => "iPhone 15 Plus",
        "iPhone16,1" => "iPhone 15 Pro",
        "iPhone16,2" => "iPhone 15 Pro Max",
        "iPhone17,1" => "iPhone 16 Pro",
        "iPhone17,2" => "iPhone 16 Pro Max",
        "iPhone17,3" => "iPhone 16",
        "iPhone17,4" => "iPhone 16 Plus",
        "iPhone17,5" => "iPhone 16e",
        "iPhone18,1" => "iPhone 17 Pro",
        "iPhone18,2" => "iPhone 17 Pro Max",
        "iPhone18,3" => "iPhone 17",
        "iPhone18,4" => "iPhone Air",
        "iPhone18,5" => "iPhone 17e",
        "iPhone19,2" => "iPhone 18 Pro",
        "iPhone19,3" | "iPhone19,7" => "iPhone 18 Pro Max",
        "iPhone19,4" => "iPhone Duo",

        // iPod touch (Wi-Fi only)
        "iPod1,1" => "iPod touch (1st gen)",
        "iPod2,1" => "iPod touch (2nd gen)",
        "iPod3,1" => "iPod touch (3rd gen)",
        "iPod4,1" => "iPod touch (4th gen)",
        "iPod5,1" => "iPod touch (5th gen)",
        "iPod7,1" => "iPod touch (6th gen)",
        "iPod9,1" => "iPod touch (7th gen)",

        // iPad
        "iPad1,1" => "iPad (1st gen) (Wi-Fi)",
        "iPad1,2" => "iPad (1st gen) (Wi-Fi + 3G)",
        "iPad2,1" => "iPad 2 (Wi-Fi)",
        "iPad2,2" => "iPad 2 (Wi-Fi + 3G GSM)",
        "iPad2,3" => "iPad 2 (Wi-Fi + 3G CDMA)",
        "iPad2,4" => "iPad 2 (Wi-Fi, Rev A)",
        "iPad3,1" => "iPad (3rd gen) (Wi-Fi)",
        "iPad3,2" => "iPad (3rd gen) (Wi-Fi + Cellular CDMA)",
        "iPad3,3" => "iPad (3rd gen) (Wi-Fi + Cellular GSM)",
        "iPad3,4" => "iPad (4th gen) (Wi-Fi)",
        "iPad3,5" => "iPad (4th gen) (Wi-Fi + Cellular GSM)",
        "iPad3,6" => "iPad (4th gen) (Wi-Fi + Cellular Global)",
        "iPad6,11" => "iPad (5th gen) (Wi-Fi)",
        "iPad6,12" => "iPad (5th gen) (Wi-Fi + Cellular)",
        "iPad7,5" => "iPad (6th gen) (Wi-Fi)",
        "iPad7,6" => "iPad (6th gen) (Wi-Fi + Cellular)",
        "iPad7,11" => "iPad (7th gen) (Wi-Fi)",
        "iPad7,12" => "iPad (7th gen) (Wi-Fi + Cellular)",
        "iPad11,6" => "iPad (8th gen) (Wi-Fi)",
        "iPad11,7" => "iPad (8th gen) (Wi-Fi + Cellular)",
        "iPad12,1" => "iPad (9th gen) (Wi-Fi)",
        "iPad12,2" => "iPad (9th gen) (Wi-Fi + Cellular)",
        "iPad13,18" => "iPad (10th gen) (Wi-Fi)",
        "iPad13,19" => "iPad (10th gen) (Wi-Fi + Cellular)",
        "iPad15,7" => "iPad (A16) (Wi-Fi)",
        "iPad15,8" => "iPad (A16) (Wi-Fi + Cellular)",

        // iPad mini
        "iPad2,5" => "iPad mini (1st gen) (Wi-Fi)",
        "iPad2,6" => "iPad mini (1st gen) (Wi-Fi + Cellular GSM)",
        "iPad2,7" => "iPad mini (1st gen) (Wi-Fi + Cellular Global)",
        "iPad4,4" => "iPad mini 2 (Wi-Fi)",
        "iPad4,5" => "iPad mini 2 (Wi-Fi + Cellular)",
        "iPad4,6" => "iPad mini 2 (Wi-Fi + Cellular China)",
        "iPad4,7" => "iPad mini 3 (Wi-Fi)",
        "iPad4,8" => "iPad mini 3 (Wi-Fi + Cellular)",
        "iPad4,9" => "iPad mini 3 (Wi-Fi + Cellular China)",
        "iPad5,1" => "iPad mini 4 (Wi-Fi)",
        "iPad5,2" => "iPad mini 4 (Wi-Fi + Cellular)",
        "iPad11,1" => "iPad mini (5th gen) (Wi-Fi)",
        "iPad11,2" => "iPad mini (5th gen) (Wi-Fi + Cellular)",
        "iPad14,1" => "iPad mini (6th gen) (Wi-Fi)",
        "iPad14,2" => "iPad mini (6th gen) (Wi-Fi + Cellular)",
        "iPad16,1" => "iPad mini (A17 Pro) (Wi-Fi)",
        "iPad16,2" => "iPad mini (A17 Pro) (Wi-Fi + Cellular)",
        "iPad19,1" => "iPad mini (A20 Pro) (Wi-Fi)",
        "iPad19,2" => "iPad mini (A20 Pro) (Wi-Fi + Cellular)",

        // iPad Air
        "iPad4,1" => "iPad Air (1st gen) (Wi-Fi)",
        "iPad4,2" => "iPad Air (1st gen) (Wi-Fi + Cellular)",
        "iPad4,3" => "iPad Air (1st gen) (Wi-Fi + Cellular China)",
        "iPad5,3" => "iPad Air 2 (Wi-Fi)",
        "iPad5,4" => "iPad Air 2 (Wi-Fi + Cellular)",
        "iPad11,3" => "iPad Air (3rd gen) (Wi-Fi)",
        "iPad11,4" => "iPad Air (3rd gen) (Wi-Fi + Cellular)",
        "iPad13,1" => "iPad Air (4th gen) (Wi-Fi)",
        "iPad13,2" => "iPad Air (4th gen) (Wi-Fi + Cellular)",
        "iPad13,16" => "iPad Air (5th gen) (Wi-Fi)",
        "iPad13,17" => "iPad Air (5th gen) (Wi-Fi + Cellular)",
        "iPad14,8" => "iPad Air 11-inch (M2) (Wi-Fi)",
        "iPad14,9" => "iPad Air 11-inch (M2) (Wi-Fi + Cellular)",
        "iPad14,10" => "iPad Air 13-inch (M2) (Wi-Fi)",
        "iPad14,11" => "iPad Air 13-inch (M2) (Wi-Fi + Cellular)",
        "iPad15,3" => "iPad Air 11-inch (M3) (Wi-Fi)",
        "iPad15,4" => "iPad Air 11-inch (M3) (Wi-Fi + Cellular)",
        "iPad15,5" => "iPad Air 13-inch (M3) (Wi-Fi)",
        "iPad15,6" => "iPad Air 13-inch (M3) (Wi-Fi + Cellular)",
        "iPad16,8" => "iPad Air 11-inch (M4) (Wi-Fi)",
        "iPad16,9" => "iPad Air 11-inch (M4) (Wi-Fi + Cellular)",
        "iPad16,10" => "iPad Air 13-inch (M4) (Wi-Fi)",
        "iPad16,11" => "iPad Air 13-inch (M4) (Wi-Fi + Cellular)",

        // iPad Pro
        "iPad6,3" => "iPad Pro (9.7-inch) (Wi-Fi)",
        "iPad6,4" => "iPad Pro (9.7-inch) (Wi-Fi + Cellular)",
        "iPad6,7" => "iPad Pro (12.9-inch) (1st gen) (Wi-Fi)",
        "iPad6,8" => "iPad Pro (12.9-inch) (1st gen) (Wi-Fi + Cellular)",
        "iPad7,1" => "iPad Pro (12.9-inch) (2nd gen) (Wi-Fi)",
        "iPad7,2" => "iPad Pro (12.9-inch) (2nd gen) (Wi-Fi + Cellular)",
        "iPad7,3" => "iPad Pro (10.5-inch) (Wi-Fi)",
        "iPad7,4" => "iPad Pro (10.5-inch) (Wi-Fi + Cellular)",
        "iPad8,1" => "iPad Pro (11-inch) (1st gen) (Wi-Fi)",
        "iPad8,2" => "iPad Pro (11-inch) (1st gen) (Wi-Fi, 1TB)",
        "iPad8,3" => "iPad Pro (11-inch) (1st gen) (Wi-Fi + Cellular)",
        "iPad8,4" => "iPad Pro (11-inch) (1st gen) (Wi-Fi + Cellular, 1TB)",
        "iPad8,5" => "iPad Pro (12.9-inch) (3rd gen) (Wi-Fi)",
        "iPad8,6" => "iPad Pro (12.9-inch) (3rd gen) (Wi-Fi, 1TB)",
        "iPad8,7" => "iPad Pro (12.9-inch) (3rd gen) (Wi-Fi + Cellular)",
        "iPad8,8" => "iPad Pro (12.9-inch) (3rd gen) (Wi-Fi + Cellular, 1TB)",
        "iPad8,9" => "iPad Pro (11-inch) (2nd gen) (Wi-Fi)",
        "iPad8,10" => "iPad Pro (11-inch) (2nd gen) (Wi-Fi + Cellular)",
        "iPad8,11" => "iPad Pro (12.9-inch) (4th gen) (Wi-Fi)",
        "iPad8,12" => "iPad Pro (12.9-inch) (4th gen) (Wi-Fi + Cellular)",
        "iPad13,4" => "iPad Pro (11-inch) (3rd gen) (Wi-Fi)",
        "iPad13,5" => "iPad Pro (11-inch) (3rd gen) (Wi-Fi + Cellular US)",
        "iPad13,6" => "iPad Pro (11-inch) (3rd gen) (Wi-Fi + Cellular Global)",
        "iPad13,7" => "iPad Pro (11-inch) (3rd gen) (Wi-Fi + Cellular China)",
        "iPad13,8" => "iPad Pro (12.9-inch) (5th gen) (Wi-Fi)",
        "iPad13,9" => "iPad Pro (12.9-inch) (5th gen) (Wi-Fi + Cellular US)",
        "iPad13,10" => "iPad Pro (12.9-inch) (5th gen) (Wi-Fi + Cellular Global)",
        "iPad13,11" => "iPad Pro (12.9-inch) (5th gen) (Wi-Fi + Cellular China)",
        "iPad14,3" => "iPad Pro (11-inch) (4th gen) (Wi-Fi)",
        "iPad14,4" => "iPad Pro (11-inch) (4th gen) (Wi-Fi + Cellular)",
        "iPad14,5" => "iPad Pro (12.9-inch) (6th gen) (Wi-Fi)",
        "iPad14,6" => "iPad Pro (12.9-inch) (6th gen) (Wi-Fi + Cellular)",
        "iPad16,3" => "iPad Pro 11-inch (M4) (Wi-Fi)",
        "iPad16,4" => "iPad Pro 11-inch (M4) (Wi-Fi + Cellular)",
        "iPad16,5" => "iPad Pro 13-inch (M4) (Wi-Fi)",
        "iPad16,6" => "iPad Pro 13-inch (M4) (Wi-Fi + Cellular)",
        "iPad17,1" => "iPad Pro 11-inch (M5) (Wi-Fi)",
        "iPad17,2" => "iPad Pro 11-inch (M5) (Wi-Fi + Cellular)",
        "iPad17,3" => "iPad Pro 13-inch (M5) (Wi-Fi)",
        "iPad17,4" => "iPad Pro 13-inch (M5) (Wi-Fi + Cellular)",

        _ => "Apple iOS Device",
    }
}

/// Map Apple `HardwarePlatform` SoC code to a human-readable Apple Silicon CPU name.
///
/// `HardwarePlatform` is reported by lockdownd for iPhones, iPads and iPods alike;
/// legacy Samsung/Apple SoCs (`s5l*`, `s800*`) are included so old iPods and iPads
/// do not fall back to the generic label.
pub fn hardware_platform_to_cpu(platform: &str) -> &'static str {
    match platform.trim().to_ascii_lowercase().as_str() {
        // Legacy Samsung / early Apple SiP (ARM11 – A6X)
        "s5l8900" => "Samsung S5L8900 (ARM11)",
        "s5l8720" => "Samsung S5L8720 (ARM11)",
        "s5l8920" => "Samsung S5L8920 (Cortex-A8)",
        "s5l8922" => "Samsung S5L8922 (Cortex-A8)",
        "s5l8930" => "Apple A4",
        "s5l8940" => "Apple A5 (45nm)",
        "s5l8942" => "Apple A5 (32nm)",
        "s5l8945" => "Apple A5X",
        "s5l8950" => "Apple A6",
        "s5l8955" => "Apple A6X",
        "s5l8960" | "s5l8965" => "Apple A7",

        // 64-bit A-series
        "t7000" => "Apple A8",
        "t7001" => "Apple A8X",
        "s8000" | "s8003" => "Apple A9",
        "s8001" => "Apple A9X",
        "t8010" => "Apple A10 Fusion",
        "t8011" => "Apple A10X Fusion",
        "t8015" => "Apple A11 Bionic",
        "t8020" => "Apple A12 Bionic",
        "t8027" => "Apple A12X / A12Z Bionic",
        "t8030" => "Apple A13 Bionic",
        "t8101" => "Apple A14 Bionic",
        "t8110" => "Apple A15 Bionic",
        "t8120" => "Apple A16 Bionic",
        "t8130" => "Apple A17 Pro",
        "t8140" => "Apple A18 / A18 Pro",
        "t8150" => "Apple A19 / A19 Pro",
        "t8160" => "Apple A20 Pro",

        // M-series (iPad Air / iPad Pro)
        "t8103" => "Apple M1",
        "t8112" => "Apple M2",
        "t8122" => "Apple M3",
        "t8132" => "Apple M4",
        "t8142" => "Apple M5",

        _ => "Apple Silicon",
    }
}

/// Streaming progress event emitted by long-running operations.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum ProgressEvent {
    Started { operation: String },
    Progress { current: u64, total: u64, message: String },
    Completed { operation: String, message: String },
    Error { message: String },
}

/// Standard JSON envelope for `litunes --json` CLI responses.
#[derive(Clone, Debug, Serialize)]
pub struct JsonEnvelope<T: Serialize> {
    pub schema: &'static str,
    pub ok: bool,
    pub data: T,
}

impl<T: Serialize> JsonEnvelope<T> {
    pub fn ok(schema: &'static str, data: T) -> Self {
        Self {
            schema,
            ok: true,
            data,
        }
    }
}

/// Deduplicate discovered devices by UDID (case-insensitive), preferring USB over Network.
pub fn dedupe_devices(devs: Vec<DiscoveredDevice>) -> Vec<DiscoveredDevice> {
    let mut by_udid: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<DiscoveredDevice> = Vec::with_capacity(devs.len());
    for dev in devs {
        let key = dev.udid.to_ascii_lowercase();
        if let Some(&idx) = by_udid.get(&key) {
            if out[idx].transport != TransportKind::Usb && dev.transport == TransportKind::Usb {
                out[idx] = dev;
            }
        } else {
            by_udid.insert(key, out.len());
            out.push(dev);
        }
    }
    out.sort_by_key(|d| usize::from(d.transport != TransportKind::Usb));
    out
}

/// Discover all devices currently visible to `usbmuxd` and/or direct Wi-Fi mDNS (`_apple-mobdev2._tcp`),
/// deduplicated by UDID with USB prioritized over Network.
pub async fn list_devices() -> Result<Vec<DiscoveredDevice>> {
    let mut out = Vec::new();
    let mut usbmux_err: Option<anyhow::Error> = None;

    let mut used_direct_usb = false;
    match UsbmuxdConnection::default().await {
        Ok(mut muxer) => match muxer.get_devices().await {
            Ok(devs) => {
                for dev in devs {
                    let transport = match dev.connection_type {
                        Connection::Usb => TransportKind::Usb,
                        Connection::Network(_) => TransportKind::Network,
                        _ => TransportKind::Usb,
                    };
                    out.push(DiscoveredDevice {
                        udid: dev.udid,
                        device_id: dev.device_id,
                        transport,
                    });
                }
            }
            Err(e) => usbmux_err = Some(anyhow::Error::from(e).context("listing usbmuxd devices")),
        },
        Err(e) => {
            // No usbmuxd daemon available: fall back to pure-Rust direct USB discovery via rusbmux.
            used_direct_usb = true;
            let direct = direct_usb::list_direct_usb_devices().await;
            if direct.is_empty() {
                usbmux_err = Some(anyhow::Error::from(e).context("connecting to usbmuxd"));
            } else {
                out.extend(direct);
            }
        }
    }

    if let Ok(wifi_eps) = wifi::browse_wifi_endpoints().await {
        for ep in wifi_eps {
            if let Some(udid) = ep.udid {
                out.push(DiscoveredDevice {
                    udid,
                    device_id: 0,
                    transport: TransportKind::Network,
                });
            }
        }
    }

    let deduped = dedupe_devices(out);
    if deduped.is_empty()
        && !used_direct_usb
        && let Some(err) = usbmux_err
    {
        return Err(err);
    }
    Ok(deduped)
}

/// Build an `idevice` provider for the specified UDID (or the first connected device):
/// 1. `usbmuxd` USB / Network (if daemon is running)
/// 2. Direct pure-Rust USB via `rusbmux` (if no daemon is running — daemonless Linux / Windows)
/// 3. Direct Wi-Fi mDNS + `/var/lib/lockdown` + `TcpProvider` (TCP 62078)
pub async fn connect_provider(udid: Option<&str>) -> Result<(DiscoveredDevice, Box<dyn IdeviceProvider>)> {
    if let Ok(mut muxer) = UsbmuxdConnection::default().await {
        if let Ok(mut devs) = muxer.get_devices().await {
            // Prefer USB transport over Network when the same device is reachable on both.
            devs.sort_by_key(|d| usize::from(!matches!(d.connection_type, Connection::Usb)));
            let found = match udid {
                Some(target) => devs
                    .into_iter()
                    .find(|d| d.udid.eq_ignore_ascii_case(target)),
                None => devs.into_iter().next(),
            };
            if let Some(dev) = found {
                let transport = match dev.connection_type {
                    Connection::Usb => TransportKind::Usb,
                    Connection::Network(_) => TransportKind::Network,
                    _ => TransportKind::Usb,
                };
                let info = DiscoveredDevice {
                    udid: dev.udid.clone(),
                    device_id: dev.device_id,
                    transport,
                };
                let provider = dev.to_provider(idevice::usbmuxd::UsbmuxdAddr::default(), "litunes");
                return Ok((info, Box::new(provider)));
            }
        }
    } else if let Ok(direct) = direct_usb::connect_direct_usb_provider(udid).await {
        return Ok(direct);
    }

    // Fallback: direct Wi-Fi TCP 62078 via mDNS + local pairing record.
    wifi::connect_wifi_provider(udid).await.with_context(|| match udid {
        Some(target) => format!("device '{target}' not found on usbmuxd, direct USB (rusbmux), or Wi-Fi"),
        None => "no iOS device connected over USB (usbmuxd/rusbmux) or Wi-Fi".to_string(),
    })
}

/// Build a Wi-Fi / Network-only `idevice` provider (preferring `usbmuxd` Network, then direct `TcpProvider`).
pub async fn connect_network_provider(
    udid: Option<&str>,
) -> Result<(DiscoveredDevice, Box<dyn IdeviceProvider>)> {
    if let Ok(mut muxer) = UsbmuxdConnection::default().await
        && let Ok(devs) = muxer.get_devices().await
    {
        let net_dev = devs
            .into_iter()
            .filter(|d| matches!(d.connection_type, Connection::Network(_)))
            .find(|d| udid.is_none_or(|t| d.udid.eq_ignore_ascii_case(t)));
        if let Some(dev) = net_dev {
            let info = DiscoveredDevice {
                udid: dev.udid.clone(),
                device_id: dev.device_id,
                transport: TransportKind::Network,
            };
            let provider = dev.to_provider(idevice::usbmuxd::UsbmuxdAddr::default(), "litunes");
            return Ok((info, Box::new(provider)));
        }
    }
    wifi::connect_wifi_provider_without_heartbeat(udid).await
}

/// Keep a Wi-Fi (Network) device session alive using `com.apple.mobile.heartbeat` (`Marco` ↔ `Polo`).
pub async fn run_wifi_heartbeat(udid: Option<&str>) -> Result<()> {
    use idevice::heartbeat::HeartbeatClient;
    if let Some(u) = udid
        && wifi::has_active_process_heartbeat(u)
    {
        // Process-wide Wi-Fi heartbeat is already active for this UDID; wait passively while it lives
        // so we never open a second competing heartbeat connection to iOS lockdownd.
        while wifi::has_active_process_heartbeat(u) {
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        }
    }
    let (dev, provider) = connect_network_provider(udid).await?;
    if wifi::has_active_process_heartbeat(&dev.udid) {
        while wifi::has_active_process_heartbeat(&dev.udid) {
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        }
        return Ok(());
    }
    let mut hb = HeartbeatClient::connect(&*provider)
        .await
        .context("connecting com.apple.mobile.heartbeat")?;
    let mut interval = 15u64;
    let mut consecutive_failures = 0u8;
    loop {
        match hb.get_marco(interval).await {
            Ok(next) => {
                consecutive_failures = 0;
                hb.send_polo().await.context("sending heartbeat Polo")?;
                if next == 0 {
                    break;
                }
                interval = next.saturating_add(5).clamp(10, 60);
            }
            Err(e) => {
                consecutive_failures += 1;
                if consecutive_failures >= 3 {
                    return Err(anyhow::Error::from(e).context("heartbeat Marco failed 3 times"));
                }
                tokio::time::sleep(std::time::Duration::from_millis(
                    500 * u64::from(consecutive_failures),
                ))
                .await;
            }
        }
    }
    Ok(())
}

/// Read basic lockdownd properties for a connected device (`0. Home`).
pub async fn read_device_summary(udid: Option<&str>) -> Result<DeviceSummary> {
    let (dev, provider) = connect_provider(udid).await?;
    let mut lockdown = LockdownClient::connect(&*provider)
        .await
        .context("connecting to lockdownd")?;
    lockdown
        .start_session(&provider.get_pairing_file().await.context("reading pairing record")?)
        .await
        .context("starting lockdown session")?;

    let get_str = |v: Option<plist::Value>| -> String {
        v.and_then(|val| val.into_string()).unwrap_or_default()
    };

    let device_name = get_str(lockdown.get_value(Some("DeviceName"), None).await.ok());
    let product_type = get_str(lockdown.get_value(Some("ProductType"), None).await.ok());
    let device_class = get_str(lockdown.get_value(Some("DeviceClass"), None).await.ok());
    let activation_state = get_str(lockdown.get_value(Some("ActivationState"), None).await.ok());
    let product_version = get_str(lockdown.get_value(Some("ProductVersion"), None).await.ok());
    let build_version = get_str(lockdown.get_value(Some("BuildVersion"), None).await.ok());
    let serial_number = get_str(lockdown.get_value(Some("SerialNumber"), None).await.ok());
    let hardware_model = get_str(lockdown.get_value(Some("HardwareModel"), None).await.ok());
    let hardware_platform = get_str(lockdown.get_value(Some("HardwarePlatform"), None).await.ok());
    let cpu_architecture = get_str(lockdown.get_value(Some("CPUArchitecture"), None).await.ok());
    let developer_mode = lockdown
        .get_value(Some("DeveloperModeStatus"), Some("com.apple.security.mac.amfi"))
        .await
        .ok()
        .and_then(|v| v.as_boolean());
    let wifi_address = lockdown
        .get_value(Some("WiFiAddress"), None)
        .await
        .ok()
        .and_then(|v| v.into_string());

    let model_name = product_type_to_model_name(&product_type).to_string();
    let cpu_name = hardware_platform_to_cpu(&hardware_platform).to_string();

    Ok(DeviceSummary {
        udid: dev.udid,
        transport: dev.transport,
        device_name,
        product_type,
        model_name,
        device_class,
        activation_state,
        product_version,
        build_version,
        serial_number,
        hardware_model,
        hardware_platform,
        cpu_name,
        cpu_architecture,
        developer_mode,
        wifi_address,
    })
}

/// Sanitize a track, album, artist, or document name so it is safe on both POSIX and Windows NTFS.
pub fn sanitize_filename(s: &str, fallback: &str) -> String {
    let cleaned: String = s
        .chars()
        .filter(|&c| !c.is_control())
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            _ => c,
        })
        .collect();
    let trimmed = cleaned.trim().trim_end_matches(['.', ' ']);
    if trimmed.is_empty() {
        return fallback.to_string();
    }
    let stem = trimmed.split('.').next().unwrap_or(trimmed).to_ascii_uppercase();
    let is_reserved = matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL"
            | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9"
            | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
    );
    if is_reserved {
        format!("_{trimmed}")
    } else {
        trimmed.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DiscoveredDevice, TransportKind, dedupe_devices, hardware_platform_to_cpu,
        product_type_to_model_name, sanitize_filename,
    };

    #[test]
    fn dedupe_devices_prefers_usb_over_network() {
        let out = dedupe_devices(vec![
            DiscoveredDevice {
                udid: "00008130-001679E9340A001C".to_string(),
                device_id: 0,
                transport: TransportKind::Network,
            },
            DiscoveredDevice {
                udid: "00008130-001679e9340a001c".to_string(),
                device_id: 5,
                transport: TransportKind::Usb,
            },
            DiscoveredDevice {
                udid: "OTHER-UDID".to_string(),
                device_id: 0,
                transport: TransportKind::Network,
            },
        ]);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].transport, TransportKind::Usb);
        assert_eq!(out[0].device_id, 5);
        assert_eq!(out[1].udid, "OTHER-UDID");
        assert_eq!(out[1].transport, TransportKind::Network);
    }

    #[test]
    fn sanitize_filename_replaces_windows_illegal_and_reserved() {
        assert_eq!(sanitize_filename("AC/DC: Live?*", "Unknown"), "AC_DC_ Live__");
        assert_eq!(sanitize_filename("foo... ", "Unknown"), "foo");
        assert_eq!(sanitize_filename("CON", "Unknown"), "_CON");
        assert_eq!(sanitize_filename("nul.txt", "Unknown"), "_nul.txt");
        assert_eq!(sanitize_filename("   ", "Unknown"), "Unknown");
    }

    #[test]
    fn product_type_covers_iphone_ipad_and_ipod() {
        assert_eq!(product_type_to_model_name("iPhone19,2"), "iPhone 18 Pro");
        assert_eq!(product_type_to_model_name("iPhone19,7"), "iPhone 18 Pro Max");
        assert_eq!(product_type_to_model_name(" iPhone18,4 "), "iPhone Air");
        assert_eq!(
            product_type_to_model_name("iPad17,4"),
            "iPad Pro 13-inch (M5) (Wi-Fi + Cellular)"
        );
        assert_eq!(
            product_type_to_model_name("iPad16,9"),
            "iPad Air 11-inch (M4) (Wi-Fi + Cellular)"
        );
        assert_eq!(
            product_type_to_model_name("iPad19,2"),
            "iPad mini (A20 Pro) (Wi-Fi + Cellular)"
        );
        assert_eq!(product_type_to_model_name("iPod9,1"), "iPod touch (7th gen)");
        assert_eq!(product_type_to_model_name("unknown"), "Apple iOS Device");
    }

    #[test]
    fn hardware_platform_covers_legacy_and_current_socs() {
        assert_eq!(hardware_platform_to_cpu("s5l8930"), "Apple A4");
        assert_eq!(hardware_platform_to_cpu("t8010"), "Apple A10 Fusion");
        assert_eq!(hardware_platform_to_cpu("t8142"), "Apple M5");
        assert_eq!(hardware_platform_to_cpu("T8160"), "Apple A20 Pro");
        assert_eq!(hardware_platform_to_cpu(" t8150 "), "Apple A19 / A19 Pro");
        assert_eq!(hardware_platform_to_cpu("unknown"), "Apple Silicon");
    }
}
