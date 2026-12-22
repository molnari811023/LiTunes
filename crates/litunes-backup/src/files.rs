//! Manifest.db SQLite `LIKE` file search, largest-files inspector, and encrypted/plain
//! backup file replacement & deletion (inspired by `iTunes-Backup-Explorer`).
//!
//! When modifying an encrypted backup (`replace_backup_file` / `delete_backup_file`):
//! 1. Replacement payloads are re-encrypted with the entry's original `ProtectionClass` +
//!    wrapped `EncryptionKey` (AES-256-CBC + PKCS#7 padding) and written atomically.
//! 2. The entry's `Files.file` NSKeyedArchiver binary plist is updated with the new
//!    plaintext `Size` and (when present) the new SHA-1 `Digest` of the on-disk file.
//! 3. `Manifest.db` is updated and atomically re-encrypted with `ManifestKey`.

use std::fs;
use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use crabapple::{Authentication, Backup};
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use sha1::{Digest, Sha1};

#[derive(Debug, Clone, Serialize)]
pub struct BackupFileRecord {
    pub file_id: String,
    pub domain: String,
    pub relative_path: String,
    pub flags: i64,
    pub size: u64,
    pub encrypted: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct BackupFileSearchReport {
    pub backup_dir: String,
    pub encrypted: bool,
    pub domain_pattern: String,
    pub path_pattern: String,
    pub sort_by_size: bool,
    pub total_matched: usize,
    pub total_matched_bytes: u64,
    pub returned: usize,
    pub files: Vec<BackupFileRecord>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BackupFileReplaceReport {
    pub backup_dir: String,
    pub file_id: String,
    pub domain: String,
    pub relative_path: String,
    pub encrypted: bool,
    pub old_size: u64,
    pub new_size: u64,
    pub digest_updated: bool,
    pub manifest_reencrypted: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct BackupFileDeleteReport {
    pub backup_dir: String,
    pub file_id: String,
    pub domain: String,
    pub relative_path: String,
    pub encrypted: bool,
    pub removed_blob: bool,
    pub manifest_reencrypted: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct BackupVerifyReport {
    pub backup_dir: String,
    pub ok: bool,
    pub encrypted: bool,
    pub has_manifest_plist: bool,
    pub has_info_plist: bool,
    pub has_status_plist: bool,
    pub snapshot_state: Option<String>,
    pub total_manifest_files: usize,
    pub missing_blobs_count: usize,
    pub orphan_blobs_count: usize,
    pub digest_checked_count: usize,
    pub digest_mismatch_count: usize,
    pub missing_blobs: Vec<String>,
    pub orphan_blobs: Vec<String>,
    pub digest_mismatches: Vec<String>,
}

fn open_backup(backup_dir: &Path, password: Option<&str>) -> Result<Backup> {
    let manifest_plist = backup_dir.join("Manifest.plist");
    let is_enc = plist::Value::from_file(&manifest_plist)
        .ok()
        .and_then(|v| v.as_dictionary()?.get("IsEncrypted")?.as_boolean())
        .unwrap_or(false);
    let auth = if is_enc {
        let pw = password
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "Backup {} is encrypted — pass password via --password-stdin or LITUNES_BACKUP_PASSWORD",
                    backup_dir.display()
                )
            })?;
        Authentication::Password(pw.to_string())
    } else {
        Authentication::None
    };
    Backup::open(backup_dir, &auth)
        .with_context(|| format!("opening backup {}", backup_dir.display()))
}

fn normalize_like_pattern(input: Option<&str>) -> String {
    match input.map(str::trim).filter(|s| !s.is_empty()) {
        None => "%".to_string(),
        Some(s) if s.contains('%') || s.contains('_') => s.to_string(),
        Some(s) => format!("%{s}%"),
    }
}

fn parse_plist_size_and_encrypted(blob: &[u8]) -> (u64, bool) {
    let Ok(val) = plist::from_bytes::<plist::Value>(blob) else {
        return (0, false);
    };
    let Some(dict) = val.as_dictionary() else {
        return (0, false);
    };
    let Some(objects) = dict.get("$objects").and_then(|v| v.as_array()) else {
        return (0, false);
    };
    let root_idx = dict
        .get("$top")
        .and_then(|v| v.as_dictionary())
        .and_then(|d| d.get("root"))
        .and_then(|v| v.as_uid())
        .map(|u| u.get() as usize)
        .unwrap_or(1);
    let Some(props) = objects.get(root_idx).and_then(|v| v.as_dictionary()) else {
        return (0, false);
    };
    let size = props
        .get("Size")
        .and_then(|v| v.as_unsigned_integer().or_else(|| v.as_signed_integer().map(|i| i.max(0) as u64)))
        .unwrap_or(0);
    let encrypted = props.get("EncryptionKey").is_some();
    (size, encrypted)
}

/// Search `Manifest.db` files using case-insensitive SQLite `LIKE` syntax (`%` and `_` wildcards,
/// `\` escape), optionally sorted descending by file size ("largest files" view).
pub fn search_backup_files(
    backup_dir: &Path,
    password: Option<&str>,
    domain_like: Option<&str>,
    path_like: Option<&str>,
    sort_by_size: bool,
    limit: usize,
) -> Result<BackupFileSearchReport> {
    let backup = open_backup(backup_dir, password)?;
    let encrypted = backup.is_encrypted();
    let domain_pat = normalize_like_pattern(domain_like);
    let path_pat = normalize_like_pattern(path_like);

    let conn = Connection::open_with_flags(
        backup.manifest_db_path(),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .context("opening Manifest.db")?;

    let mut stmt = conn.prepare(
        "SELECT fileID, domain, relativePath, flags, file \
         FROM Files \
         WHERE domain LIKE ?1 ESCAPE '\\' AND relativePath LIKE ?2 ESCAPE '\\' AND flags = 1",
    )?;

    let mut rows = Vec::new();
    let mut total_matched_bytes = 0u64;
    let iter = stmt.query_map(rusqlite::params![&domain_pat, &path_pat], |row| {
        let file_id: String = row.get(0)?;
        let domain: String = row.get(1)?;
        let relative_path: String = row.get(2)?;
        let flags: i64 = row.get(3)?;
        let blob: Vec<u8> = row.get::<_, Option<Vec<u8>>>(4)?.unwrap_or_default();
        Ok((file_id, domain, relative_path, flags, blob))
    })?;

    for item in iter {
        let (file_id, domain, relative_path, flags, blob) = item?;
        let (size, entry_enc) = parse_plist_size_and_encrypted(&blob);
        total_matched_bytes = total_matched_bytes.saturating_add(size);
        rows.push(BackupFileRecord {
            file_id,
            domain,
            relative_path,
            flags,
            size,
            encrypted: entry_enc,
        });
    }

    let total_matched = rows.len();
    if sort_by_size {
        rows.sort_by(|a, b| {
            b.size
                .cmp(&a.size)
                .then_with(|| a.domain.cmp(&b.domain))
                .then_with(|| a.relative_path.cmp(&b.relative_path))
        });
    } else {
        rows.sort_by(|a, b| {
            a.domain
                .cmp(&b.domain)
                .then_with(|| a.relative_path.cmp(&b.relative_path))
        });
    }

    if limit > 0 && rows.len() > limit {
        rows.truncate(limit);
    }

    Ok(BackupFileSearchReport {
        backup_dir: backup_dir.display().to_string(),
        encrypted,
        domain_pattern: domain_pat,
        path_pattern: path_pat,
        sort_by_size,
        total_matched,
        total_matched_bytes,
        returned: rows.len(),
        files: rows,
    })
}

fn resolve_target_file_id(conn: &Connection, target: &str) -> Result<(String, String, String, Vec<u8>)> {
    let trimmed = target.trim();
    ensure!(!trimmed.is_empty(), "target fileID or domain:relativePath cannot be empty");

    // 1. Exact fileID match
    if let Ok(row) = conn.query_row(
        "SELECT fileID, domain, relativePath, file FROM Files WHERE fileID = ?1 AND flags = 1",
        rusqlite::params![trimmed],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<Vec<u8>>>(3)?.unwrap_or_default(),
            ))
        },
    ) {
        return Ok(row);
    }

    // 2. Exact `domain:relativePath` match
    if let Some((dom, rel)) = trimmed.split_once(':')
        && let Ok(row) = conn.query_row(
            "SELECT fileID, domain, relativePath, file FROM Files WHERE domain = ?1 AND relativePath = ?2 AND flags = 1",
            rusqlite::params![dom.trim(), rel.trim()],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<Vec<u8>>>(3)?.unwrap_or_default(),
                ))
            },
        )
    {
        return Ok(row);
    }

    // 3. Exact relativePath match (must be unique)
    let mut stmt = conn.prepare(
        "SELECT fileID, domain, relativePath, file FROM Files WHERE relativePath = ?1 AND flags = 1",
    )?;
    let matches: Vec<(String, String, String, Vec<u8>)> = stmt
        .query_map(rusqlite::params![trimmed], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<Vec<u8>>>(3)?.unwrap_or_default(),
            ))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;

    match matches.len() {
        1 => Ok(matches.into_iter().next().unwrap()),
        0 => bail!("no file in Manifest.db matched '{trimmed}' (pass fileID or domain:relativePath)"),
        n => bail!(
            "'{trimmed}' matched {n} files across multiple domains — specify exact fileID or domain:relativePath"
        ),
    }
}

