//! UI-agnostic core models, navigation layout, JSON response envelopes,
//! and USB/Wi-Fi iPhone discovery for LiTunes.

use anyhow::{Context, Result};
use idevice::{
    IdeviceService,
    lockdown::LockdownClient,
    provider::IdeviceProvider,
    usbmuxd::{Connection, UsbmuxdConnection},
};
use serde::{Deserialize, Serialize};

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
            SidebarItem::new("pim", "Contacts / Calendar / Reminders"),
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

/// Map Apple `ProductType` identifier (up to iPhone 17 Air / 17 Pro Max) to marketing model name.
pub fn product_type_to_model_name(product_type: &str) -> &'static str {
    match product_type {
        "iPhone10,1" | "iPhone10,4" => "iPhone 8",
        "iPhone10,2" | "iPhone10,5" => "iPhone 8 Plus",
        "iPhone10,3" | "iPhone10,6" => "iPhone X",
        "iPhone11,2" => "iPhone XS",
        "iPhone11,4" | "iPhone11,6" => "iPhone XS Max",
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
        "iPhone18,4" => "iPhone 17 Air",
        _ => "Apple iOS Device",
    }
}

/// Map Apple `HardwarePlatform` SoC code to human-readable Apple Silicon CPU name.
pub fn hardware_platform_to_cpu(platform: &str) -> &'static str {
    match platform {
        "t8015" => "Apple A11 Bionic",
        "t8020" => "Apple A12 Bionic",
        "t8027" => "Apple A12X / A12Z Bionic",
        "t8030" => "Apple A13 Bionic",
        "t8101" => "Apple A14 Bionic",
        "t8103" => "Apple M1",
        "t8110" => "Apple A15 Bionic",
        "t8112" => "Apple M2",
        "t8120" => "Apple A16 Bionic",
        "t8122" => "Apple M3",
        "t8130" => "Apple A17 Pro",
        "t8132" => "Apple M4",
        "t8140" => "Apple A18 / A18 Pro",
        "t8150" => "Apple A19 / A19 Pro",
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

/// Discover all devices currently visible to `usbmuxd`.
pub async fn list_devices() -> Result<Vec<DiscoveredDevice>> {
    let mut muxer = UsbmuxdConnection::default()
        .await
        .context("connecting to usbmuxd")?;
    let devs = muxer.get_devices().await.context("listing usbmuxd devices")?;
    let mut out = Vec::with_capacity(devs.len());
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
    Ok(out)
}

/// Build an `idevice` provider for the specified UDID (or the first connected device).
pub async fn connect_provider(udid: Option<&str>) -> Result<(DiscoveredDevice, Box<dyn IdeviceProvider>)> {
    let mut muxer = UsbmuxdConnection::default()
        .await
        .context("connecting to usbmuxd")?;
    let mut devs = muxer.get_devices().await.context("listing usbmuxd devices")?;
    // Prefer USB transport over Network when the same device is reachable on both.
    devs.sort_by_key(|d| usize::from(!matches!(d.connection_type, Connection::Usb)));
    let dev = match udid {
        Some(target) => devs
            .into_iter()
            .find(|d| d.udid.eq_ignore_ascii_case(target))
            .with_context(|| format!("device '{target}' not found on usbmuxd"))?,
        None => devs
            .into_iter()
            .next()
            .context("no iPhone connected to usbmuxd")?,
    };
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
    Ok((info, Box::new(provider)))
}

/// Keep a Wi-Fi (Network) device session alive using `com.apple.mobile.heartbeat` (`Marco` ↔ `Polo`).
pub async fn run_wifi_heartbeat(udid: Option<&str>) -> Result<()> {
    use idevice::{IdeviceService, heartbeat::HeartbeatClient};
    let (dev, provider) = connect_provider(udid).await?;
    if dev.transport != TransportKind::Network {
        return Ok(());
    }
    let mut hb = HeartbeatClient::connect(&*provider)
        .await
        .context("connecting com.apple.mobile.heartbeat")?;
    loop {
        let interval = hb.get_marco(10).await.unwrap_or(10);
        hb.send_polo().await.context("sending heartbeat Polo")?;
        if interval == 0 {
            break;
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
    use super::sanitize_filename;

    #[test]
    fn sanitize_filename_replaces_windows_illegal_and_reserved() {
        assert_eq!(sanitize_filename("AC/DC: Live?*", "Unknown"), "AC_DC_ Live__");
        assert_eq!(sanitize_filename("foo... ", "Unknown"), "foo");
        assert_eq!(sanitize_filename("CON", "Unknown"), "_CON");
        assert_eq!(sanitize_filename("nul.txt", "Unknown"), "_nul.txt");
        assert_eq!(sanitize_filename("   ", "Unknown"), "Unknown");
    }
}
