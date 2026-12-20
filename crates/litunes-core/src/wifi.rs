// SPDX-License-Identifier: GPL-3.0-or-later
//! Direct Wi-Fi (mDNS + TCP 62078 `lockdownd`) discovery and provider support.
//!
//! Stock Linux `usbmuxd` 1.1.1 does not advertise Wi-Fi / Network devices.
//! This module discovers paired iOS devices directly over mDNS (`_apple-mobdev2._tcp.local.`),
//! probes `lockdownd` on TCP port 62078 for `WiFiAddress` / `DeviceName` / `ProductType`,
//! matches a local pairing record in `/var/lib/lockdown`, and connects via `idevice::provider::TcpProvider`.

use std::{
    collections::{HashMap, HashSet},
    net::IpAddr,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

use anyhow::{Result, bail};
use idevice::{
    IdeviceError, IdeviceService,
    heartbeat::HeartbeatClient,
    lockdown::LockdownClient,
    pairing_file::PairingFile,
    provider::{IdeviceProvider, TcpProvider},
};
use mdns_sd::{ServiceDaemon, ServiceEvent};
use serde::Serialize;
use tokio::process::Command;

use crate::{DiscoveredDevice, TransportKind};

pub const APPLE_MOBDEV2_SERVICE: &str = "_apple-mobdev2._tcp.local.";
pub const LOCKDOWN_PORT: u16 = 62078;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WifiSource {
    Mdns,
    Avahi,
    Manual,
}

#[derive(Clone, Debug, Serialize)]
pub struct WifiEndpoint {
    pub udid: Option<String>,
    pub addr: IpAddr,
    pub mac: Option<String>,
    pub device_name: Option<String>,
    pub product_type: Option<String>,
    pub pairing_path: Option<PathBuf>,
    pub source: WifiSource,
}

#[derive(Clone, Debug)]
pub struct PairingCandidate {
    pub udid: String,
    pub path: PathBuf,
    pub pairing_file: PairingFile,
}

#[derive(Clone, Debug, Serialize)]
pub struct LockdownDirStatus {
    pub path: PathBuf,
    pub readable: bool,
    pub pairing_records: usize,
}

/// Resolve the system lockdown pairing directory (respecting `USBMUXD_PAIRING_FILES_LOCATION`).
pub fn lockdown_dir() -> PathBuf {
    if let Ok(val) = std::env::var("USBMUXD_PAIRING_FILES_LOCATION") {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    #[cfg(target_os = "macos")]
    {
        PathBuf::from("/var/db/lockdown")
    }
    #[cfg(target_os = "windows")]
    {
        PathBuf::from(r"C:\ProgramData\Apple\Lockdown")
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        PathBuf::from("/var/lib/lockdown")
    }
}

/// Normalize a MAC address to lowercase 12-hex-digit form (strips `:`, `-`, whitespace).
pub fn normalize_mac(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_hexdigit())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Unescape Avahi decimal `\DDD` escapes (e.g. `\058` -> `:`, `\064` -> `@`).
pub fn unescape_avahi_label(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 3 < bytes.len() {
            let d1 = bytes[i + 1];
            let d2 = bytes[i + 2];
            let d3 = bytes[i + 3];
            if d1.is_ascii_digit() && d2.is_ascii_digit() && d3.is_ascii_digit() {
                let val = (d1 - b'0') as u16 * 100 + (d2 - b'0') as u16 * 10 + (d3 - b'0') as u16;
                if val <= 255 {
                    out.push(val as u8 as char);
                    i += 4;
                    continue;
                }
            }
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out
}

/// Extract a Wi-Fi MAC prefix from an `_apple-mobdev2._tcp` instance name (e.g. `4e:ca:e4:e8:08:d7@fe80::...`).
pub fn extract_mac_from_instance(instance: &str) -> Option<String> {
    let unescaped = unescape_avahi_label(instance);
    let prefix = unescaped.split('@').next().unwrap_or(&unescaped);
    let norm = normalize_mac(prefix);
    if norm.len() == 12 {
        Some(format!(
            "{}:{}:{}:{}:{}:{}",
            &norm[0..2],
            &norm[2..4],
            &norm[4..6],
            &norm[6..8],
            &norm[8..10],
            &norm[10..12]
        ))
    } else {
        None
    }
}

/// Inspect lockdown pairing directory readability and record count (anonymized for `litunes doctor`).
pub fn inspect_lockdown_dir() -> LockdownDirStatus {
    let path = lockdown_dir();
    let Ok(entries) = std::fs::read_dir(&path) else {
        return LockdownDirStatus {
            path,
            readable: false,
            pairing_records: 0,
        };
    };
    let mut count = 0usize;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) == Some("plist")
            && p.file_name().and_then(|n| n.to_str()) != Some("SystemConfiguration.plist")
        {
            count += 1;
        }
    }
    LockdownDirStatus {
        path,
        readable: true,
        pairing_records: count,
    }
}

/// Read all valid pairing `.plist` files from the lockdown directory.
pub fn discover_pairing_candidates() -> Vec<PairingCandidate> {
    discover_pairing_candidates_in(&lockdown_dir())
}

fn discover_pairing_candidates_in(dir: &Path) -> Vec<PairingCandidate> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("plist") {
            continue;
        }
        let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if fname.eq_ignore_ascii_case("SystemConfiguration.plist") {
            continue;
        }
        let Some(udid) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if let Ok(pairing_file) = PairingFile::read_from_file(&path) {
            out.push(PairingCandidate {
                udid: udid.to_string(),
                path,
                pairing_file,
            });
        }
    }
    out
}