fn update_file_plist_metadata(
    blob: &[u8],
    new_size: u64,
    new_sha1_digest: &[u8],
) -> Result<(Vec<u8>, u64, bool)> {
    let mut val: plist::Value =
        plist::from_bytes(blob).context("parsing Files.file binary plist")?;
    let dict = val
        .as_dictionary_mut()
        .context("Files.file plist root is not a dictionary")?;
    let root_idx = dict
        .get("$top")
        .and_then(|v| v.as_dictionary())
        .and_then(|d| d.get("root"))
        .and_then(|v| v.as_uid())
        .map(|u| u.get() as usize)
        .unwrap_or(1);

    let objects = dict
        .get_mut("$objects")
        .and_then(|v| v.as_array_mut())
        .context("Files.file plist missing $objects array")?;

    let (old_size, digest_uid_idx) = {
        let props = objects
            .get_mut(root_idx)
            .and_then(|v| v.as_dictionary_mut())
            .context("Files.file plist root object is not a dictionary")?;
        let old_size = props
            .get("Size")
            .and_then(|v| v.as_unsigned_integer().or_else(|| v.as_signed_integer().map(|i| i.max(0) as u64)))
            .unwrap_or(0);
        props.insert("Size".into(), plist::Value::Integer((new_size as i64).into()));
        let digest_uid = props.get("Digest").and_then(|v| v.as_uid()).map(|u| u.get() as usize);
        (old_size, digest_uid)
    };

    let mut digest_updated = false;
    if let Some(d_idx) = digest_uid_idx
        && let Some(slot) = objects.get_mut(d_idx)
    {
        *slot = plist::Value::Data(new_sha1_digest.to_vec());
        digest_updated = true;
    }

    let mut out = Vec::new();
    plist::to_writer_binary(&mut out, &val).context("serializing updated Files.file binary plist")?;
    Ok((out, old_size, digest_updated))
}

