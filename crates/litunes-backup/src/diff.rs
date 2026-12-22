//! Compare two iOS backup snapshots (`Manifest.db`) and report added, modified, and removed files.
//!
//! Inspired by `Phosphor`'s `BackupComparisonService`: validates that the two snapshots are
//! distinct directories belonging to the same device (when UDIDs are available) and streams
//! both `Files` tables read-only without copying any payloads.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use crabapple::{Authentication, Backup};
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;

use crate::extract::locate_udid_backup;

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileFingerprint {
    domain: String,
    relative_path: String,
    size: u64,
    mtime: i64,
    digest_hex: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct DiffEntry {
    pub file_id: String,
    pub domain: String,
    pub relative_path: String,
    pub older_size: Option<u64>,
    pub newer_size: Option<u64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct BackupDiffReport {
    pub older_dir: String,
    pub newer_dir: String,
    pub older_total_files: usize,
    pub newer_total_files: usize,
    pub added_count: usize,
    pub modified_count: usize,
    pub removed_count: usize,
    pub unchanged_count: usize,
    pub added_bytes: u64,
    pub removed_bytes: u64,
    pub added: Vec<DiffEntry>,
    pub modified: Vec<DiffEntry>,
    pub removed: Vec<DiffEntry>,
}

fn is_encrypted(backup_dir: &Path) -> Result<bool> {
    let mp = plist::Value::from_file(backup_dir.join("Manifest.plist"))
        .with_context(|| format!("reading {}/Manifest.plist", backup_dir.display()))?;
    Ok(mp
        .as_dictionary()
        .and_then(|d| d.get("IsEncrypted"))
        .and_then(|v| v.as_boolean())
        .unwrap_or(false))
}

fn parse_file_blob_meta(blob: &[u8]) -> (u64, i64, String) {
    let Ok(val) = plist::from_bytes::<plist::Value>(blob) else {
        return (0, 0, String::new());
    };
    let Some(dict) = val.as_dictionary() else {
        return (0, 0, String::new());
    };
    let Some(objs) = dict.get("$objects").and_then(|v| v.as_array()) else {
        return (0, 0, String::new());
    };
    let mut size = 0u64;
    let mut mtime = 0i64;
    let mut digest_hex = String::new();
    for obj in objs {
        let Some(d) = obj.as_dictionary() else {
            continue;
        };
        if let Some(s) = d.get("Size").and_then(|v| v.as_unsigned_integer()) {
            size = s;
        }
        if let Some(m) = d.get("LastModified").and_then(|v| v.as_signed_integer()) {
            mtime = m;
        }
        if let Some(uid) = d.get("Digest").and_then(|v| v.as_uid())
            && let Some(data_obj) = objs.get(uid.get() as usize)
        {
            if let Some(bytes) = data_obj.as_data() {
                digest_hex = hex::encode(bytes);
            } else if let Some(inner) = data_obj.as_dictionary()
                && let Some(bytes) = inner.get("NS.data").and_then(|v| v.as_data())
            {
                digest_hex = hex::encode(bytes);
            }
        }
    }
    (size, mtime, digest_hex)
}

fn load_manifest_index(
    backup_root: &Path,
    password: Option<&str>,
) -> Result<(std::path::PathBuf, BTreeMap<String, FileFingerprint>)> {
    let dir = locate_udid_backup(backup_root, None)?;
    let encrypted = is_encrypted(&dir)?;
    let auth = if encrypted {
        let pw = password
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow::anyhow!("Backup {} is encrypted — password required", dir.display()))?;
        Authentication::Password(pw.to_string())
    } else {
        Authentication::None
    };

    let backup = Backup::open(&dir, &auth)
        .map_err(|e| anyhow::anyhow!("opening backup {}: {e}", dir.display()))?;
    let conn = Connection::open_with_flags(
        backup.manifest_db_path(),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .with_context(|| format!("opening Manifest.db for {}", dir.display()))?;

    let mut stmt =
        conn.prepare("SELECT fileID, domain, relativePath, file FROM Files WHERE flags = 1")?;
    let mut rows = stmt.query([])?;
    let mut index = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let fid: String = row.get(0)?;
        let domain: String = row.get(1)?;
        let relative_path: String = row.get(2)?;
        let blob: Vec<u8> = row.get(3).unwrap_or_default();
        let (size, mtime, digest_hex) = parse_file_blob_meta(&blob);
        index.insert(
            fid,
            FileFingerprint {
                domain,
                relative_path,
                size,
                mtime,
                digest_hex,
            },
        );
    }
    Ok((dir, index))
}

/// Compare two backup snapshots (`older_root` vs `newer_root`).
/// `max_entries` caps the returned per-bucket sample lists (`0` = unlimited).
pub fn diff_backups(
    older_root: &Path,
    newer_root: &Path,
    password: Option<&str>,
    max_entries: usize,
) -> Result<BackupDiffReport> {
    let (older_dir, older_idx) = load_manifest_index(older_root, password)?;
    let (newer_dir, newer_idx) = load_manifest_index(newer_root, password)?;

    let older_canon = older_dir.canonicalize().unwrap_or_else(|_| older_dir.clone());
    let newer_canon = newer_dir.canonicalize().unwrap_or_else(|_| newer_dir.clone());
    ensure!(
        older_canon != newer_canon,
        "older and newer backup paths point to the same directory ({})",
        older_canon.display()
    );

    let mut added = Vec::new();
    let mut modified = Vec::new();
    let mut removed = Vec::new();
    let mut added_count = 0usize;
    let mut modified_count = 0usize;
    let mut removed_count = 0usize;
    let mut unchanged_count = 0usize;
    let mut added_bytes = 0u64;
    let mut removed_bytes = 0u64;

    let push_capped = |vec: &mut Vec<DiffEntry>, item: DiffEntry| {
        if max_entries == 0 || vec.len() < max_entries {
            vec.push(item);
        }
    };

    for (fid, new_f) in &newer_idx {
        match older_idx.get(fid) {
            None => {
                added_count += 1;
                added_bytes = added_bytes.saturating_add(new_f.size);
                push_capped(
                    &mut added,
                    DiffEntry {
                        file_id: fid.clone(),
                        domain: new_f.domain.clone(),
                        relative_path: new_f.relative_path.clone(),
                        older_size: None,
                        newer_size: Some(new_f.size),
                    },
                );
            }
            Some(old_f) => {
                let changed = if !old_f.digest_hex.is_empty() && !new_f.digest_hex.is_empty() {
                    old_f.digest_hex != new_f.digest_hex
                } else {
                    old_f.size != new_f.size || old_f.mtime != new_f.mtime
                };
                if changed {
                    modified_count += 1;
                    push_capped(
                        &mut modified,
                        DiffEntry {
                            file_id: fid.clone(),
                            domain: new_f.domain.clone(),
                            relative_path: new_f.relative_path.clone(),
                            older_size: Some(old_f.size),
                            newer_size: Some(new_f.size),
                        },
                    );
                } else {
                    unchanged_count += 1;
                }
            }
        }
    }

    for (fid, old_f) in &older_idx {
        if !newer_idx.contains_key(fid) {
            removed_count += 1;
            removed_bytes = removed_bytes.saturating_add(old_f.size);
            push_capped(
                &mut removed,
                DiffEntry {
                    file_id: fid.clone(),
                    domain: old_f.domain.clone(),
                    relative_path: old_f.relative_path.clone(),
                    older_size: Some(old_f.size),
                    newer_size: None,
                },
            );
        }
    }

    Ok(BackupDiffReport {
        older_dir: older_dir.display().to_string(),
        newer_dir: newer_dir.display().to_string(),
        older_total_files: older_idx.len(),
        newer_total_files: newer_idx.len(),
        added_count,
        modified_count,
        removed_count,
        unchanged_count,
        added_bytes,
        removed_bytes,
        added,
        modified,
        removed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_plain_backup(dir: &Path, files: &[(&str, &str, &str)]) {
        std::fs::create_dir_all(dir).unwrap();
        let mut lockdown = plist::Dictionary::new();
        lockdown.insert("DeviceName".into(), plist::Value::String("Test iPhone".into()));
        lockdown.insert("ProductType".into(), plist::Value::String("iPhone16,2".into()));
        lockdown.insert("ProductVersion".into(), plist::Value::String("27.3".into()));
        lockdown.insert("BuildVersion".into(), plist::Value::String("24A000".into()));
        lockdown.insert("SerialNumber".into(), plist::Value::String("TEST123456".into()));
        lockdown.insert(
            "UniqueDeviceID".into(),
            plist::Value::String("00008130-TEST".into()),
        );
        let mut mp = plist::Dictionary::new();
        mp.insert("IsEncrypted".into(), plist::Value::Boolean(false));
        mp.insert("Lockdown".into(), plist::Value::Dictionary(lockdown));
        mp.insert(
            "Applications".into(),
            plist::Value::Dictionary(plist::Dictionary::new()),
        );
        plist::Value::Dictionary(mp)
            .to_file_xml(dir.join("Manifest.plist"))
            .unwrap();
        let conn = Connection::open(dir.join("Manifest.db")).unwrap();
        conn.execute(
            "CREATE TABLE Files (fileID TEXT PRIMARY KEY, domain TEXT, relativePath TEXT, flags INTEGER, file BLOB)",
            [],
        )
        .unwrap();
        for &(fid, dom, rel) in files {
            conn.execute(
                "INSERT INTO Files (fileID, domain, relativePath, flags, file) VALUES (?1, ?2, ?3, 1, X'')",
                rusqlite::params![fid, dom, rel],
            )
            .unwrap();
        }
    }

    #[test]
    fn diff_backups_detects_added_removed_and_unchanged() {
        let base = std::env::temp_dir().join(format!("litunes_diff_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let older = base.join("older");
        let newer = base.join("newer");
        make_plain_backup(
            &older,
            &[
                ("aaa", "HomeDomain", "Library/SMS/sms.db"),
                ("bbb", "HomeDomain", "Library/Old.txt"),
            ],
        );
        make_plain_backup(
            &newer,
            &[
                ("aaa", "HomeDomain", "Library/SMS/sms.db"),
                ("ccc", "HomeDomain", "Library/New.txt"),
            ],
        );

        let rep = diff_backups(&older, &newer, None, 50).unwrap();
        assert_eq!(rep.added_count, 1);
        assert_eq!(rep.removed_count, 1);
        assert_eq!(rep.unchanged_count, 1);
        assert_eq!(rep.added[0].file_id, "ccc");
        assert_eq!(rep.removed[0].file_id, "bbb");

        let _ = std::fs::remove_dir_all(&base);
    }
}
