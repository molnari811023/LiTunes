//! Pure-Rust AFC helpers for reading MediaLibrary, Books, Photos, and DCIM.

use anyhow::{Context, Result, bail, ensure};
use idevice::{
    IdeviceError, IdeviceService,
    afc::{AfcClient, errors::AfcError, opcode::AfcFopenMode},
};
use litunes_core::connect_provider;
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const MAX_AFC_BYTES: usize = 512 * 1024 * 1024;
pub const MAX_DB_BYTES: usize = 128 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DcimEntry {
    pub path: String,
    pub folder: String,
    pub name: String,
    pub extension: String,
    pub size: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct DcimListing {
    pub count: usize,
    pub total_bytes: u64,
    pub files: Vec<DcimEntry>,
}

pub async fn connect_afc(udid: Option<&str>) -> Result<AfcClient> {
    let (_dev, provider) = connect_provider(udid).await?;
    AfcClient::connect(&*provider)
        .await
        .context("connecting to com.apple.afc")
}

pub async fn read_file_if_present(
    afc: &mut AfcClient,
    path: &str,
    max_bytes: usize,
) -> Result<Option<Vec<u8>>> {
    let info = match afc.get_file_info(path).await {
        Ok(info) => info,
        Err(IdeviceError::Afc(AfcError::ObjectNotFound)) => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("stat AFC file {path}")),
    };
    ensure!(
        info.size <= max_bytes,
        "AFC file {path} ({} bytes) exceeds limit ({max_bytes})",
        info.size
    );
    let mut fd = afc
        .open(path, AfcFopenMode::RdOnly)
        .await
        .with_context(|| format!("opening AFC file {path}"))?;
    let bytes = fd
        .read_entire()
        .await
        .with_context(|| format!("reading AFC file {path}"))?;
    let _ = fd.close().await;
    Ok(Some(bytes))
}

/// Download any AFC file (Music, Audiobook, Movie, Podcast, Ringtone, PDF, DCIM) to `dest`.
pub async fn pull_afc_file(
    udid: Option<&str>,
    remote_path: &str,
    dest: &Path,
) -> Result<usize> {
    let mut afc = connect_afc(udid).await?;
    let Some(bytes) = read_file_if_present(&mut afc, remote_path, MAX_AFC_BYTES).await? else {
        bail!("remote file not found on device: {remote_path}");
    };
    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    std::fs::write(dest, &bytes)
        .with_context(|| format!("writing {}", dest.display()))?;
    Ok(bytes.len())
}

/// List all Camera Roll files under `/DCIM`.
pub async fn list_dcim(udid: Option<&str>) -> Result<DcimListing> {
    let mut afc = connect_afc(udid).await?;
    let folders = match afc.list_dir("/DCIM").await {
        Ok(entries) => entries,
        Err(IdeviceError::Afc(AfcError::ObjectNotFound)) => {
            return Ok(DcimListing {
                count: 0,
                total_bytes: 0,
                files: Vec::new(),
            });
        }
        Err(e) => return Err(e).context("listing /DCIM"),
    };

    let mut files = Vec::new();
    let mut total_bytes = 0u64;
    for folder in folders {
        if folder == "." || folder == ".." {
            continue;
        }
        let dir_path = format!("/DCIM/{folder}");
        let Ok(info) = afc.get_file_info(&dir_path).await else {
            continue;
        };
        if info.st_ifmt != "S_IFDIR" {
            let ext = Path::new(&folder)
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let sz = info.size as u64;
            total_bytes += sz;
            files.push(DcimEntry {
                path: dir_path,
                folder: "DCIM".into(),
                name: folder,
                extension: ext,
                size: sz,
            });
            continue;
        }

        let Ok(children) = afc.list_dir(&dir_path).await else {
            continue;
        };
        for name in children {
            if name == "." || name == ".." {
                continue;
            }
            let full = format!("{dir_path}/{name}");
            let Ok(cinfo) = afc.get_file_info(&full).await else {
                continue;
            };
            if cinfo.st_ifmt == "S_IFDIR" {
                continue;
            }
            let ext = Path::new(&name)
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let sz = cinfo.size as u64;
            total_bytes += sz;
            files.push(DcimEntry {
                path: full,
                folder: folder.clone(),
                name,
                extension: ext,
                size: sz,
            });
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(DcimListing {
        count: files.len(),
        total_bytes,
        files,
    })
}

/// Delete one or more Camera Roll files via `gphoto2` PTP (requires unlocked iPhone screen).
pub async fn remove_dcim_gphoto2(file_range: &str) -> Result<String> {
    #[cfg(windows)]
    {
        let _ = file_range;
        anyhow::bail!("Camera Roll PTP deletion via gphoto2 is only supported on Linux/macOS.");
    }
    #[cfg(not(windows))]
    {
    let output = tokio::process::Command::new("gphoto2")
        .args(["--delete-file", file_range, "--recurse"])
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .context("running gphoto2 --delete-file (is gphoto2 installed and screen unlocked?)")?;
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    ensure!(
        output.status.success(),
        "gphoto2 delete failed ({}): {}",
        output.status,
        if stderr.is_empty() { &stdout } else { &stderr }
    );
    Ok(if stdout.is_empty() { stderr } else { stdout })
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct CameraPullReport {
    pub synced: bool,
    pub output_dir: String,
    pub count: usize,
    pub total_bytes: u64,
    pub files: Vec<String>,
}

/// Bulk-download all Camera Roll (`/DCIM`) or Synced Photos (`/PhotoData/Sync`) files over AFC.
pub async fn pull_dcim_all(
    udid: Option<&str>,
    output_dir: &Path,
    synced: bool,
) -> Result<CameraPullReport> {
    let mut afc = connect_afc(udid).await?;
    let root = if synced { "/PhotoData/Sync" } else { "/DCIM" };
    let mut dirs = vec![root.to_string()];
    let mut remote_files: Vec<(String, u64)> = Vec::new();

    while let Some(dir) = dirs.pop() {
        let Ok(entries) = afc.list_dir(&dir).await else {
            continue;
        };
        for name in entries {
            if name == "." || name == ".." {
                continue;
            }
            let full = format!("{dir}/{name}");
            let Ok(info) = afc.get_file_info(&full).await else {
                continue;
            };
            if info.st_ifmt == "S_IFDIR" {
                dirs.push(full);
                continue;
            }
            if !synced && name.starts_with("._") {
                continue;
            }
            remote_files.push((full, info.size as u64));
        }
    }
    remote_files.sort_by(|a, b| a.0.cmp(&b.0));

    tokio::fs::create_dir_all(output_dir).await?;
    let mut saved = Vec::with_capacity(remote_files.len());
    let mut total_bytes = 0u64;
    for (remote, _sz) in remote_files {
        let rel = remote
            .strip_prefix(root)
            .unwrap_or(&remote)
            .trim_start_matches('/');
        let dst = output_dir.join(rel);
        if let Some(parent) = dst.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let mut f = afc.open(&remote, AfcFopenMode::RdOnly).await?;
        let bytes = f.read_entire().await?;
        let _ = f.close().await;
        total_bytes += bytes.len() as u64;
        tokio::fs::write(&dst, &bytes).await?;
        saved.push(dst.display().to_string());
    }

    Ok(CameraPullReport {
        synced,
        output_dir: output_dir.display().to_string(),
        count: saved.len(),
        total_bytes,
        files: saved,
    })
}