fn atomic_write_bytes(dest: &Path, data: &[u8]) -> Result<()> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = dest.with_extension(format!("part.{}", std::process::id()));
    let mut f = fs::File::create(&tmp)
        .with_context(|| format!("creating temp file {}", tmp.display()))?;
    if let Err(e) = f.write_all(data).and_then(|_| f.sync_all()) {
        drop(f);
        let _ = fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("writing temp file {}", tmp.display()));
    }
    drop(f);
    fs::rename(&tmp, dest).with_context(|| {
        format!("renaming {} -> {}", tmp.display(), dest.display())
    })?;
    Ok(())
}

/// Replace a single file inside a plain or encrypted iOS backup, re-encrypting the payload
/// (when encrypted), updating `Size` + SHA-1 `Digest` in `Files.file`, and re-encrypting
/// `Manifest.db` atomically.
pub fn replace_backup_file(
    backup_dir: &Path,
    password: Option<&str>,
    target: &str,
    new_file: &Path,
    yes: bool,
) -> Result<BackupFileReplaceReport> {
    ensure!(yes, "pass --yes to confirm modifying backup {}", backup_dir.display());
    ensure!(new_file.is_file(), "replacement file not found: {}", new_file.display());

    let backup = open_backup(backup_dir, password)?;
    let encrypted = backup.is_encrypted();
    let manifest_db_work_path = backup.manifest_db_path().to_path_buf();

    let (file_id, domain, relative_path, old_blob) = {
        let conn = Connection::open(&manifest_db_work_path).context("opening Manifest.db")?;
        resolve_target_file_id(&conn, target)?
    };
    ensure!(file_id.len() >= 2, "invalid fileID '{file_id}'");

    let plaintext = fs::read(new_file)
        .with_context(|| format!("reading replacement file {}", new_file.display()))?;
    let new_size = plaintext.len() as u64;

    let disk_bytes = if encrypted {
        let entry = backup
            .get_file(&file_id)
            .with_context(|| format!("loading crabapple entry for {file_id}"))?;
        backup
            .encrypt_entry_bytes(&entry, &plaintext)
            .with_context(|| format!("re-encrypting replacement payload for {file_id}"))?
    } else {
        plaintext
    };

    let mut hasher = Sha1::new();
    hasher.update(&disk_bytes);
    let sha1_digest = hasher.finalize();

    let blob_path = backup_dir.join(&file_id[..2]).join(&file_id);
    atomic_write_bytes(&blob_path, &disk_bytes)?;

    let (updated_blob, old_size, digest_updated) = if old_blob.is_empty() {
        (old_blob, 0, false)
    } else {
        update_file_plist_metadata(&old_blob, new_size, &sha1_digest)?
    };

    {
        let conn = Connection::open(&manifest_db_work_path).context("opening Manifest.db for update")?;
        conn.execute(
            "UPDATE Files SET file = ?1 WHERE fileID = ?2",
            rusqlite::params![&updated_blob, &file_id],
        )
        .context("updating Files.file in Manifest.db")?;
    }

    let manifest_reencrypted = if encrypted {
        let plain_db = fs::read(&manifest_db_work_path)
            .context("reading updated decrypted Manifest.db")?;
        let enc_db = backup
            .encrypt_manifest_db_bytes(&plain_db)
            .context("re-encrypting Manifest.db")?;
        atomic_write_bytes(&backup_dir.join("Manifest.db"), &enc_db)?;
        true
    } else {
        false
    };

    Ok(BackupFileReplaceReport {
        backup_dir: backup_dir.display().to_string(),
        file_id,
        domain,
        relative_path,
        encrypted,
        old_size,
        new_size,
        digest_updated,
        manifest_reencrypted,
    })
}