/// Parse one resolved `avahi-browse -rtp _apple-mobdev2._tcp` line (`=;<iface>;<proto>;<instance>;...`).
pub fn parse_avahi_resolved_line(line: &str) -> Option<(IpAddr, Option<String>)> {
    if !line.starts_with("=;") {
        return None;
    }
    let parts: Vec<&str> = line.split(';').collect();
    if parts.len() < 8 {
        return None;
    }
    let instance = parts[3];
    let ip_str = parts[7];
    let addr: IpAddr = ip_str.parse().ok()?;
    if addr.is_loopback() {
        return None;
    }
    let mac = extract_mac_from_instance(instance);
    Some((addr, mac))
}

#[derive(Clone, Debug)]
struct RawDiscoveredHost {
    addr: IpAddr,
    mac: Option<String>,
    source: WifiSource,
}

fn browse_mdns_sync(timeout: Duration) -> Vec<RawDiscoveredHost> {
    let mut found: HashMap<IpAddr, RawDiscoveredHost> = HashMap::new();
    let Ok(daemon) = ServiceDaemon::new() else {
        return Vec::new();
    };
    let Ok(rx) = daemon.browse(APPLE_MOBDEV2_SERVICE) else {
        let _ = daemon.shutdown();
        return Vec::new();
    };
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let wait = remaining.min(Duration::from_millis(120));
        match rx.recv_timeout(wait) {
            Ok(ServiceEvent::ServiceResolved(info)) => {
                let mac = extract_mac_from_instance(info.get_fullname());
                let mut addrs: Vec<IpAddr> = info
                    .get_addresses()
                    .iter()
                    .copied()
                    .filter(|a| !a.is_loopback())
                    .collect();
                // Prefer IPv4 over IPv6 when both are advertised for the same service.
                addrs.sort_by_key(|a| usize::from(!a.is_ipv4()));
                if let Some(addr) = addrs.into_iter().next() {
                    found.entry(addr).or_insert(RawDiscoveredHost {
                        addr,
                        mac,
                        source: WifiSource::Mdns,
                    });
                }
            }
            Ok(_) => {}
            Err(_) => {
                if !found.is_empty() && Instant::now() + Duration::from_millis(400) >= deadline {
                    break;
                }
            }
        }
    }
    let _ = daemon.shutdown();
    found.into_values().collect()
}

