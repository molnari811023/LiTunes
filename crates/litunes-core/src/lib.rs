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
        ];
        const SERVICE: &[SidebarItem] = &[
            SidebarItem::new("info", "Device Info & Battery"),
            SidebarItem::new("storage", "Storage & Diagnostics"),
            SidebarItem::new("springboard", "SpringBoard & Lockwatch"),
            SidebarItem::new("logs", "Syslog & Crashlogs"),
            SidebarItem::new("backup", "Backup, Export & Restore"),
            SidebarItem::new("firmware", "Firmware / IPSW / DFU"),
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
    pub product_version: String,
    pub build_version: String,
    pub serial_number: String,
    pub hardware_model: String,
    pub wifi_address: Option<String>,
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
    let devs = muxer.get_devices().await.context("listing usbmuxd devices")?;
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
    let product_version = get_str(lockdown.get_value(Some("ProductVersion"), None).await.ok());
    let build_version = get_str(lockdown.get_value(Some("BuildVersion"), None).await.ok());
    let serial_number = get_str(lockdown.get_value(Some("SerialNumber"), None).await.ok());
    let hardware_model = get_str(lockdown.get_value(Some("HardwareModel"), None).await.ok());
    let wifi_address = lockdown
        .get_value(Some("WiFiAddress"), None)
        .await
        .ok()
        .and_then(|v| v.into_string());

    Ok(DeviceSummary {
        udid: dev.udid,
        transport: dev.transport,
        device_name,
        product_type,
        product_version,
        build_version,
        serial_number,
        hardware_model,
        wifi_address,
    })
}
