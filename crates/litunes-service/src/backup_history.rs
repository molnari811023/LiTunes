//! Hardlink-safe backup history snapshots & systemd user timer generator.
//!
//! # SQLite hardlink safety
//! In an iOS backup directory (`<UDID>/`), payload blobs live under two-hex-digit
//! subdirectories (`00/`..`ff/<fileID>`). Root metadata files (`Manifest.db`,
//! `Manifest.db-wal`, `Manifest.db-shm`, `Manifest.plist`, `Info.plist`,
//! `Status.plist`) are rewritten in-place by subsequent incremental backups.
//! Hardlinking `Manifest.db` would corrupt older snapshots when the live backup
//! runs again, so this module **always copies** root metadata files and only
//! hardlinks payload blobs under `00/`..`ff/` (falling back to `fs::copy` on
//! cross-device / unsupported-filesystem errors).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct BackupSnapshotReport {
    pub source_dir: String,
    pub snapshot_dir: String,
    pub hardlinked_blobs: usize,
    pub copied_blobs: usize,
    pub copied_metadata_files: usize,
    pub total_bytes: u64,
    pub saved_bytes_via_hardlink: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SystemdScheduleReport {
    pub service_name: String,
    pub timer_name: String,
    pub on_calendar: String,
    pub backup_dir: String,
    pub history_dir: Option<String>,
    pub service_unit: String,
    pub timer_unit: String,
    pub written_paths: Vec<String>,
    pub enable_command: String,
}

fn is_two_hex_dir(name: &str) -> bool {
    name.len() == 2 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

fn default_timestamp_label() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("snapshot-{secs}")
}

fn sanitize_label(label: &str) -> Result<String> {
    let trimmed = label.trim();
    if trimmed.is_empty() {
        return Ok(default_timestamp_label());
    }
    if trimmed.contains('/') || trimmed.contains('\\') || trimmed.contains("..") {
        bail!("invalid snapshot label '{trimmed}': path separators and '..' are not allowed");
    }
    let clean: String = trimmed
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if clean.is_empty() || clean == "." || clean == ".." {
        bail!("invalid snapshot label '{trimmed}'");
    }
    Ok(clean)
}

/// Create a hardlink-safe point-in-time snapshot of an iOS backup directory.
///
/// - Payload blobs under `00/`..`ff/` are hardlinked (with automatic copy fallback
///   if the destination is on a different filesystem or hardlinks are unsupported).
/// - Root metadata files (`Manifest.db*`, `Manifest.plist`, `Info.plist`,
///   `Status.plist`, etc.) are **always copied** so future incremental backups
///   never mutate historical snapshots.
pub fn create_backup_snapshot(
    source_dir: &Path,
    history_dir: &Path,
    label: Option<&str>,
) -> Result<BackupSnapshotReport> {
    if !source_dir.is_dir() {
        bail!("source backup directory not found: {}", source_dir.display());
    }
    if !source_dir.join("Manifest.plist").is_file() {
        bail!(
            "source directory does not look like an iOS backup (missing Manifest.plist): {}",
            source_dir.display()
        );
    }

    let snap_name = match label {
        Some(l) => sanitize_label(l)?,
        None => default_timestamp_label(),
    };

    fs::create_dir_all(history_dir)
        .with_context(|| format!("creating history directory {}", history_dir.display()))?;

    let snapshot_dir = history_dir.join(&snap_name);
    if snapshot_dir.exists() {
        bail!(
            "snapshot destination already exists: {}",
            snapshot_dir.display()
        );
    }

    // Build into a staging directory and atomically rename on completion.
    let staging_dir = history_dir.join(format!(".{snap_name}.part"));
    if staging_dir.exists() {
        let _ = fs::remove_dir_all(&staging_dir);
    }
    fs::create_dir_all(&staging_dir)
        .with_context(|| format!("creating staging directory {}", staging_dir.display()))?;

    let res = populate_snapshot(source_dir, &staging_dir);
    match res {
        Ok((hardlinked_blobs, copied_blobs, copied_metadata_files, total_bytes, saved_bytes)) => {
            fs::rename(&staging_dir, &snapshot_dir).with_context(|| {
                format!(
                    "finalizing snapshot {} -> {}",
                    staging_dir.display(),
                    snapshot_dir.display()
                )
            })?;
            Ok(BackupSnapshotReport {
                source_dir: source_dir.display().to_string(),
                snapshot_dir: snapshot_dir.display().to_string(),
                hardlinked_blobs,
                copied_blobs,
                copied_metadata_files,
                total_bytes,
                saved_bytes_via_hardlink: saved_bytes,
            })
        }
        Err(e) => {
            let _ = fs::remove_dir_all(&staging_dir);
            Err(e)
        }
    }
}

