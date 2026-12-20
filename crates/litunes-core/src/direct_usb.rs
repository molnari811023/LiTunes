//! Pure-Rust direct USB fallback powered by `rusbmux` (no `usbmuxd` daemon required).
//!
//! Only activated when `usbmuxd` is unavailable (e.g. Windows, or Linux without `usbmuxd.service`)
//! so it never contends with a running `usbmuxd` / `rusbmux` daemon for exclusive USB ownership.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use anyhow::{Context, Result, anyhow};
use idevice::pairing_file::PairingFile;
use idevice::provider::IdeviceProvider;
use rusbmux::device::usb::UsbDevice;
use rusbmux::provider::RusbmuxProvider;
use rusbmux::usb_backend::{DEFAULT_BACKEND, UsbBackend};

use crate::{DiscoveredDevice, TransportKind};

fn open_usb_registry() -> &'static tokio::sync::Mutex<HashMap<String, Arc<UsbDevice>>> {
    static REG: OnceLock<tokio::sync::Mutex<HashMap<String, Arc<UsbDevice>>>> = OnceLock::new();
    REG.get_or_init(|| tokio::sync::Mutex::new(HashMap::new()))
}

fn user_lockdown_dir() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        let p = PathBuf::from(xdg);
        if !p.as_os_str().is_empty() {
            return Some(p.join("litunes").join("lockdown"));
        }
    }
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    Some(PathBuf::from(home).join(".local/share/litunes/lockdown"))
}

fn load_pairing_file_for_udid(udid: &str) -> Option<PairingFile> {
    let mut dirs = Vec::new();
    if let Some(user_dir) = user_lockdown_dir() {
        dirs.push(user_dir);
    }
    #[cfg(unix)]
    dirs.push(PathBuf::from("/var/lib/lockdown"));

    for dir in dirs {
        let exact = dir.join(format!("{udid}.plist"));
        if exact.is_file()
            && let Ok(pf) = PairingFile::read_from_file(&exact)
        {
            return Some(pf);
        }
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for ent in rd.flatten() {
                let p = ent.path();
                if let Some(stem) = p.file_stem().and_then(|s| s.to_str())
                    && stem.eq_ignore_ascii_case(udid)
                    && let Ok(pf) = PairingFile::read_from_file(&p)
                {
                    return Some(pf);
                }
            }
        }
    }
    None
}

fn save_pairing_file_for_udid(udid: &str, pf: &PairingFile) {
    let Some(dir) = user_lockdown_dir() else {
        return;
    };
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    let Ok(bytes) = pf.clone().serialize() else {
        return;
    };
    let dest = dir.join(format!("{udid}.plist"));
    let tmp = dir.join(format!(".{udid}.{}.tmp", std::process::id()));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    if let Ok(mut f) = opts.open(&tmp) {
        use std::io::Write;
        let ok = f.write_all(&bytes).and_then(|_| f.sync_all()).is_ok();
        drop(f);
        if ok {
            if std::fs::rename(&tmp, &dest).is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
        } else {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

/// Enumerate connected Apple USB devices directly via `rusbmux` (no daemon needed).
pub async fn list_direct_usb_devices() -> Vec<DiscoveredDevice> {
    let infos = DEFAULT_BACKEND.list_devices().await;
    let mut out = Vec::new();
    for (idx, info) in infos.into_iter().enumerate() {
        if let Some(udid) = info.udid() {
            out.push(DiscoveredDevice {
                udid: udid.into_owned(),
                device_id: (idx + 1) as u32,
                transport: TransportKind::Usb,
            });
        }
    }
    out
}

/// Connect to an Apple device directly over USB using `rusbmux::provider::RusbmuxProvider`.
pub async fn connect_direct_usb_provider(
    udid: Option<&str>,
) -> Result<(DiscoveredDevice, Box<dyn IdeviceProvider>)> {
    let infos = DEFAULT_BACKEND.list_devices().await;
    let mut matched = None;
    for (idx, info) in infos.into_iter().enumerate() {
        let Some(dev_udid) = info.udid().map(|u| u.into_owned()) else {
            continue;
        };
        let is_match = match udid {
            Some(target) => dev_udid.eq_ignore_ascii_case(target),
            None => true,
        };
        if is_match {
            matched = Some((idx as u32 + 1, dev_udid, info));
            break;
        }
    }

    let (device_id, dev_udid, info) = matched.ok_or_else(|| match udid {
        Some(target) => anyhow!("device '{target}' not found on direct USB (rusbmux)"),
        None => anyhow!("no Apple USB device connected (direct rusbmux)"),
    })?;

    let key = dev_udid.to_ascii_lowercase();
    let usb_dev = {
        let mut reg = open_usb_registry().lock().await;
        if let Some(existing) = reg.get(&key) {
            existing.clone()
        } else {
            let opened = Arc::new(
                UsbDevice::new(info, device_id as u64)
                    .await
                    .with_context(|| format!("opening direct USB device {dev_udid} via rusbmux"))?,
            );
            reg.insert(key, opened.clone());
            opened
        }
    };

    let mut provider = RusbmuxProvider::new(&usb_dev, "litunes", None);
    if let Some(pf) = load_pairing_file_for_udid(&dev_udid) {
        provider.set_pairing_file(pf);
    }
    match provider.preflight().await {
        Ok(true) => {
            if let Ok(new_pf) = provider.get_pairing_file().await {
                save_pairing_file_for_udid(&dev_udid, &new_pf);
            }
        }
        Ok(false) => {}
        Err(e) => {
            // Non-fatal for services that don't require pairing (e.g. restore mode);
            // services requiring pairing will surface the exact pairing error.
            let _ = e;
        }
    }

    let discovered = DiscoveredDevice {
        udid: dev_udid,
        device_id,
        transport: TransportKind::Usb,
    };
    Ok((discovered, Box::new(provider)))
}