async fn browse_avahi_fallback() -> Vec<RawDiscoveredHost> {
    let mut cmd = Command::new("avahi-browse");
    cmd.args(["-rtp", "_apple-mobdev2._tcp"])
        .kill_on_drop(true);
    let Ok(Ok(out)) = tokio::time::timeout(Duration::from_millis(1800), cmd.output()).await else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut found: HashMap<IpAddr, RawDiscoveredHost> = HashMap::new();
    for line in stdout.lines() {
        if let Some((addr, mac)) = parse_avahi_resolved_line(line) {
            found.entry(addr).or_insert(RawDiscoveredHost {
                addr,
                mac,
                source: WifiSource::Avahi,
            });
        }
    }
    found.into_values().collect()
}

#[derive(Clone, Debug, Default)]
struct LockdownProbe {
    udid: Option<String>,
    mac: Option<String>,
    device_name: Option<String>,
    product_type: Option<String>,
}

async fn probe_lockdown_unpaired(addr: IpAddr, sample_pairing: Option<&PairingFile>) -> Option<LockdownProbe> {
    // LockdownClient::connect only opens TCP 62078; pairing_file is not sent unless start_session is called.
    let pairing_file = sample_pairing?.clone();
    let provider = TcpProvider {
        addr,
        scope_id: None,
        pairing_file,
        label: "litunes".to_string(),
    };
    let mut lockdown = tokio::time::timeout(
        Duration::from_secs(2),
        LockdownClient::connect(&provider),
    )
    .await
    .ok()?
    .ok()?;

    let get_str = |v: Option<plist::Value>| -> Option<String> {
        v.and_then(|val| val.into_string()).filter(|s| !s.is_empty())
    };
    let udid = get_str(
        tokio::time::timeout(Duration::from_secs(1), lockdown.get_value(Some("UniqueDeviceID"), None))
            .await
            .ok()
            .and_then(|r| r.ok()),
    );
    let mac = get_str(
        tokio::time::timeout(Duration::from_secs(1), lockdown.get_value(Some("WiFiAddress"), None))
            .await
            .ok()
            .and_then(|r| r.ok()),
    );
    let device_name = get_str(
        tokio::time::timeout(Duration::from_secs(1), lockdown.get_value(Some("DeviceName"), None))
            .await
            .ok()
            .and_then(|r| r.ok()),
    );
    let product_type = get_str(
        tokio::time::timeout(Duration::from_secs(1), lockdown.get_value(Some("ProductType"), None))
            .await
            .ok()
            .and_then(|r| r.ok()),
    );

    Some(LockdownProbe {
        udid,
        mac,
        device_name,
        product_type,
    })
}

