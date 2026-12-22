//! Pairing file export & 1-click delivery into known sideload/debug apps via HouseArrest AFC.
//!
//! Inspired by `idevice_pair`: reuses LiTunes's existing `idevice` crate (`lockdown` +
//! `installation_proxy` + `house_arrest`) with zero extra dependencies, enforcing `0600`
//! atomic writes and symlink refusal for local pairing exports.

use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use idevice::{
    IdeviceService,
    afc::opcode::AfcFopenMode,
    remote_pairing::{RemotePairingLockdownService, RpPairingFile},
    services::{
        house_arrest::HouseArrestClient,
        installation_proxy::InstallationProxyClient,
    },
};
use serde::Serialize;

const ALT_PAIRING: &str = "ALTPairingFile.mobiledevicepairing";
const LIVE_CONTAINER_PAIRING: &str = "SideStore/Documents/ALTPairingFile.mobiledevicepairing";
const PLIST_PAIRING: &str = "pairingFile.plist";

/// Known sideloading / JIT / debugging apps and their expected relative path inside `/Documents`.
pub const KNOWN_PAIRING_APPS: &[(&str, &str)] = &[
    ("Antrag", PLIST_PAIRING),
    ("Auto Capture", "rpPairingFile.plist"),
    ("EnsWilde", PLIST_PAIRING),
    ("Feather", PLIST_PAIRING),
    ("Ksign", PLIST_PAIRING),
    ("LiveContainer", LIVE_CONTAINER_PAIRING),
    ("Protokolle", PLIST_PAIRING),
    ("Reynard", PLIST_PAIRING),
    ("SideStore", ALT_PAIRING),
    ("SparseBox", PLIST_PAIRING),
    ("StikDebug", PLIST_PAIRING),
    ("StikStore", PLIST_PAIRING),
    ("StosDebug", PLIST_PAIRING),
];

#[derive(Clone, Debug, Serialize)]
pub struct PairingAppTarget {
    pub display_name: String,
    pub bundle_id: String,
    pub target_path: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct PairingExportReport {
    pub udid: String,
    pub kind: String,
    pub output: String,
    pub bytes: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct PairingPushReport {
    pub udid: String,
    pub kind: String,
    pub bundle_id: String,
    pub remote_path: String,
    pub bytes: usize,
}

/// Match a display name (or bundle ID fallback) to a known pairing file destination inside `/Documents`.
pub fn known_pairing_target_path(display_name: &str) -> Option<&'static str> {
    let trimmed = display_name.trim();
    KNOWN_PAIRING_APPS
        .iter()
        .find_map(|&(name, path)| {
            if trimmed.eq_ignore_ascii_case(name) {
                Some(path)
            } else {
                None
            }
        })
}

async fn build_pairing_bytes(
    provider: &dyn idevice::provider::IdeviceProvider,
    remote: bool,
) -> Result<(&'static str, Vec<u8>)> {
    if remote {
        let host = std::env::var("HOSTNAME")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "LiTunes".to_string());
        let mut rp = RpPairingFile::generate(&host);
        for _ in 0..2 {
            RemotePairingLockdownService::connect(provider)
                .await
                .context("connecting to remotepairingdeviced lockdown service")?
                .into_client(&host)
                .context("initializing RemotePairing lockdown client")?
                .connect(&mut rp, || async { "000000".to_string() })
                .await
                .context("completing iOS 17.4+ RemotePairing handshake")?;
        }
        let bytes = rp.to_bytes();
        ensure!(!bytes.is_empty(), "serialized RPPairing record is empty");
        Ok(("remote_pairing", bytes))
    } else {
        let pairing = provider
            .get_pairing_file()
            .await
            .context("reading device pairing record")?;
        let bytes = pairing
            .serialize()
            .context("serializing pairing record to XML plist")?;
        ensure!(!bytes.is_empty(), "serialized pairing record is empty");
        Ok(("lockdown", bytes))
    }
}

/// Export the active device's Lockdown or iOS 17.4+ Remote Pairing (`RPPairing`) file atomically
/// with `0600` permissions (refusing symlinks).
pub async fn export_pairing_file(
    udid: Option<&str>,
    output_path: &Path,
    remote: bool,
) -> Result<PairingExportReport> {
    let (dev, provider) = litunes_core::connect_provider(udid).await?;
    let (kind, bytes) = build_pairing_bytes(&*provider, remote).await?;

    write_private_file_atomic(output_path, &bytes)?;

    Ok(PairingExportReport {
        udid: dev.udid,
        kind: kind.to_string(),
        output: output_path.display().to_string(),
        bytes: bytes.len(),
    })
}