fn populate_snapshot(source_dir: &Path, staging_dir: &Path) -> Result<(usize, usize, usize, u64, u64)> {
    let mut hardlinked_blobs = 0usize;
    let mut copied_blobs = 0usize;
    let mut copied_metadata_files = 0usize;
    let mut total_bytes = 0u64;
    let mut saved_bytes = 0u64;

    for entry in fs::read_dir(source_dir)
        .with_context(|| format!("reading {}", source_dir.display()))?
    {
        let entry = entry?;
        let file_name = entry.file_name();
        let name_str = file_name.to_string_lossy();
        let src_path = entry.path();
        let dst_path = staging_dir.join(&file_name);
        let ft = entry.file_type()?;

        if ft.is_dir() && is_two_hex_dir(&name_str) {
            fs::create_dir_all(&dst_path)?;
            for blob_entry in fs::read_dir(&src_path)? {
                let blob_entry = blob_entry?;
                if !blob_entry.file_type()?.is_file() {
                    continue;
                }
                let b_src = blob_entry.path();
                let b_dst = dst_path.join(blob_entry.file_name());
                let size = blob_entry.metadata()?.len();
                total_bytes += size;
                match fs::hard_link(&b_src, &b_dst) {
                    Ok(()) => {
                        hardlinked_blobs += 1;
                        saved_bytes += size;
                    }
                    Err(_) => {
                        fs::copy(&b_src, &b_dst).with_context(|| {
                            format!(
                                "copying blob {} -> {}",
                                b_src.display(),
                                b_dst.display()
                            )
                        })?;
                        copied_blobs += 1;
                    }
                }
            }
        } else if ft.is_file() {
            // Always copy root metadata files (Manifest.db, Manifest.plist, Info.plist, Status.plist, WAL/SHM)
            let size = entry.metadata()?.len();
            total_bytes += size;
            fs::copy(&src_path, &dst_path).with_context(|| {
                format!(
                    "copying metadata file {} -> {}",
                    src_path.display(),
                    dst_path.display()
                )
            })?;
            copied_metadata_files += 1;
        }
    }

    Ok((
        hardlinked_blobs,
        copied_blobs,
        copied_metadata_files,
        total_bytes,
        saved_bytes,
    ))
}

