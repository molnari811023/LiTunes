//! Native app `Documents/` file sharing (`com.apple.mobile.house_arrest` -> AFC)
//! for apps with `UIFileSharingEnabled = true` (VLC, Brave, MDX Reader, etc.).

use anyhow::{Context, Result};
use idevice::{
    IdeviceService,
    afc::{AfcClient, opcode::AfcFopenMode},
    house_arrest::HouseArrestClient,
};
use litunes_apps::{AppFilter, InstalledApp, list_installed_apps};
use litunes_core::connect_provider;
use serde::Serialize;
use std::path::Path;

#[derive(Clone, Debug, Serialize)]
pub struct AppDocEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct AppDocsListing {
    pub bundle_id: String,
    pub directory: String,
    pub count: usize,
    pub entries: Vec<AppDocEntry>,
}

#[derive(Clone, Debug, Serialize)]
pub struct AppDocTransferReport {
    pub bundle_id: String,
    pub remote_path: String,
    pub local_path: String,
    pub bytes: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct AppTrashInfo {
    pub bundle_id: String,
    pub app_name: String,
    pub trash_bytes: u64,
    pub paths: Vec<String>,
}

/// List all installed apps that expose a `Documents/` folder (`UIFileSharingEnabled = true`).
pub async fn list_file_sharing_apps(udid: Option<&str>) -> Result<Vec<InstalledApp>> {
    let all = list_installed_apps(udid, AppFilter::All).await?;
    Ok(all.into_iter().filter(|a| a.file_sharing_enabled).collect())
}

async fn connect_app_documents(udid: Option<&str>, bundle_id: &str) -> Result<AfcClient> {
    let (_dev, provider) = connect_provider(udid).await?;
    let ha = HouseArrestClient::connect(&*provider)
        .await
        .context("connecting to com.apple.mobile.house_arrest")?;
    ha.vend_documents(bundle_id.to_string())
        .await
        .with_context(|| format!("opening Documents container for '{bundle_id}'"))
}

fn normalize_docs_path(rel: &str) -> Result<String> {
    let trimmed = rel.trim();
    if trimmed.is_empty() || trimmed == "/" || trimmed == "/Documents" || trimmed == "/Documents/" {
        return Ok("/Documents".to_string());
    }
    anyhow::ensure!(
        !trimmed.contains('\0') && !trimmed.contains('\\'),
        "invalid characters in app Documents path: {rel:?}"
    );
    let inner = trimmed
        .strip_prefix("/Documents/")
        .or_else(|| trimmed.strip_prefix("Documents/"))
        .unwrap_or_else(|| trimmed.trim_start_matches('/'));
    let mut segments = Vec::new();
    for seg in inner.split('/') {
        if seg.is_empty() {
            continue;
        }
        if seg == "." || seg == ".." {
            anyhow::bail!("refusing path traversal in app Documents path: {rel:?}");
        }
        segments.push(seg);
    }
    if segments.is_empty() {
        Ok("/Documents".to_string())
    } else {
        Ok(format!("/Documents/{}", segments.join("/")))
    }
}

/// List files inside an app's `/Documents` directory.
pub async fn list_app_documents(
    udid: Option<&str>,
    bundle_id: &str,
    sub_dir: Option<&str>,
) -> Result<AppDocsListing> {
    let mut afc = connect_app_documents(udid, bundle_id).await?;
    let directory = normalize_docs_path(sub_dir.unwrap_or(""))?;
    let names = afc
        .list_dir(&directory)
        .await
        .with_context(|| format!("listing {directory} in {bundle_id}"))?;

    let mut entries = Vec::new();
    for name in names {
        if name == "." || name == ".." {
            continue;
        }
        let full = if directory == "/" {
            format!("/{name}")
        } else {
            format!("{directory}/{name}")
        };
        let info = afc.get_file_info(&full).await.ok();
        let is_dir = info
            .as_ref()
            .is_some_and(|i| i.st_ifmt == "S_IFDIR");
        let size = info.map(|i| i.size as u64).unwrap_or(0);
        entries.push(AppDocEntry {
            name,
            path: full,
            is_dir,
            size,
        });
    }
    entries.sort_by(|a, b| (!a.is_dir, &a.name).cmp(&(!b.is_dir, &b.name)));
    Ok(AppDocsListing {
        bundle_id: bundle_id.to_string(),
        directory,
        count: entries.len(),
        entries,
    })
}

/// Stream-upload a single local file into an app's `/Documents` directory (no 512 MiB limit).
pub async fn push_app_document(
    udid: Option<&str>,
    bundle_id: &str,
    local_path: &Path,
    remote_name: Option<&str>,
) -> Result<AppDocTransferReport> {
    let mut afc = connect_app_documents(udid, bundle_id).await?;
    push_single_over_afc(&mut afc, bundle_id, local_path, remote_name).await
}

/// Stream-upload multiple local files into an app's `/Documents` directory over one AFC connection.
pub async fn push_app_documents_batch(
    udid: Option<&str>,
    bundle_id: &str,
    files: &[&Path],
) -> Result<Vec<AppDocTransferReport>> {
    let pairs: Vec<(&Path, Option<&str>)> = files.iter().map(|&p| (p, None)).collect();
    push_app_documents_with_names(udid, bundle_id, &pairs).await
}

/// Stream-upload multiple local files with optional relative remote paths (preserving folders) over one AFC connection.
pub async fn push_app_documents_with_names(
    udid: Option<&str>,
    bundle_id: &str,
    items: &[(&Path, Option<&str>)],
) -> Result<Vec<AppDocTransferReport>> {
    let mut afc = connect_app_documents(udid, bundle_id).await?;
    let mut reports = Vec::with_capacity(items.len());
    for &(local_path, remote_name) in items {
        let rep = push_single_over_afc(&mut afc, bundle_id, local_path, remote_name).await?;
        reports.push(rep);
    }
    Ok(reports)
}

async fn ensure_afc_dirs(afc: &mut AfcClient, dir: &str) {
    let trimmed = dir.trim_matches('/');
    if trimmed.is_empty() {
        return;
    }
    let mut cur = String::new();
    for part in trimmed.split('/') {
        if part.is_empty() {
            continue;
        }
        cur.push('/');
        cur.push_str(part);
        let _ = afc.mk_dir(&cur).await;
    }
}

async fn push_single_over_afc(
    afc: &mut AfcClient,
    bundle_id: &str,
    local_path: &Path,
    remote_name: Option<&str>,
) -> Result<AppDocTransferReport> {
    use tokio::io::AsyncReadExt;

    let fallback_name = local_path
        .file_name()
        .and_then(|s| s.to_str())
        .context("local path has no filename")?;
    let remote_path = normalize_docs_path(remote_name.unwrap_or(fallback_name))?;

    if let Some(parent) = Path::new(&remote_path).parent()
        && let Some(parent_str) = parent.to_str()
        && parent_str != "/"
        && !parent_str.is_empty()
    {
        ensure_afc_dirs(afc, parent_str).await;
    }

    let mut file = tokio::fs::File::open(local_path)
        .await
        .with_context(|| format!("opening local file {}", local_path.display()))?;
    let mut fd = afc
        .open(&remote_path, AfcFopenMode::WrOnly)
        .await
        .with_context(|| format!("creating {remote_path} in {bundle_id}"))?;

    let mut buf = vec![0u8; 4 * 1024 * 1024];
    let mut total_bytes = 0usize;
    loop {
        let n = file
            .read(&mut buf)
            .await
            .with_context(|| format!("reading {}", local_path.display()))?;
        if n == 0 {
            break;
        }
        if let Err(e) = fd
            .write_entire(&buf[..n])
            .await
            .with_context(|| format!("writing {remote_path} in {bundle_id}"))
        {
            let _ = fd.close().await;
            return Err(e);
        }
        total_bytes += n;
    }
    fd.close()
        .await
        .with_context(|| format!("closing {remote_path} in {bundle_id}"))?;

    Ok(AppDocTransferReport {
        bundle_id: bundle_id.to_string(),
        remote_path,
        local_path: local_path.display().to_string(),
        bytes: total_bytes,
    })
}

/// Stream-download a file from an app's `/Documents` directory to local disk (supports large files).
pub async fn pull_app_document(
    udid: Option<&str>,
    bundle_id: &str,
    remote_path: &str,
    dest_path: &Path,
) -> Result<AppDocTransferReport> {
    use tokio::io::AsyncWriteExt;

    let remote = normalize_docs_path(remote_path)?;
    let mut afc = connect_app_documents(udid, bundle_id).await?;
    let mut fd = afc
        .open(&remote, AfcFopenMode::RdOnly)
        .await
        .with_context(|| format!("opening '{remote}' in {bundle_id}"))?;

    if let Some(parent) = dest_path.parent()
        && !parent.as_os_str().is_empty()
    {
        tokio::fs::create_dir_all(parent)
            .await
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    let mut out = tokio::fs::File::create(dest_path)
        .await
        .with_context(|| format!("creating {}", dest_path.display()))?;

    let mut total_bytes = 0usize;
    loop {
        let chunk = match fd.read_n(4 * 1024 * 1024).await {
            Ok(c) => c,
            Err(e) => {
                let _ = fd.close().await;
                return Err(e).with_context(|| format!("reading '{remote}' from {bundle_id}"));
            }
        };
        if chunk.is_empty() {
            break;
        }
        total_bytes += chunk.len();
        if let Err(e) = out.write_all(&chunk).await {
            let _ = fd.close().await;
            return Err(e).with_context(|| format!("writing {}", dest_path.display()));
        }
    }
    out.flush().await?;
    let _ = fd.close().await;

    Ok(AppDocTransferReport {
        bundle_id: bundle_id.to_string(),
        remote_path: remote,
        local_path: dest_path.display().to_string(),
        bytes: total_bytes,
    })
}

/// Delete a file or directory from an app's `/Documents` directory.
pub async fn remove_app_document(
    udid: Option<&str>,
    bundle_id: &str,
    remote_path: &str,
) -> Result<String> {
    let remote = normalize_docs_path(remote_path)?;
    let mut afc = connect_app_documents(udid, bundle_id).await?;
    afc.remove_all(&remote)
        .await
        .with_context(|| format!("removing {remote} in {bundle_id}"))?;
    Ok(remote)
}

/// Empty `.Trash` / `.Trashes` directories inside an app's Documents container.
pub async fn clean_app_trash(udid: Option<&str>, bundle_id: &str) -> Result<Vec<String>> {
    let mut afc = connect_app_documents(udid, bundle_id).await?;
    let mut cleaned = Vec::new();
    for path in ["/Documents/.Trash", "/Documents/.Trashes", "/.Trash", "/.Trashes"] {
        if afc.get_file_info(path).await.is_ok() && afc.remove_all(path).await.is_ok() {
            cleaned.push(path.to_string());
        }
    }
    Ok(cleaned)
}

async fn sum_afc_subtree_bytes(afc: &mut AfcClient, root: &str) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![root.to_string()];
    while let Some(cur) = stack.pop() {
        let Ok(info) = afc.get_file_info(&cur).await else {
            continue;
        };
        if info.st_ifmt != "S_IFDIR" {
            total = total.saturating_add(info.size as u64);
            continue;
        }
        if let Ok(entries) = afc.list_dir(&cur).await {
            for name in entries {
                if name == "." || name == ".." {
                    continue;
                }
                let child = if cur == "/" {
                    format!("/{name}")
                } else {
                    format!("{cur}/{name}")
                };
                stack.push(child);
            }
        }
    }
    total
}

/// Inspect `.Trash` / `.Trashes` size inside a single app's Documents container.
pub async fn inspect_app_trash(
    udid: Option<&str>,
    bundle_id: &str,
    app_name: &str,
) -> Result<AppTrashInfo> {
    let mut afc = connect_app_documents(udid, bundle_id).await?;
    let mut trash_bytes = 0u64;
    let mut paths = Vec::new();
    for path in ["/Documents/.Trash", "/Documents/.Trashes", "/.Trash", "/.Trashes"] {
        if afc.get_file_info(path).await.is_ok() {
            paths.push(path.to_string());
            trash_bytes = trash_bytes.saturating_add(sum_afc_subtree_bytes(&mut afc, path).await);
        }
    }
    Ok(AppTrashInfo {
        bundle_id: bundle_id.to_string(),
        app_name: app_name.to_string(),
        trash_bytes,
        paths,
    })
}

/// Scan all file-sharing apps for `.Trash` / `.Trashes` usage, sorted largest first.
pub async fn scan_all_apps_trash(udid: Option<&str>) -> Result<Vec<AppTrashInfo>> {
    let apps = list_file_sharing_apps(udid).await?;
    let mut out = Vec::new();
    for app in apps {
        if let Ok(info) = inspect_app_trash(udid, &app.bundle_id, &app.name).await
            && (!info.paths.is_empty() || info.trash_bytes > 0)
        {
            out.push(info);
        }
    }
    out.sort_by(|a, b| b.trash_bytes.cmp(&a.trash_bytes));
    Ok(out)
}

/// Empty `.Trash` / `.Trashes` across all file-sharing apps and return `(apps_cleaned, freed_bytes)`.
pub async fn clean_all_apps_trash(udid: Option<&str>) -> Result<(usize, u64)> {
    let items = scan_all_apps_trash(udid).await?;
    let mut cleaned_apps = 0usize;
    let mut freed_bytes = 0u64;
    for item in items {
        if let Ok(paths) = clean_app_trash(udid, &item.bundle_id).await
            && !paths.is_empty()
        {
            cleaned_apps += 1;
            freed_bytes = freed_bytes.saturating_add(item.trash_bytes);
        }
    }
    Ok((cleaned_apps, freed_bytes))
}