/// Discover Wi-Fi iOS endpoints via mDNS (`_apple-mobdev2._tcp.local.`), Avahi fallback,
/// or `LITUNES_WIFI_HOST`, and enrich them with lockdown metadata and matching pairing records.
pub async fn browse_wifi_endpoints() -> Result<Vec<WifiEndpoint>> {
    let mut hosts: HashMap<IpAddr, RawDiscoveredHost> = HashMap::new();

    if let Ok(manual) = std::env::var("LITUNES_WIFI_HOST") {
        for token in manual.split([',', ' ']).filter(|s| !s.is_empty()) {
            if let Ok(addr) = token.trim().parse::<IpAddr>() {
                hosts.entry(addr).or_insert(RawDiscoveredHost {
                    addr,
                    mac: None,
                    source: WifiSource::Manual,
                });
            }
        }
    }

    // Run pure-Rust mDNS browse on a blocking thread (short 1.2s window).
    let mdns_hosts = tokio::task::spawn_blocking(|| browse_mdns_sync(Duration::from_millis(1200)))
        .await
        .unwrap_or_default();
    for h in mdns_hosts {
        hosts.entry(h.addr).or_insert(h);
    }

    // Fallback to `avahi-browse` on Linux if mDNS-SD found nothing (e.g. port 5353 contention).
    #[cfg(target_os = "linux")]
    if hosts.is_empty() {
        for h in browse_avahi_fallback().await {
            hosts.entry(h.addr).or_insert(h);
        }
    }

    let candidates = discover_pairing_candidates();
    let sample_pairing = candidates.first().map(|c| &c.pairing_file);

    let mut endpoints = Vec::with_capacity(hosts.len());
    let mut seen_udids: HashSet<String> = HashSet::new();

    for host in hosts.into_values() {
        let probe = probe_lockdown_unpaired(host.addr, sample_pairing)
            .await
            .unwrap_or_default();
        let mac = probe.mac.or(host.mac);
        let mac_norm = mac.as_deref().map(normalize_mac);

        // Match pairing record by probed UDID first, then by normalized Wi-Fi MAC.
        let matched = probe
            .udid
            .as_deref()
            .and_then(|u| candidates.iter().find(|c| c.udid.eq_ignore_ascii_case(u)))
            .or_else(|| {
                let target_mac = mac_norm.as_deref()?;
                candidates
                    .iter()
                    .find(|c| normalize_mac(&c.pairing_file.wifi_mac_address) == target_mac)
            })
            .or_else(|| {
                if candidates.len() == 1 {
                    candidates.first()
                } else {
                    None
                }
            });

        let udid = probe.udid.or_else(|| matched.map(|c| c.udid.clone()));
        if let Some(ref u) = udid
            && !seen_udids.insert(u.to_ascii_lowercase())
        {
            continue;
        }
        endpoints.push(WifiEndpoint {
            udid,
            addr: host.addr,
            mac,
            device_name: probe.device_name,
            product_type: probe.product_type,
            pairing_path: matched.map(|c| c.path.clone()),
            source: host.source,
        });
    }

    Ok(endpoints)
}

/// Connect directly over Wi-Fi (TCP 62078) using `TcpProvider` and local pairing records,
/// trying MAC-prioritized candidates with `InvalidHostID` fallback.
pub async fn connect_wifi_provider(
    requested_udid: Option<&str>,
) -> Result<(DiscoveredDevice, Box<dyn IdeviceProvider>)> {
    connect_wifi_provider_inner(requested_udid, true).await
}

/// Connect directly over Wi-Fi without spawning the process-wide background heartbeat
/// (used by `run_wifi_heartbeat` so it does not open two competing heartbeat sessions).
pub(crate) async fn connect_wifi_provider_without_heartbeat(
    requested_udid: Option<&str>,
) -> Result<(DiscoveredDevice, Box<dyn IdeviceProvider>)> {
    connect_wifi_provider_inner(requested_udid, false).await
}

