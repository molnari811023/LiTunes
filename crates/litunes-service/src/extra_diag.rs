//! Additional native diagnostics: pair-check, USB cable/charger info,
//! Photos.sqlite gallery summary, lockwatch, and read-only `test-all`.

use crate::{
    PreviewMode, capture_syslog, crashlogs, preview_wallpaper, read_battery, read_device_date,
    read_icon_layout, read_storage,
};
use anyhow::{Context, Result};
use idevice::{
    IdeviceError, IdeviceService,
    afc::{AfcClient, errors::AfcError, opcode::AfcFopenMode},
    diagnostics_relay::DiagnosticsRelayClient,
    lockdown::LockdownClient,
    syslog_relay::SyslogRelayClient,
};
use litunes_core::{connect_provider, read_device_summary};
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use std::{
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::time::timeout;

#[derive(Clone, Debug, Serialize)]
pub struct PairCheckReport {
    pub udid: String,
    pub paired: bool,
    pub message: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct CableInfo {
    pub external_connected: Option<bool>,
    pub is_charging: Option<bool>,
    pub watts: Option<i64>,
    pub current_ma: Option<i64>,
    pub voltage_mv: Option<i64>,
    pub instant_amperage_ma: Option<i64>,
    pub fast_charge_mfi: Option<bool>,
    pub usb_speed_hint: Option<String>,
    pub description: Option<String>,
    pub adapter_family: Option<i64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct JailbreakStatus {
    pub jailbroken: bool,
    pub afc2_available: bool,
    pub bin_accessible: bool,
    pub detail: String,
}

/// Decode unsigned 16-bit two's complement battery `InstantAmperage` values into signed mA.
pub fn decode_signed_ma(raw: i64) -> i64 {
    if (32_768..=65_535).contains(&raw) {
        raw - 65_536
    } else {
        raw
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct GalleryAlbumInfo {
    pub title: String,
    pub count: i64,
    pub kind: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct GallerySummary {
    pub total_assets: i64,
    pub album_count: usize,
    pub albums: Vec<GalleryAlbumInfo>,
}

#[derive(Clone, Debug, Serialize)]
pub struct LockwatchEvent {
    pub state: String,
    pub preview_output: Option<String>,
    pub preview_bytes: Option<usize>,
    pub raw_line: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct CheckItem {
    pub name: &'static str,
    pub ok: bool,
    pub detail: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct TestAllReport {
    pub passed: usize,
    pub total: usize,
    pub checks: Vec<CheckItem>,
}

/// Validate pairing by opening a Lockdown session.
pub async fn pair_check(udid: Option<&str>) -> Result<PairCheckReport> {
    let (dev, provider) = connect_provider(udid).await?;
    let mut lockdown = LockdownClient::connect(&*provider)
        .await
        .context("connecting lockdownd")?;
    let pair_file = provider.get_pairing_file().await;
    match pair_file {
        Ok(pf) => match lockdown.start_session(&pf).await {
            Ok(_) => Ok(PairCheckReport {
                udid: dev.udid,
                paired: true,
                message: "Pairing validated".into(),
            }),
            Err(e) => Ok(PairCheckReport {
                udid: dev.udid,
                paired: false,
                message: format!("Session failed: {e}"),
            }),
        },
        Err(e) => Ok(PairCheckReport {
            udid: dev.udid,
            paired: false,
            message: format!("Pairing record missing: {e}"),
        }),
    }
}

/// Read USB cable / charger negotiation details from `AppleSmartBattery` IORegistry.
pub async fn read_cable_info(udid: Option<&str>) -> Result<CableInfo> {
    let (_dev, provider) = connect_provider(udid).await?;
    let mut diag = DiagnosticsRelayClient::connect(&*provider)
        .await
        .context("connecting diagnostics_relay")?;
    let ioreg = diag
        .ioregistry(None, Some("AppleSmartBattery"), None)
        .await
        .context("querying AppleSmartBattery")?
        .unwrap_or_default();

    let adapter = ioreg
        .get("AdapterDetails")
        .and_then(|v| v.as_dictionary());

    let as_i64 = |d: &plist::Dictionary, k: &str| {
        d.get(k)
            .and_then(|v| v.as_signed_integer().or_else(|| v.as_unsigned_integer().map(|u| u as i64)))
    };

    let watts = adapter.and_then(|a| as_i64(a, "Watts"));
    let voltage_mv = adapter.and_then(|a| as_i64(a, "AdapterVoltage"));
    let description = adapter
        .and_then(|a| a.get("Description"))
        .and_then(|v| v.as_string())
        .map(ToOwned::to_owned);
    let instant_amperage_ma = as_i64(&ioreg, "InstantAmperage").map(decode_signed_ma);
    let fast_charge_mfi = Some(
        watts.unwrap_or(0) >= 15
            || voltage_mv.unwrap_or(0) >= 9000
            || description
                .as_deref()
                .is_some_and(|s| s.contains("PD") || s.contains("USB-C")),
    );
    let usb_speed_hint = summary_usb_speed_hint(udid).await;

    Ok(CableInfo {
        external_connected: ioreg.get("ExternalConnected").and_then(|v| v.as_boolean()),
        is_charging: ioreg.get("IsCharging").and_then(|v| v.as_boolean()),
        watts,
        current_ma: adapter.and_then(|a| as_i64(a, "Current")),
        voltage_mv,
        instant_amperage_ma,
        fast_charge_mfi,
        usb_speed_hint,
        description,
        adapter_family: adapter.and_then(|a| as_i64(a, "FamilyCode")),
    })
}

async fn summary_usb_speed_hint(udid: Option<&str>) -> Option<String> {
    let summary = read_device_summary(udid).await.ok()?;
    let pro_usb3 = matches!(
        summary.product_type.as_str(),
        "iPhone16,1" | "iPhone16,2" | "iPhone17,1" | "iPhone17,2" | "iPhone18,1" | "iPhone18,2"
    );
    if pro_usb3 {
        Some("USB 3.2 (up to 10 Gbps with USB-C 3.2 cable)".into())
    } else {
        Some("USB 2.0 (480 Mbps)".into())
    }
}

async fn read_afc_opt(afc: &mut AfcClient, path: &str, max_bytes: usize) -> Result<Option<Vec<u8>>> {
    let info = match afc.get_file_info(path).await {
        Ok(i) => i,
        Err(IdeviceError::Afc(AfcError::ObjectNotFound)) => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if info.size > max_bytes {
        return Ok(None);
    }
    let mut fd = afc.open(path, AfcFopenMode::RdOnly).await?;
    let bytes = fd.read_entire().await?;
    let _ = fd.close().await;
    Ok(Some(bytes))
}

/// Read album counts from `/PhotoData/Photos.sqlite` (+ `-wal`) over AFC.
pub async fn read_gallery_summary(udid: Option<&str>) -> Result<GallerySummary> {
    let (_dev, provider) = connect_provider(udid).await?;
    let mut afc = AfcClient::connect(&*provider)
        .await
        .context("connecting AFC for Photos.sqlite")?;
    let db_bytes = read_afc_opt(&mut afc, "/PhotoData/Photos.sqlite", 128 * 1024 * 1024)
        .await?
        .context("/PhotoData/Photos.sqlite not found on device")?;

    let tmp_dir = std::env::temp_dir().join(format!(
        "litunes-photosdb-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    std::fs::create_dir_all(&tmp_dir)?;
    let db_path = tmp_dir.join("Photos.sqlite");
    std::fs::write(&db_path, &db_bytes)?;
    for suffix in ["-wal", "-shm"] {
        if let Ok(Some(extra)) =
            read_afc_opt(&mut afc, &format!("/PhotoData/Photos.sqlite{suffix}"), 128 * 1024 * 1024)
                .await
        {
            let _ = std::fs::write(tmp_dir.join(format!("Photos.sqlite{suffix}")), extra);
        }
    }

    let res = (|| -> Result<GallerySummary> {
        let conn = Connection::open_with_flags(
            &db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        let total_assets: i64 = conn
            .query_row("SELECT COUNT(*) FROM ZASSET WHERE ZTRASHEDSTATE = 0", [], |r| {
                r.get(0)
            })
            .unwrap_or(0);
        let mut albums = Vec::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT COALESCE(ZTITLE, ''), COALESCE(ZCACHEDCOUNT, 0), COALESCE(ZKIND, 0)
             FROM ZGENERICALBUM
             WHERE ZTITLE IS NOT NULL AND ZTITLE != '' AND ZTRASHEDSTATE = 0
             ORDER BY ZCACHEDCOUNT DESC",
        ) && let Ok(rows) = stmt.query_map([], |r| {
            Ok(GalleryAlbumInfo {
                title: r.get(0)?,
                count: r.get(1)?,
                kind: r.get(2)?,
            })
        }) {
            for r in rows.flatten() {
                albums.push(r);
            }
        }
        Ok(GallerySummary {
            total_assets,
            album_count: albums.len(),
            albums,
        })
    })();

    let _ = std::fs::remove_dir_all(&tmp_dir);
    res
}

/// Watch lock state changes (`DeviceLockStatusChanged` / `lockcomplete`) or capture once.
pub async fn lockwatch(
    udid: Option<&str>,
    once: bool,
    output_png: Option<&Path>,
    json: bool,
) -> Result<Vec<LockwatchEvent>> {
    let mut events = Vec::new();
    if once {
        let (preview_output, preview_bytes) = if let Some(p) = output_png {
            let rep = preview_wallpaper(udid, PreviewMode::Auto, p).await?;
            (Some(rep.output), Some(rep.bytes))
        } else {
            (None, None)
        };
        let ev = LockwatchEvent {
            state: "snapshot".into(),
            preview_output,
            preview_bytes,
            raw_line: "lockwatch --once".into(),
        };
        if json {
            println!("{}", serde_json::to_string(&ev)?);
        }
        events.push(ev);
        return Ok(events);
    }

    let (_dev, provider) = connect_provider(udid).await?;
    let mut syslog = SyslogRelayClient::connect(&*provider)
        .await
        .context("connecting syslog_relay for lockwatch")?;

    while let Ok(Ok(line)) = timeout(Duration::from_secs(300), syslog.next()).await {
        let lower = line.to_lowercase();
        let state = if lower.contains("lockcomplete") {
            Some("locked")
        } else if lower.contains("devicelockstatuschanged") {
            Some(if lower.contains("is_locked = 1") || lower.contains("locked") {
                "locked"
            } else {
                "unlocked"
            })
        } else {
            None
        };
        let Some(state) = state else {
            continue;
        };
        let (preview_output, preview_bytes) = if let Some(p) = output_png {
            let mode = if state == "locked" {
                PreviewMode::Lockscreen
            } else {
                PreviewMode::Homescreen
            };
            match preview_wallpaper(udid, mode, p).await {
                Ok(rep) => (Some(rep.output), Some(rep.bytes)),
                Err(_) => (None, None),
            }
        } else {
            (None, None)
        };
        let ev = LockwatchEvent {
            state: state.to_string(),
            preview_output,
            preview_bytes,
            raw_line: line,
        };
        if json {
            println!("{}", serde_json::to_string(&ev)?);
        } else {
            println!("[lockwatch] {}", ev.state);
        }
        events.push(ev);
    }
    Ok(events)
}

/// Run all safe, read-only device health checks (`test-all`).
pub async fn run_test_all(udid: Option<&str>) -> TestAllReport {
    let mut checks = Vec::new();

    match pair_check(udid).await {
        Ok(r) => checks.push(CheckItem {
            name: "pair_check",
            ok: r.paired,
            detail: r.message,
        }),
        Err(e) => checks.push(CheckItem {
            name: "pair_check",
            ok: false,
            detail: format!("{e:#}"),
        }),
    }
    match read_device_summary(udid).await {
        Ok(d) => checks.push(CheckItem {
            name: "device_info",
            ok: true,
            detail: format!("{} ({}, iOS {})", d.device_name, d.product_type, d.product_version),
        }),
        Err(e) => checks.push(CheckItem {
            name: "device_info",
            ok: false,
            detail: format!("{e:#}"),
        }),
    }
    match read_device_date(udid).await {
        Ok(dt) => checks.push(CheckItem {
            name: "device_date",
            ok: dt.timestamp_secs > 0.0,
            detail: format!("{:?}", dt.time_zone),
        }),
        Err(e) => checks.push(CheckItem {
            name: "device_date",
            ok: false,
            detail: format!("{e:#}"),
        }),
    }
    match read_battery(udid).await {
        Ok(b) => checks.push(CheckItem {
            name: "battery",
            ok: b.current_capacity.is_some(),
            detail: format!("{:?}% (cycles {:?})", b.current_capacity, b.cycle_count),
        }),
        Err(e) => checks.push(CheckItem {
            name: "battery",
            ok: false,
            detail: format!("{e:#}"),
        }),
    }
    match read_storage(udid).await {
        Ok(s) => checks.push(CheckItem {
            name: "storage",
            ok: s.total_disk_capacity.is_some(),
            detail: format!("total={:?} avail={:?}", s.total_disk_capacity, s.amount_data_available),
        }),
        Err(e) => checks.push(CheckItem {
            name: "storage",
            ok: false,
            detail: format!("{e:#}"),
        }),
    }
    match read_cable_info(udid).await {
        Ok(c) => checks.push(CheckItem {
            name: "cable",
            ok: true,
            detail: format!("watts={:?} {:?}", c.watts, c.description),
        }),
        Err(e) => checks.push(CheckItem {
            name: "cable",
            ok: false,
            detail: format!("{e:#}"),
        }),
    }
    match crashlogs(udid, None).await {
        Ok(cr) => checks.push(CheckItem {
            name: "crashlogs",
            ok: true,
            detail: format!("{} file(s)", cr.count),
        }),
        Err(e) => checks.push(CheckItem {
            name: "crashlogs",
            ok: false,
            detail: format!("{e:#}"),
        }),
    }
    match read_icon_layout(udid).await {
        Ok(l) => checks.push(CheckItem {
            name: "springboard_layout",
            ok: l.page_count > 0,
            detail: format!("{} page(s)", l.page_count),
        }),
        Err(e) => checks.push(CheckItem {
            name: "springboard_layout",
            ok: false,
            detail: format!("{e:#}"),
        }),
    }
    match capture_syslog(udid, 2, None).await {
        Ok(s) => checks.push(CheckItem {
            name: "syslog_relay",
            ok: true,
            detail: format!("{} sample line(s)", s.count),
        }),
        Err(e) => checks.push(CheckItem {
            name: "syslog_relay",
            ok: false,
            detail: format!("{e:#}"),
        }),
    }
    match read_gallery_summary(udid).await {
        Ok(g) => checks.push(CheckItem {
            name: "gallery_sqlite",
            ok: true,
            detail: format!("{} assets, {} albums", g.total_assets, g.album_count),
        }),
        Err(e) => checks.push(CheckItem {
            name: "gallery_sqlite",
            ok: false,
            detail: format!("{e:#}"),
        }),
    }

    let passed = checks.iter().filter(|c| c.ok).count();
    let total = checks.len();
    TestAllReport {
        passed,
        total,
        checks,
    }
}

/// 2-step jailbreak detection (`com.apple.afc2` service + AFC `../../../..//bin` probe).
pub async fn check_jailbreak(udid: Option<&str>) -> Result<JailbreakStatus> {
    let (_dev, provider) = connect_provider(udid).await?;
    let mut lockdown = LockdownClient::connect(&*provider)
        .await
        .context("connecting lockdownd")?;
    let pf = provider.get_pairing_file().await?;
    lockdown.start_session(&pf).await.context("starting lockdown session")?;

    let afc2_available = lockdown.start_service("com.apple.afc2").await.is_ok();
    let bin_accessible = match AfcClient::connect(&*provider).await {
        Ok(mut afc) => afc.get_file_info("../../../..//bin").await.is_ok(),
        Err(_) => false,
    };

    let jailbroken = afc2_available || bin_accessible;
    let detail = if jailbroken {
        format!("Jailbroken (afc2={afc2_available}, root_bin={bin_accessible})")
    } else {
        "Stock iOS (no afc2 / no root /bin access)".into()
    };
    Ok(JailbreakStatus {
        jailbroken,
        afc2_available,
        bin_accessible,
        detail,
    })
}

/// Reveal the hidden Developer Mode toggle in iOS Settings (`com.apple.amfi.lockdown` `{"action": 0}`).
pub async fn reveal_developer_mode_menu(udid: Option<&str>) -> Result<crate::ServiceCommandResult> {
    let (_dev, provider) = connect_provider(udid).await?;
    let mut lockdown = LockdownClient::connect(&*provider)
        .await
        .context("connecting lockdownd")?;
    let pf = provider.get_pairing_file().await?;
    lockdown.start_session(&pf).await.context("starting lockdown session")?;

    let (port, ssl) = lockdown
        .start_service("com.apple.amfi.lockdown")
        .await
        .context("starting com.apple.amfi.lockdown")?;
    let mut idev = provider
        .connect(port)
        .await
        .context("connecting com.apple.amfi.lockdown port")?;
    if ssl {
        idev.start_session(&pf, false)
            .await
            .context("starting SSL session on com.apple.amfi.lockdown")?;
    }

    let mut req = plist::Dictionary::new();
    req.insert("action".into(), plist::Value::Integer(0.into()));
    let mut xml_buf = Vec::new();
    plist::to_writer_xml(&mut xml_buf, &plist::Value::Dictionary(req))
        .context("encoding reveal-devmode plist")?;
    let mut frame = Vec::with_capacity(4 + xml_buf.len());
    frame.extend_from_slice(&(xml_buf.len() as u32).to_be_bytes());
    frame.extend_from_slice(&xml_buf);
    idev.send_raw(&frame)
        .await
        .context("sending reveal-devmode action")?;

    let reply = match idev.read_raw(4).await {
        Ok(hdr) if hdr.len() == 4 => {
            let len = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as usize;
            if len > 0 && len <= 1024 * 1024 {
                idev.read_raw(len)
                    .await
                    .ok()
                    .and_then(|b| plist::from_bytes::<plist::Value>(&b).ok())
            } else {
                None
            }
        }
        _ => None,
    };

    Ok(crate::ServiceCommandResult {
        report: None,
        command: "reveal-devmode".into(),
        ok: true,
        output: format!(
            "Developer Mode menu reveal sent (reply: {})",
            reply.map_or_else(|| "none".into(), |v| format!("{v:?}"))
        ),
    })
}

/// Read Wi-Fi Sync (`EnableWifiConnections`) setting from `com.apple.mobile.wireless_lockdown`.
pub async fn get_wifi_connections(udid: Option<&str>) -> Result<bool> {
    let (_dev, provider) = connect_provider(udid).await?;
    let mut lockdown = LockdownClient::connect(&*provider)
        .await
        .context("connecting lockdownd")?;
    lockdown
        .start_session(&provider.get_pairing_file().await?)
        .await
        .context("starting lockdown session")?;
    let val = lockdown
        .get_value(Some("EnableWifiConnections"), Some("com.apple.mobile.wireless_lockdown"))
        .await
        .ok()
        .and_then(|v| v.as_boolean())
        .unwrap_or(false);
    Ok(val)
}

/// Enable or disable Wi-Fi Sync (`EnableWifiConnections`) via `com.apple.mobile.wireless_lockdown`.
pub async fn set_wifi_connections(udid: Option<&str>, enabled: bool) -> Result<crate::ServiceCommandResult> {
    let (_dev, provider) = connect_provider(udid).await?;
    let mut lockdown = LockdownClient::connect(&*provider)
        .await
        .context("connecting lockdownd")?;
    lockdown
        .start_session(&provider.get_pairing_file().await?)
        .await
        .context("starting lockdown session")?;
    lockdown
        .set_value(
            "EnableWifiConnections",
            plist::Value::Boolean(enabled),
            Some("com.apple.mobile.wireless_lockdown"),
        )
        .await
        .context("setting EnableWifiConnections")?;

    Ok(crate::ServiceCommandResult {
        report: None,
        command: "wifi-sync".into(),
        ok: true,
        output: format!(
            "Wi-Fi Sync (EnableWifiConnections) set to {}",
            if enabled { "ON" } else { "OFF" }
        ),
    })
}
