//! Pure-Rust AFC helpers for reading MediaLibrary, Books, Photos, and DCIM.

use anyhow::{Context, Result, bail, ensure};
use idevice::{
    IdeviceError, IdeviceService,
    afc::{AfcClient, errors::AfcError, opcode::AfcFopenMode},
};
use litunes_core::connect_provider;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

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

/// Maximum cumulative size allowed during a single bulk DCIM pull (32 GiB).
const MAX_BULK_AFC_BYTES: u64 = 32 * 1024 * 1024 * 1024;
/// Streaming chunk size for bulk AFC file downloads (4 MiB).
const AFC_STREAM_CHUNK: usize = 4 * 1024 * 1024;

/// Safely join a relative remote AFC path under `output_dir`, rejecting traversal attempts.
fn safe_afc_dest(output_dir: &Path, rel: &str) -> Result<std::path::PathBuf> {
    use std::path::Component;
    ensure!(
        !rel.is_empty() && !rel.contains('\0') && !rel.contains('\\'),
        "unsafe remote AFC path: {rel:?}"
    );
    let mut dst = output_dir.to_path_buf();
    let mut has_normal = false;
    for comp in Path::new(rel).components() {
        match comp {
            Component::Normal(seg) => {
                let cleaned = strip_bidi_controls(&seg.to_string_lossy());
                ensure!(!cleaned.is_empty() && cleaned != "." && cleaned != "..", "unsafe remote AFC segment: {rel:?}");
                dst.push(cleaned);
                has_normal = true;
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) | Component::CurDir => {
                bail!("refusing path traversal in remote AFC path: {rel:?}");
            }
        }
    }
    ensure!(has_normal, "empty remote AFC path: {rel:?}");
    ensure!(
        dst.starts_with(output_dir),
        "remote AFC path escaped output_dir: {rel:?}"
    );
    Ok(dst)
}