/// Delete a single file from a plain or encrypted iOS backup (removes the row from `Manifest.db`,
/// deletes `<xx>/<fileID>` on disk, and atomically re-encrypts `Manifest.db` when encrypted).
pub fn delete_backup_file(
    backup_dir: &Path,
    password: Option<&str>,
    target: &str,
    yes: bool,
) -> Result<BackupFileDeleteReport> {
    ensure!(yes, "pass --yes to confirm deleting from backup {}", backup_dir.display());

    let backup = open_backup(backup_dir, password)?;
    let encrypted = backup.is_encrypted();
    let manifest_db_work_path = backup.manifest_db_path().to_path_buf();

    let (file_id, domain, relative_path, _blob) = {
        let conn = Connection::open(&manifest_db_work_path).context("opening Manifest.db")?;
        resolve_target_file_id(&conn, target)?
    };
    ensure!(file_id.len() >= 2, "invalid fileID '{file_id}'");

    {
        let conn = Connection::open(&manifest_db_work_path).context("opening Manifest.db for delete")?;
        conn.execute(
            "DELETE FROM Files WHERE fileID = ?1",
            rusqlite::params![&file_id],
        )
        .context("deleting row from Manifest.db")?;
    }

    let blob_path = backup_dir.join(&file_id[..2]).join(&file_id);
    let removed_blob = if blob_path.exists() {
        fs::remove_file(&blob_path)
            .with_context(|| format!("removing blob {}", blob_path.display()))?;
        true
    } else {
        false
    };

    let manifest_reencrypted = if encrypted {
        let plain_db = fs::read(&manifest_db_work_path)
            .context("reading updated decrypted Manifest.db")?;
        let enc_db = backup
            .encrypt_manifest_db_bytes(&plain_db)
            .context("re-encrypting Manifest.db")?;
        atomic_write_bytes(&backup_dir.join("Manifest.db"), &enc_db)?;
        true
    } else {
        false
    };

    Ok(BackupFileDeleteReport {
        backup_dir: backup_dir.display().to_string(),
        file_id,
        domain,
        relative_path,
        encrypted,
        removed_blob,
        manifest_reencrypted,
    })
}