async fn connect_wifi_provider_inner(
    requested_udid: Option<&str>,
    start_heartbeat: bool,
) -> Result<(DiscoveredDevice, Box<dyn IdeviceProvider>)> {
    let endpoints = browse_wifi_endpoints().await?;
    if endpoints.is_empty() {
        bail!(
            "no Wi-Fi iOS devices discovered via mDNS (_apple-mobdev2._tcp); ensure Wi-Fi Sync is enabled and both devices share the same network"
        );
    }

    let candidates = discover_pairing_candidates();
    if candidates.is_empty() {
        let dir = lockdown_dir();
        bail!(
            "no readable pairing records found in {} (pair the iPhone over USB first and verify directory permissions)",
            dir.display()
        );
    }

    // Filter/prioritize endpoints when a specific UDID was requested.
    let mut ordered_endpoints = endpoints;
    if let Some(target) = requested_udid {
        ordered_endpoints.sort_by_key(|ep| {
            usize::from(
                !ep.udid
                    .as_deref()
                    .is_some_and(|u| u.eq_ignore_ascii_case(target)),
            )
        });
    }

    let mut last_err: Option<String> = None;

    for ep in ordered_endpoints {
        let ep_mac_norm = ep.mac.as_deref().map(normalize_mac);
        let mut ordered_candidates = candidates.clone();
        ordered_candidates.sort_by_key(|c| {
            let udid_match = requested_udid
                .or(ep.udid.as_deref())
                .is_some_and(|u| c.udid.eq_ignore_ascii_case(u));
            let mac_match = ep_mac_norm
                .as_deref()
                .is_some_and(|m| !m.is_empty() && normalize_mac(&c.pairing_file.wifi_mac_address) == m);
            match (udid_match, mac_match) {
                (true, true) => 0usize,
                (true, false) => 1usize,
                (false, true) => 2usize,
                (false, false) => 3usize,
            }
        });

        for cand in ordered_candidates {
            if let Some(target) = requested_udid
                && !cand.udid.eq_ignore_ascii_case(target)
                && ordered_candidates_has_udid(&candidates, target)
            {
                continue;
            }
            let provider = TcpProvider {
                addr: ep.addr,
                scope_id: None,
                pairing_file: cand.pairing_file.clone(),
                label: "litunes".to_string(),
            };
            let verify = tokio::time::timeout(Duration::from_secs(3), async {
                let mut lockdown = LockdownClient::connect(&provider).await?;
                lockdown.start_session(&cand.pairing_file).await?;
                let actual_udid = lockdown
                    .get_value(Some("UniqueDeviceID"), None)
                    .await
                    .ok()
                    .and_then(|v| v.into_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| cand.udid.clone());
                Ok::<String, IdeviceError>(actual_udid)
            })
            .await;

            match verify {
                Ok(Ok(actual_udid)) => {
                    if let Some(target) = requested_udid
                        && !actual_udid.eq_ignore_ascii_case(target)
                    {
                        continue;
                    }
                    if start_heartbeat {
                        ensure_process_wifi_heartbeat(&actual_udid, &provider).await;
                    }
                    let info = DiscoveredDevice {
                        udid: actual_udid,
                        device_id: 0,
                        transport: TransportKind::Network,
                    };
                    return Ok((info, Box::new(provider)));
                }
                Ok(Err(IdeviceError::InvalidHostID)) => {
                    last_err = Some(format!(
                        "InvalidHostID on {} with pairing {}",
                        ep.addr,
                        cand.path.display()
                    ));
                    continue;
                }
                Ok(Err(e)) => {
                    last_err = Some(format!("TCP 62078 error on {}: {e}", ep.addr));
                    break;
                }
                Err(_) => {
                    last_err = Some(format!("timeout connecting to {}:{}", ep.addr, LOCKDOWN_PORT));
                    break;
                }
            }
        }
    }

    bail!(
        "could not establish Wi-Fi lockdown session ({})",
        last_err.unwrap_or_else(|| "no matching pairing record".into())
    )
}

fn ordered_candidates_has_udid(candidates: &[PairingCandidate], udid: &str) -> bool {
    candidates.iter().any(|c| c.udid.eq_ignore_ascii_case(udid))
}

/// Track UDIDs that already have an active heartbeat (either process-wide or TUI-supervised)
/// so we never open two competing `com.apple.mobile.heartbeat` connections to the same iPhone.
pub(crate) fn heartbeat_registry() -> &'static Mutex<HashMap<String, tokio::task::JoinHandle<()>>> {
    static TASKS: OnceLock<Mutex<HashMap<String, tokio::task::JoinHandle<()>>>> = OnceLock::new();
    TASKS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn has_active_process_heartbeat(udid: &str) -> bool {
    let key = udid.to_ascii_lowercase();
    if let Ok(guard) = heartbeat_registry().lock()
        && let Some(h) = guard.get(&key)
        && !h.is_finished()
    {
        return true;
    }
    false
}