/// List installed user apps on the device that have a known pairing-file destination.
pub async fn list_pairing_target_apps(udid: Option<&str>) -> Result<Vec<PairingAppTarget>> {
    let (_dev, provider) = litunes_core::connect_provider(udid).await?;
    let mut proxy = InstallationProxyClient::connect(&*provider)
        .await
        .context("connecting to installation_proxy")?;
    let raw = proxy
        .get_apps(Some("User"), None)
        .await
        .context("listing installed user apps")?;

    let mut targets = Vec::new();
    for (bundle_id, val) in raw {
        let Some(dict) = val.as_dictionary() else {
            continue;
        };
        let display = dict
            .get("CFBundleDisplayName")
            .or_else(|| dict.get("CFBundleName"))
            .and_then(|v| v.as_string())
            .unwrap_or(&bundle_id);
        if let Some(rel_path) = known_pairing_target_path(display) {
            targets.push(PairingAppTarget {
                display_name: display.to_string(),
                bundle_id,
                target_path: format!("/Documents/{rel_path}"),
            });
        }
    }
    targets.sort_by(|a, b| a.display_name.to_lowercase().cmp(&b.display_name.to_lowercase()));
    Ok(targets)
}

/// Deliver the active device's Lockdown or iOS 17.4+ Remote Pairing (`RPPairing`) file directly
/// into an app's `/Documents` container via HouseArrest AFC.
pub async fn push_pairing_file_to_app(
    udid: Option<&str>,
    bundle_id: &str,
    rel_path_override: Option<&str>,
    remote: bool,
) -> Result<PairingPushReport> {
    let (dev, provider) = litunes_core::connect_provider(udid).await?;
    let (kind, bytes) = build_pairing_bytes(&*provider, remote).await?;

    let rel_path = match rel_path_override.map(str::trim).filter(|s| !s.is_empty()) {
        Some(custom) => custom.trim_start_matches('/').to_string(),
        None => {
            let apps = list_pairing_target_apps(Some(&dev.udid)).await.unwrap_or_default();
            apps.into_iter()
                .find(|a| a.bundle_id == bundle_id)
                .map(|a| a.target_path.trim_start_matches("/Documents/").to_string())
                .unwrap_or_else(|| PLIST_PAIRING.to_string())
        }
    };
    ensure!(
        !rel_path.contains("..") && !rel_path.contains('\\') && !rel_path.is_empty(),
        "unsafe relative pairing path: {rel_path}"
    );

    let house_arrest = HouseArrestClient::connect(&*provider)
        .await
        .context("connecting to com.apple.mobile.house_arrest")?;
    let mut afc = house_arrest
        .vend_documents(bundle_id.to_string())
        .await
        .with_context(|| {
            format!("opening /Documents for '{bundle_id}' (ensure app is installed and supports file sharing)")
        })?;

    let remote_path = format!("/Documents/{rel_path}");
    if let Some(parent) = Path::new(&remote_path).parent() {
        let mut accum = String::new();
        for comp in parent.to_string_lossy().split('/').filter(|s| !s.is_empty()) {
            accum.push('/');
            accum.push_str(comp);
            let _ = afc.mk_dir(&accum).await;
        }
    }

    let _ = afc.remove(&remote_path).await;
    let mut fd = afc
        .open(&remote_path, AfcFopenMode::WrOnly)
        .await
        .with_context(|| format!("creating {remote_path} in {bundle_id}"))?;
    fd.write_entire(&bytes)
        .await
        .with_context(|| format!("writing pairing record to {remote_path}"))?;
    let _ = fd.close().await;

    Ok(PairingPushReport {
        udid: dev.udid,
        kind: kind.to_string(),
        bundle_id: bundle_id.to_string(),
        remote_path,
        bytes: bytes.len(),
    })
}

fn write_private_file_atomic(dest: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;

    if let Ok(meta) = std::fs::symlink_metadata(dest)
        && meta.file_type().is_symlink()
    {
        bail!("refusing to overwrite symlinked pairing destination {}", dest.display());
    }
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;

    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = parent.join(format!(".litunes-pairing.{}.{nonce}.tmp", std::process::id()));

    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts
        .open(&tmp)
        .with_context(|| format!("creating temp pairing file {}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    if let Err(e) = f.write_all(data).and_then(|_| f.sync_all()) {
        drop(f);
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    drop(f);
    if let Err(e) = std::fs::rename(&tmp, dest) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("renaming {} -> {}", tmp.display(), dest.display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_pairing_target_paths_match_sideload_apps() {
        assert_eq!(
            known_pairing_target_path("SideStore"),
            Some("ALTPairingFile.mobiledevicepairing")
        );
        assert_eq!(
            known_pairing_target_path("LiveContainer"),
            Some("SideStore/Documents/ALTPairingFile.mobiledevicepairing")
        );
        assert_eq!(
            known_pairing_target_path("StikDebug"),
            Some("pairingFile.plist")
        );
        assert_eq!(known_pairing_target_path("UnknownApp"), None);
    }

    #[test]
    fn write_private_file_atomic_enforces_0600_and_blocks_symlinks() {
        let dir = std::env::temp_dir().join(format!("litunes_pair_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("pairingFile.plist");
        write_private_file_atomic(&target, b"<plist/>").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"<plist/>");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
            let link = dir.join("link.plist");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            assert!(write_private_file_atomic(&link, b"bad").is_err());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
