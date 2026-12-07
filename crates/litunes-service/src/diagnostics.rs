//! Native iOS diagnostics: full lockdown info, device date, crashlogs,
//! syslog snapshot, power actions, and AFC speedtest.

use anyhow::{Context, Result};
use idevice::{
    IdeviceService,
    afc::{AfcClient, opcode::AfcFopenMode},
    crashreportcopymobile::CrashReportCopyMobileClient,
    diagnostics_relay::DiagnosticsRelayClient,
    lockdown::LockdownClient,
    syslog_relay::SyslogRelayClient,
};
use litunes_core::connect_provider;
use serde::{Deserialize, Serialize};
use std::{
    path::Path,
    time::{Duration, Instant},
};
use tokio::time::timeout;

#[derive(Clone, Debug, Serialize)]
pub struct DeviceDateInfo {
    pub timestamp_secs: f64,
    pub time_zone: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct CrashlogsReport {
    pub count: usize,
    pub files: Vec<String>,
    pub pulled_dir: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SyslogSnapshot {
    pub count: usize,
    pub lines: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerAction {
    Restart,
    Shutdown,
    Sleep,
    EnterRecovery,
}

#[derive(Clone, Debug, Serialize)]
pub struct PowerActionReport {
    pub action: PowerAction,
    pub executed: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct SpeedtestReport {
    pub size_mb: usize,
    pub write_mib_s: f64,
    pub read_mib_s: f64,
}

/// Read all lockdownd properties as a JSON object (`ideviceinfo` equivalent).
pub async fn read_full_lockdown_info(udid: Option<&str>) -> Result<serde_json::Value> {
    let (_dev, provider) = connect_provider(udid).await?;
    let mut lockdown = LockdownClient::connect(&*provider)
        .await
        .context("connecting to lockdownd")?;
    lockdown
        .start_session(&provider.get_pairing_file().await?)
        .await
        .context("starting lockdown session")?;
    let all = lockdown
        .get_value(None, None)
        .await
        .context("reading all lockdownd properties")?;
    serde_json::to_value(&all).context("converting lockdown properties to JSON")
}

/// Read device clock & timezone (`TimeIntervalSince1970` + `TimeZone`).
pub async fn read_device_date(udid: Option<&str>) -> Result<DeviceDateInfo> {
    let (_dev, provider) = connect_provider(udid).await?;
    let mut lockdown = LockdownClient::connect(&*provider).await?;
    lockdown
        .start_session(&provider.get_pairing_file().await?)
        .await?;
    let ts = lockdown
        .get_value(Some("TimeIntervalSince1970"), None)
        .await
        .ok()
        .and_then(|v| v.as_real().or_else(|| v.as_unsigned_integer().map(|u| u as f64)))
        .unwrap_or(0.0);
    let tz = lockdown
        .get_value(Some("TimeZone"), None)
        .await
        .ok()
        .and_then(|v| v.into_string());
    Ok(DeviceDateInfo {
        timestamp_secs: ts,
        time_zone: tz,
    })
}

/// List crash reports on device, optionally copying them to `dest_dir` (keeps originals on phone).
pub async fn crashlogs(udid: Option<&str>, dest_dir: Option<&Path>) -> Result<CrashlogsReport> {
    let (_dev, provider) = connect_provider(udid).await?;
    let mut client = CrashReportCopyMobileClient::connect(&*provider)
        .await
        .context("connecting to crashreportcopymobile")?;
    let files = client.ls(None).await.context("listing crash reports")?;

    if let Some(dir) = dest_dir {
        std::fs::create_dir_all(dir)?;
        for name in &files {
            if let Ok(bytes) = client.pull(name.clone()).await {
                let leaf = Path::new(name)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(name);
                let _ = std::fs::write(dir.join(leaf), bytes);
            }
        }
    }

    Ok(CrashlogsReport {
        count: files.len(),
        files,
        pulled_dir: dest_dir.map(|d| d.display().to_string()),
    })
}

/// Capture `max_lines` of live iOS syslog (with optional case-insensitive substring filter).
pub async fn capture_syslog(
    udid: Option<&str>,
    max_lines: usize,
    filter: Option<&str>,
) -> Result<SyslogSnapshot> {
    let (_dev, provider) = connect_provider(udid).await?;
    let mut syslog = SyslogRelayClient::connect(&*provider)
        .await
        .context("connecting to syslog_relay")?;
    let needle = filter.map(str::to_lowercase);
    let mut lines = Vec::with_capacity(max_lines);
    let deadline = Instant::now() + Duration::from_secs(4);

    while lines.len() < max_lines && Instant::now() < deadline {
        match timeout(Duration::from_millis(500), syslog.next()).await {
            Ok(Ok(line)) => {
                if let Some(n) = &needle
                    && !line.to_lowercase().contains(n)
                {
                    continue;
                }
                lines.push(line);
            }
            Ok(Err(_)) | Err(_) => break,
        }
    }

    Ok(SyslogSnapshot {
        count: lines.len(),
        lines,
    })
}

/// Execute a device power control action (`Restart`, `Shutdown`, `Sleep`, `EnterRecovery`).
pub async fn power_action(udid: Option<&str>, action: PowerAction) -> Result<PowerActionReport> {
    let (_dev, provider) = connect_provider(udid).await?;
    match action {
        PowerAction::EnterRecovery => {
            let mut lockdown = LockdownClient::connect(&*provider).await?;
            lockdown
                .start_session(&provider.get_pairing_file().await?)
                .await?;
            lockdown
                .enter_recovery()
                .await
                .context("entering Recovery mode")?;
        }
        PowerAction::Restart | PowerAction::Shutdown | PowerAction::Sleep => {
            let mut diag = DiagnosticsRelayClient::connect(&*provider)
                .await
                .context("connecting to diagnostics_relay")?;
            match action {
                PowerAction::Restart => diag.restart().await?,
                PowerAction::Shutdown => diag.shutdown().await?,
                PowerAction::Sleep => diag.sleep().await?,
                PowerAction::EnterRecovery => unreachable!(),
            }
        }
    }
    Ok(PowerActionReport {
        action,
        executed: true,
    })
}

/// Measure AFC write + read throughput (in MiB/s) using a temporary file under `/PublicStaging`.
pub async fn afc_speedtest(udid: Option<&str>, size_mb: usize) -> Result<SpeedtestReport> {
    let mb = size_mb.clamp(1, 64);
    let payload = vec![0x5Au8; mb * 1024 * 1024];
    let (_dev, provider) = connect_provider(udid).await?;
    let mut afc = AfcClient::connect(&*provider)
        .await
        .context("connecting AFC for speedtest")?;
    let _ = afc.mk_dir("/PublicStaging").await;
    let remote = "/PublicStaging/.litunes_speedtest.bin";
    let _ = afc.remove(remote).await;

    let t_write = Instant::now();
    let mut fd = afc.open(remote, AfcFopenMode::WrOnly).await?;
    fd.write_entire(&payload).await?;
    let _ = fd.close().await;
    let write_secs = t_write.elapsed().as_secs_f64().max(0.001);

    let t_read = Instant::now();
    let mut rfd = afc.open(remote, AfcFopenMode::RdOnly).await?;
    let _ = rfd.read_entire().await?;
    let _ = rfd.close().await;
    let read_secs = t_read.elapsed().as_secs_f64().max(0.001);

    let _ = afc.remove(remote).await;

    let mib = mb as f64;
    Ok(SpeedtestReport {
        size_mb: mb,
        write_mib_s: (mib / write_secs * 100.0).round() / 100.0,
        read_mib_s: (mib / read_secs * 100.0).round() / 100.0,
    })
}