/// Bulk-download all Camera Roll (`/DCIM`) or Synced Photos (`/PhotoData/Sync`) files over AFC.
pub async fn pull_dcim_all(
    udid: Option<&str>,
    output_dir: &Path,
    synced: bool,
) -> Result<CameraPullReport> {
    use tokio::io::AsyncWriteExt;

    let mut afc = connect_afc(udid).await?;
    let root = if synced { "/PhotoData/Sync" } else { "/DCIM" };
    let mut dirs = vec![root.to_string()];
    let mut remote_files: Vec<(String, u64)> = Vec::new();

    while let Some(dir) = dirs.pop() {
        let Ok(entries) = afc.list_dir(&dir).await else {
            continue;
        };
        for name in entries {
            if name == "." || name == ".." || name.contains('/') || name.contains('\\') {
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
    cleanup_stale_part_files(output_dir).await;
    let mut saved = Vec::with_capacity(remote_files.len());
    let mut total_bytes = 0u64;
    for (remote, advertised_sz) in remote_files {
        ensure!(
            advertised_sz <= MAX_AFC_BYTES as u64,
            "AFC file {remote} ({advertised_sz} bytes) exceeds per-file limit ({MAX_AFC_BYTES})"
        );
        let rel = remote
            .strip_prefix(root)
            .unwrap_or(&remote)
            .trim_start_matches('/');
        let base_dst = safe_afc_dest(output_dir, rel)?;
        let Some(dst) = resolve_incremental_dest(&base_dst, advertised_sz) else {
            continue;
        };
        if let Some(parent) = dst.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let part_path = part_path_for(&dst);
        let mut f = afc.open(&remote, AfcFopenMode::RdOnly).await?;
        let mut out = tokio::fs::File::create(&part_path)
            .await
            .with_context(|| format!("creating {}", part_path.display()))?;
        let mut file_written = 0u64;
        loop {
            let chunk = match f.read_n(AFC_STREAM_CHUNK).await {
                Ok(c) => c,
                Err(e) => {
                    let _ = f.close().await;
                    let _ = tokio::fs::remove_file(&part_path).await;
                    return Err(e).with_context(|| format!("reading AFC file {remote}"));
                }
            };
            if chunk.is_empty() {
                break;
            }
            file_written = file_written.saturating_add(chunk.len() as u64);
            if file_written > MAX_AFC_BYTES as u64
                || total_bytes.saturating_add(file_written) > MAX_BULK_AFC_BYTES
            {
                let _ = f.close().await;
                let _ = tokio::fs::remove_file(&part_path).await;
                bail!("AFC bulk download exceeded safety byte limit at {remote}");
            }
            if let Err(e) = out.write_all(&chunk).await {
                let _ = f.close().await;
                let _ = tokio::fs::remove_file(&part_path).await;
                return Err(e).with_context(|| format!("writing {}", part_path.display()));
            }
        }
        out.flush().await?;
        let _ = out.sync_all().await;
        drop(out);
        let _ = f.close().await;
        tokio::fs::rename(&part_path, &dst)
            .await
            .with_context(|| format!("renaming {} -> {}", part_path.display(), dst.display()))?;
        total_bytes = total_bytes.saturating_add(file_written);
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

/// Strip invisible Unicode bidi control / isolate markers (`\u{200E}`, `\u{200F}`,
/// `\u{202A}`..=`\u{202E}`, `\u{2066}`..=`\u{2069}`) from iOS filenames.
pub(crate) fn strip_bidi_controls(s: &str) -> String {
    s.chars()
        .filter(|&c| {
            !matches!(
                c,
                '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
            )
        })
        .collect()
}

fn part_path_for(dst: &Path) -> PathBuf {
    let mut name = dst
        .file_name()
        .map(|s| s.to_os_string())
        .unwrap_or_default();
    name.push(".part");
    dst.with_file_name(name)
}

fn new_conflict_path(dst: &Path) -> PathBuf {
    let stem = dst
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    match dst.extension().and_then(|s| s.to_str()) {
        Some(ext) if !ext.is_empty() => dst.with_file_name(format!("{stem}_new.{ext}")),
        _ => dst.with_file_name(format!("{stem}_new")),
    }
}

/// Incremental, non-destructive destination resolver for DCIM pulls:
/// - Skips if `dst` already exists with matching `advertised_sz`.
/// - On size mismatch, checks `<stem>_new.<ext>` first (skips if that already matches
///   `advertised_sz` so repeated runs do not re-download), otherwise returns `<stem>_new.<ext>`.
pub(crate) fn resolve_incremental_dest(dst: &Path, advertised_sz: u64) -> Option<PathBuf> {
    if let Ok(meta) = std::fs::metadata(dst) {
        if meta.len() == advertised_sz {
            return None;
        }
        let alt = new_conflict_path(dst);
        if let Ok(alt_meta) = std::fs::metadata(&alt)
            && alt_meta.len() == advertised_sz
        {
            return None;
        }
        return Some(alt);
    }
    Some(dst.to_path_buf())
}

async fn cleanup_stale_part_files(root: &Path) {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(mut rd) = tokio::fs::read_dir(&dir).await else {
            continue;
        };
        while let Ok(Some(ent)) = rd.next_entry().await {
            let p = ent.path();
            if let Ok(ft) = ent.file_type().await {
                if ft.is_dir() {
                    stack.push(p);
                } else if ft.is_file()
                    && p.file_name()
                        .and_then(|s| s.to_str())
                        .is_some_and(|n| n.ends_with(".part"))
                {
                    let _ = tokio::fs::remove_file(&p).await;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_bidi_controls_removes_invisible_markers() {
        let dirty = "IMG_\u{200E}0001\u{202E}\u{2066}.JPG";
        assert_eq!(strip_bidi_controls(dirty), "IMG_0001.JPG");
    }

    #[test]
    fn incremental_dest_skips_matching_original_and_matching_new_copy() {
        let dir = std::env::temp_dir().join(format!("litunes_afc_inc_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let orig = dir.join("IMG_0001.JPG");
        std::fs::write(&orig, b"12345").unwrap();

        // Same size -> skip
        assert_eq!(resolve_incremental_dest(&orig, 5), None);

        // Different size -> non-destructive _new copy
        let alt = resolve_incremental_dest(&orig, 9).unwrap();
        assert_eq!(alt, dir.join("IMG_0001_new.JPG"));

        // Once _new exists with matching size -> second run skips it too
        std::fs::write(&alt, b"123456789").unwrap();
        assert_eq!(resolve_incremental_dest(&orig, 9), None);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