fn parse_plist_digest(blob: &[u8]) -> Option<Vec<u8>> {
    let val = plist::from_bytes::<plist::Value>(blob).ok()?;
    let dict = val.as_dictionary()?;
    let objects = dict.get("$objects")?.as_array()?;
    let root_idx = dict
        .get("$top")
        .and_then(|v| v.as_dictionary())
        .and_then(|d| d.get("root"))
        .and_then(|v| v.as_uid())
        .map(|u| u.get() as usize)
        .unwrap_or(1);
    let props = objects.get(root_idx)?.as_dictionary()?;
    let d_idx = props.get("Digest")?.as_uid()?.get() as usize;
    objects.get(d_idx)?.as_data().map(|b| b.to_vec())
}

fn sha1_file(path: &Path) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut f = fs::File::open(path)?;
    let mut hasher = Sha1::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().to_vec())
}

/// Verify the structural & cryptographic integrity of a plain or encrypted iOS backup:
/// checks root plists (`Status.plist` `SnapshotState`), missing `<xx>/<fileID>` blobs,
/// orphan on-disk blobs not referenced in `Manifest.db`, and (when `check_sha1` is true)
/// SHA-1 `Digest` verification against the on-disk payload files.
pub fn verify_backup_integrity(
    backup_dir: &Path,
    password: Option<&str>,
    check_sha1: bool,
    max_issues: usize,
) -> Result<BackupVerifyReport> {
    let has_manifest_plist = backup_dir.join("Manifest.plist").is_file();
    let has_info_plist = backup_dir.join("Info.plist").is_file();
    let status_path = backup_dir.join("Status.plist");
    let has_status_plist = status_path.is_file();
    let snapshot_state = if has_status_plist {
        plist::Value::from_file(&status_path)
            .ok()
            .and_then(|v| v.as_dictionary()?.get("SnapshotState")?.as_string().map(str::to_string))
    } else {
        None
    };

    let backup = open_backup(backup_dir, password)?;
    let encrypted = backup.is_encrypted();
    let conn = Connection::open_with_flags(
        backup.manifest_db_path(),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .context("opening Manifest.db for verification")?;

    let mut stmt = conn.prepare(
        "SELECT fileID, domain, relativePath, file FROM Files WHERE flags = 1",
    )?;

    let mut manifest_ids = std::collections::HashSet::new();
    let mut total_manifest_files = 0usize;
    let mut missing_blobs_count = 0usize;
    let mut digest_checked_count = 0usize;
    let mut digest_mismatch_count = 0usize;
    let mut missing_blobs = Vec::new();
    let mut digest_mismatches = Vec::new();

    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, Option<Vec<u8>>>(3)?.unwrap_or_default(),
        ))
    })?;

    for row in rows {
        let (file_id, domain, rel, blob) = row?;
        total_manifest_files += 1;
        manifest_ids.insert(file_id.clone());

        if file_id.len() < 2 {
            missing_blobs_count += 1;
            if max_issues == 0 || missing_blobs.len() < max_issues {
                missing_blobs.push(format!("{file_id} ({domain}:{rel})"));
            }
            continue;
        }
        let disk_path = backup_dir.join(&file_id[..2]).join(&file_id);
        if !disk_path.is_file() {
            missing_blobs_count += 1;
            if max_issues == 0 || missing_blobs.len() < max_issues {
                missing_blobs.push(format!("{file_id} ({domain}:{rel})"));
            }
            continue;
        }
        if check_sha1
            && !blob.is_empty()
            && let Some(expected_digest) = parse_plist_digest(&blob)
            && expected_digest.len() == 20
        {
            digest_checked_count += 1;
            match sha1_file(&disk_path) {
                Ok(actual) if actual == expected_digest => {}
                Ok(_) => {
                    digest_mismatch_count += 1;
                    if max_issues == 0 || digest_mismatches.len() < max_issues {
                        digest_mismatches.push(format!("{file_id} ({domain}:{rel})"));
                    }
                }
                Err(e) => {
                    digest_mismatch_count += 1;
                    if max_issues == 0 || digest_mismatches.len() < max_issues {
                        digest_mismatches.push(format!("{file_id} ({domain}:{rel}): read error {e}"));
                    }
                }
            }
        }
    }

    // Scan on-disk 2-hex directories for orphan blobs not referenced by Manifest.db
    let mut orphan_blobs_count = 0usize;
    let mut orphan_blobs = Vec::new();
    if let Ok(rd) = fs::read_dir(backup_dir) {
        for ent in rd.flatten() {
            let name = ent.file_name();
            let s = name.to_string_lossy();
            if s.len() == 2 && s.bytes().all(|b| b.is_ascii_hexdigit()) && ent.path().is_dir() {
                if let Ok(sub) = fs::read_dir(ent.path()) {
                    for f in sub.flatten() {
                        if f.file_type().is_ok_and(|t| t.is_file()) {
                            let fid = f.file_name().to_string_lossy().to_string();
                            if !manifest_ids.contains(&fid) {
                                orphan_blobs_count += 1;
                                if max_issues == 0 || orphan_blobs.len() < max_issues {
                                    orphan_blobs.push(format!("{s}/{fid}"));
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let status_ok = !has_status_plist
        || snapshot_state.as_deref().is_none_or(|s| s.eq_ignore_ascii_case("finished"));
    let ok = has_manifest_plist && status_ok && missing_blobs_count == 0 && digest_mismatch_count == 0;

    Ok(BackupVerifyReport {
        backup_dir: backup_dir.display().to_string(),
        ok,
        encrypted,
        has_manifest_plist,
        has_info_plist,
        has_status_plist,
        snapshot_state,
        total_manifest_files,
        missing_blobs_count,
        orphan_blobs_count,
        digest_checked_count,
        digest_mismatch_count,
        missing_blobs,
        orphan_blobs,
        digest_mismatches,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_file_plist(size: u64, digest: &[u8]) -> Vec<u8> {
        let mut root_props = plist::Dictionary::new();
        root_props.insert("Size".into(), plist::Value::Integer((size as i64).into()));
        root_props.insert("Digest".into(), plist::Value::Uid(plist::Uid::new(2)));

        let objects = vec![
            plist::Value::String("$null".into()),
            plist::Value::Dictionary(root_props),
            plist::Value::Data(digest.to_vec()),
        ];

        let mut top = plist::Dictionary::new();
        top.insert("root".into(), plist::Value::Uid(plist::Uid::new(1)));

        let mut outer = plist::Dictionary::new();
        outer.insert("$top".into(), plist::Value::Dictionary(top));
        outer.insert("$objects".into(), plist::Value::Array(objects));

        let mut buf = Vec::new();
        plist::to_writer_binary(&mut buf, &plist::Value::Dictionary(outer)).unwrap();
        buf
    }

    fn make_test_backup(dir: &Path) {
        fs::create_dir_all(dir.join("aa")).unwrap();
        fs::create_dir_all(dir.join("bb")).unwrap();

        let mut lockdown = plist::Dictionary::new();
        lockdown.insert("DeviceName".into(), plist::Value::String("Test".into()));
        lockdown.insert("ProductType".into(), plist::Value::String("iPhone16,2".into()));
        lockdown.insert("ProductVersion".into(), plist::Value::String("27.3".into()));
        lockdown.insert("BuildVersion".into(), plist::Value::String("24A000".into()));
        lockdown.insert("SerialNumber".into(), plist::Value::String("SN123".into()));
        lockdown.insert("UniqueDeviceID".into(), plist::Value::String("UDID-1".into()));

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

        fs::write(dir.join("aa/aa0001"), b"small").unwrap();
        fs::write(dir.join("bb/bb0002"), vec![42u8; 2048]).unwrap();

        let conn = Connection::open(dir.join("Manifest.db")).unwrap();
        conn.execute(
            "CREATE TABLE Files (fileID TEXT PRIMARY KEY, domain TEXT, relativePath TEXT, flags INTEGER, file BLOB)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO Files VALUES (?1, ?2, ?3, 1, ?4)",
            rusqlite::params!["aa0001", "HomeDomain", "Library/SMS/sms.db", make_file_plist(5, &[1, 2, 3])],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO Files VALUES (?1, ?2, ?3, 1, ?4)",
            rusqlite::params!["bb0002", "CameraRollDomain", "Media/DCIM/IMG_0001.MOV", make_file_plist(2048, &[4, 5, 6])],
        )
        .unwrap();
    }

    #[test]
    fn search_largest_replace_and_delete_roundtrip() {
        let base = std::env::temp_dir().join(format!("litunes_files_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let bk = base.join("bk");
        make_test_backup(&bk);

        // 1. Largest-first search
        let rep = search_backup_files(&bk, None, None, None, true, 10).unwrap();
        assert_eq!(rep.total_matched, 2);
        assert_eq!(rep.files[0].file_id, "bb0002");
        assert_eq!(rep.files[0].size, 2048);

        // 2. LIKE wildcard search
        let mov = search_backup_files(&bk, None, Some("CameraRoll%"), Some("%.MOV"), false, 10).unwrap();
        assert_eq!(mov.total_matched, 1);
        assert_eq!(mov.files[0].file_id, "bb0002");

        // 3. Replace file & verify updated Size + Digest + disk contents
        let replacement = base.join("new_sms.db");
        fs::write(&replacement, b"replaced-sms-payload-12345").unwrap();
        let rrep = replace_backup_file(&bk, None, "HomeDomain:Library/SMS/sms.db", &replacement, true).unwrap();
        assert_eq!(rrep.old_size, 5);
        assert_eq!(rrep.new_size, 26);
        assert!(rrep.digest_updated);
        assert_eq!(fs::read(bk.join("aa/aa0001")).unwrap(), b"replaced-sms-payload-12345");

        let after_rep = search_backup_files(&bk, None, Some("HomeDomain"), Some("%sms.db"), false, 10).unwrap();
        assert_eq!(after_rep.files[0].size, 26);

        // 4. Delete file & verify removed from both Manifest.db and disk
        let drep = delete_backup_file(&bk, None, "bb0002", true).unwrap();
        assert!(drep.removed_blob);
        assert!(!bk.join("bb/bb0002").exists());

        let final_rep = search_backup_files(&bk, None, None, None, false, 10).unwrap();
        assert_eq!(final_rep.total_matched, 1);

        let _ = fs::remove_dir_all(&base);
    }
}