/// Generate (and optionally install) a `systemd --user` service + timer pair
/// for scheduled Wi-Fi/USB backups with optional post-backup hardlink snapshots.
pub fn generate_backup_systemd_units(
    backup_dir: &Path,
    history_dir: Option<&Path>,
    on_calendar: &str,
    only_categories: Option<&str>,
    write_to_user_systemd: bool,
) -> Result<SystemdScheduleReport> {
    let cal = on_calendar.trim();
    if cal.is_empty() || cal.contains('\n') || cal.contains('\r') {
        bail!("invalid OnCalendar value: '{on_calendar}'");
    }

    let litunes_bin = std::env::current_exe()
        .ok()
        .filter(|p| p.file_name().is_some_and(|n| n == "litunes"))
        .unwrap_or_else(|| PathBuf::from("/usr/bin/litunes"));

    let mut exec_backup = format!(
        "{} service backup --output {}",
        shell_escape_systemd(&litunes_bin.display().to_string()),
        shell_escape_systemd(&backup_dir.display().to_string()),
    );
    if let Some(only) = only_categories.map(str::trim).filter(|s| !s.is_empty()) {
        exec_backup.push_str(" --only ");
        exec_backup.push_str(&shell_escape_systemd(only));
    }

    let exec_post = history_dir.map(|h| {
        format!(
            "ExecStartPost={} service backup-snapshot --source {} --history-dir {}\n",
            shell_escape_systemd(&litunes_bin.display().to_string()),
            shell_escape_systemd(&backup_dir.display().to_string()),
            shell_escape_systemd(&h.display().to_string()),
        )
    });

    let service_unit = format!(
        "[Unit]\n\
Description=LiTunes scheduled iOS backup\n\
After=network-online.target\n\
\n\
[Service]\n\
Type=oneshot\n\
ExecStart={exec_backup}\n\
{}\
ExecStartPost=-/usr/bin/sh -c 'command -v notify-send >/dev/null 2>&1 && notify-send \"LiTunes Backup\" \"Scheduled iOS backup finished\"'\n\
Nice=10\n\
IOSchedulingClass=idle\n",
        exec_post.unwrap_or_default()
    );

    let timer_unit = format!(
        "[Unit]\n\
Description=LiTunes scheduled iOS backup timer\n\
\n\
[Timer]\n\
OnCalendar={cal}\n\
Persistent=true\n\
RandomizedDelaySec=10m\n\
\n\
[Install]\n\
WantedBy=timers.target\n"
    );

    let service_name = "litunes-backup.service".to_string();
    let timer_name = "litunes-backup.timer".to_string();
    let mut written_paths = Vec::new();

    if write_to_user_systemd {
        let base = dirs_systemd_user_dir()?;
        fs::create_dir_all(&base)
            .with_context(|| format!("creating {}", base.display()))?;
        let svc_path = base.join(&service_name);
        let tmr_path = base.join(&timer_name);
        fs::write(&svc_path, &service_unit)
            .with_context(|| format!("writing {}", svc_path.display()))?;
        fs::write(&tmr_path, &timer_unit)
            .with_context(|| format!("writing {}", tmr_path.display()))?;
        written_paths.push(svc_path.display().to_string());
        written_paths.push(tmr_path.display().to_string());
    }

    Ok(SystemdScheduleReport {
        service_name,
        timer_name: timer_name.clone(),
        on_calendar: cal.to_string(),
        backup_dir: backup_dir.display().to_string(),
        history_dir: history_dir.map(|p| p.display().to_string()),
        service_unit,
        timer_unit,
        written_paths,
        enable_command: format!("systemctl --user daemon-reload && systemctl --user enable --now {timer_name}"),
    })
}

fn dirs_systemd_user_dir() -> Result<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
        && !xdg.trim().is_empty()
    {
        return Ok(PathBuf::from(xdg).join("systemd/user"));
    }
    let home = std::env::var("HOME").context("HOME environment variable is not set")?;
    Ok(PathBuf::from(home).join(".config/systemd/user"))
}

fn shell_escape_systemd(s: &str) -> String {
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '_' | '.' | ',' | ':'))
    {
        s.to_string()
    } else {
        let escaped = s.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_hardlinks_blobs_and_copies_manifest_db_independently() {
        let base = std::env::temp_dir().join(format!("litunes_snap_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let src = base.join("live_backup");
        let hist = base.join("history");
        fs::create_dir_all(src.join("ab")).unwrap();
        fs::write(src.join("Manifest.plist"), b"<plist/>").unwrap();
        fs::write(src.join("Manifest.db"), b"v1-sqlite-db").unwrap();
        fs::write(src.join("ab/abcdef012345"), b"payload-blob-bytes").unwrap();

        let rep = create_backup_snapshot(&src, &hist, Some("2026-12-22")).unwrap();
        assert_eq!(rep.hardlinked_blobs, 1);
        assert_eq!(rep.copied_metadata_files, 2);
        assert_eq!(rep.saved_bytes_via_hardlink, 18);

        // Mutating the live Manifest.db must NOT corrupt the historical snapshot!
        fs::write(src.join("Manifest.db"), b"v2-mutated-db").unwrap();
        let snap_db = fs::read(PathBuf::from(&rep.snapshot_dir).join("Manifest.db")).unwrap();
        assert_eq!(snap_db, b"v1-sqlite-db");

        // Reject path traversal in label
        assert!(create_backup_snapshot(&src, &hist, Some("../escape")).is_err());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn systemd_unit_generation_includes_snapshot_post_hook() {
        let rep = generate_backup_systemd_units(
            Path::new("/home/user/iPhoneBackup"),
            Some(Path::new("/home/user/iPhoneHistory")),
            "daily",
            Some("sms,contacts"),
            false,
        )
        .unwrap();
        assert!(rep.service_unit.contains("service backup --output /home/user/iPhoneBackup --only sms,contacts"));
        assert!(rep.service_unit.contains("ExecStartPost="));
        assert!(rep.service_unit.contains("backup-snapshot"));
        assert!(rep.timer_unit.contains("OnCalendar=daily"));
        assert!(rep.written_paths.is_empty());
    }
}