fn heartbeat_locks() -> &'static Mutex<HashMap<String, std::sync::Arc<tokio::sync::Mutex<()>>>> {
    static LOCKS: OnceLock<Mutex<HashMap<String, std::sync::Arc<tokio::sync::Mutex<()>>>>> =
        OnceLock::new();
    LOCKS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Ensure a single `com.apple.mobile.heartbeat` background session is active in this process
/// for a Wi-Fi device. iOS drops secondary Wi-Fi services (`afc`, `installation_proxy`, etc.)
/// unless a heartbeat connection is held open.
async fn ensure_process_wifi_heartbeat(udid: &str, provider: &TcpProvider) {
    if has_active_process_heartbeat(udid) {
        return;
    }
    let key = udid.to_ascii_lowercase();

    // Serialize connect + spawn + insert per UDID so concurrent callers never race.
    let udid_lock = {
        let Ok(mut locks) = heartbeat_locks().lock() else {
            return;
        };
        locks
            .entry(key.clone())
            .or_insert_with(|| std::sync::Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    };
    let _permit = udid_lock.lock().await;

    if has_active_process_heartbeat(udid) {
        return;
    }

    // Establish the heartbeat connection before returning so the very next service start sees it.
    let hb_res = tokio::time::timeout(
        Duration::from_secs(3),
        HeartbeatClient::connect(provider),
    )
    .await;
    let Ok(Ok(mut hb)) = hb_res else {
        return;
    };

    let handle = tokio::spawn(async move {
        let mut interval = 15u64;
        loop {
            match hb.get_marco(interval).await {
                Ok(next) => {
                    if hb.send_polo().await.is_err() || next == 0 {
                        break;
                    }
                    interval = next.saturating_add(5).clamp(10, 60);
                }
                Err(_) => break,
            }
        }
    });

    if let Ok(mut guard) = heartbeat_registry().lock() {
        guard.retain(|_, h| !h.is_finished());
        guard.insert(key, handle);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_mac_strips_separators_and_lowercases() {
        assert_eq!(normalize_mac("4E:CA:E4:E8:08:D7"), "4ecae4e808d7");
        assert_eq!(normalize_mac("4e-ca-e4-e8-08-d7"), "4ecae4e808d7");
        assert_eq!(normalize_mac("  AA:BB:CC:DD:EE:FF "), "aabbccddeeff");
    }

    #[test]
    fn unescape_avahi_and_extract_mac_from_instance() {
        let raw = r"4e\058ca\058e4\058e8\05808\058d7\064fe80\058\0584cca-supportsRP-26";
        assert_eq!(
            extract_mac_from_instance(raw).as_deref(),
            Some("4e:ca:e4:e8:08:d7")
        );
        assert_eq!(
            extract_mac_from_instance("AA:BB:CC:DD:EE:FF@fe80::1").as_deref(),
            Some("aa:bb:cc:dd:ee:ff")
        );
        assert_eq!(extract_mac_from_instance("not-a-mac"), None);
    }

    #[test]
    fn parse_avahi_resolved_line_extracts_ip_and_mac() {
        let line = r#"=;wlan0;IPv4;4e\058ca\058e4\058e8\05808\058d7\064fe80\058\0584cca;_apple-mobdev2._tcp;local;iPhone.local;172.20.10.1;32498;"identifier=ABC""#;
        let (ip, mac) = parse_avahi_resolved_line(line).expect("should parse");
        assert_eq!(ip.to_string(), "172.20.10.1");
        assert_eq!(mac.as_deref(), Some("4e:ca:e4:e8:08:d7"));
        assert!(parse_avahi_resolved_line("+;wlan0;IPv4;foo;_apple-mobdev2._tcp;local").is_none());
    }
}
