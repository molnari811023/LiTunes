//! Pure-Rust iOS backup extractor powered by `crabapple`.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use crabapple::{Authentication, Backup, backup::models::file::BackupFileEntry};
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Primary (domain, relative_path) target for every supported backup category.
pub const CATEGORY_TARGETS: &[(&str, &str, &str)] = &[
    ("messages", "HomeDomain", "Library/SMS/sms.db"),
    (
        "contacts",
        "HomeDomain",
        "Library/AddressBook/AddressBook.sqlitedb",
    ),
    (
        "contacts-images",
        "HomeDomain",
        "Library/AddressBook/AddressBookImages.sqlitedb",
    ),
    (
        "calls",
        "HomeDomain",
        "Library/CallHistoryDB/CallHistory.storedata",
    ),
    (
        "voicememos",
        "AppDomainGroup-group.com.apple.VoiceMemos.shared",
        "Recordings/CloudRecordings.db",
    ),
    (
        "notes",
        "AppDomainGroup-group.com.apple.notes",
        "NoteStore.sqlite",
    ),
    (
        "whatsapp",
        "AppDomainGroup-group.net.whatsapp.WhatsApp.shared",
        "ChatStorage.sqlite",
    ),
    (
        "safari-bookmarks",
        "HomeDomain",
        "Library/Safari/Bookmarks.db",
    ),
    ("safari-history", "HomeDomain", "Library/Safari/History.db"),
    ("safari-tabs", "HomeDomain", "Library/Safari/SafariTabs.db"),
    (
        "calendar",
        "HomeDomain",
        "Library/Calendar/Calendar.sqlitedb",
    ),
    ("health", "HealthDomain", "Health/healthdb_secure.sqlite"),
    (
        "journal",
        "AppDomainGroup-group.com.apple.moments",
        "Library/moments.sqlite",
    ),
    (
        "books-annotations",
        "AppDomain-com.apple.iBooks",
        "Documents/",
    ),
    (
        "preview-documents",
        "HomeDomain",
        "Library/Mobile Documents/com~apple~Preview/Documents/",
    ),
    (
        "iwork",
        "HomeDomain",
        "Library/Mobile Documents/com~apple~Pages/Documents/",
    ),
    (
        "podcasts",
        "AppDomainGroup-group.com.apple.podcasts",
        "Documents/MTLibrary.sqlite",
    ),
];

const CATEGORY_FALLBACKS: &[(&str, &str, &str)] = &[
    (
        "voicememos",
        "MediaDomain",
        "Library/Recordings/CloudRecordings.db",
    ),
    (
        "podcasts",
        "AppDomain-com.apple.podcasts",
        "Documents/MTLibrary.sqlite",
    ),
];

const AUXILIARY_TARGETS: &[(&str, &str, &str)] =
    &[("health", "HealthDomain", "Health/healthdb.sqlite")];

const SQLITE_SIBLINGS: &[&str] = &["", "-wal", "-shm"];

const BOOKS_DOMAINS: &[&str] = &[
    "AppDomain-com.apple.iBooks",
    "AppDomainGroup-group.com.apple.iBooks",
];
const BOOKS_PREFIXES: &[&str] = &["AEAnnotation_", "BKLibrary-"];

const PREVIEW_DOC_SOURCES: &[(&str, &str, &str)] = &[
    (
        "HomeDomain",
        "Library/Mobile Documents/com~apple~Preview/Documents/",
        "Preview",
    ),
    (
        "HomeDomain",
        "Library/Mobile Documents/com~apple~CloudDocs/",
        "iCloudDrive",
    ),
    (
        "AppDomainGroup-group.com.apple.FileProvider.LocalStorage",
        "File Provider Storage/",
        "OnMyiPhone",
    ),
    ("AppDomain-com.apple.Preview", "Documents/", "LocalPreview"),
];

const IWORK_DOC_SOURCES: &[(&str, &str, &str)] = &[
    (
        "HomeDomain",
        "Library/Mobile Documents/com~apple~Pages/Documents/",
        "Pages",
    ),
    (
        "HomeDomain",
        "Library/Mobile Documents/com~apple~Numbers/Documents/",
        "Numbers",
    ),
    (
        "HomeDomain",
        "Library/Mobile Documents/com~apple~Keynote/Documents/",
        "Keynote",
    ),
    ("AppDomain-com.apple.Pages", "Documents/", "LocalPages"),
    ("AppDomain-com.apple.Numbers", "Documents/", "LocalNumbers"),
    ("AppDomain-com.apple.Keynote", "Documents/", "LocalKeynote"),
];

#[derive(Debug, Clone, Serialize)]
pub struct ManifestFile {
    pub relative_path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExtractCategoryReport {
    pub name: String,
    pub present: bool,
    pub files: Vec<ManifestFile>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExtractManifest {
    pub backup_dir: String,
    pub output_dir: String,
    pub udid: String,
    pub encrypted: bool,
    pub categories: Vec<ExtractCategoryReport>,
}

#[derive(Debug, Clone)]
pub struct ExtractOutput {
    pub report: Value,
    pub human_log: String,
}

/// Locate the `<root>/<UDID>` directory containing `Manifest.plist`.
pub fn locate_udid_backup(root: &Path, udid: Option<&str>) -> Result<PathBuf> {
    if root.join("Manifest.plist").exists() {
        return Ok(root.to_path_buf());
    }
    if let Some(u) = udid {
        let cand = root.join(u);
        if cand.join("Manifest.plist").exists() {
            return Ok(cand);
        }
    }
    let mut candidates = Vec::new();
    if let Ok(rd) = fs::read_dir(root) {
        for ent in rd.flatten() {
            let p = ent.path();
            if p.is_dir() && p.join("Manifest.plist").exists() {
                candidates.push(p);
            }
        }
    }
    if candidates.len() == 1 {
        return Ok(candidates.remove(0));
    }
    bail!(
        "Could not locate a unique backup directory under {}; pass --udid or point directly to <root>/<UDID>",
        root.display()
    );
}

/// Resolve `base_dir / rel_path` while rejecting path traversal (`..`, absolute paths, drive prefixes).
pub fn safe_dest(base_dir: &Path, rel_path: &str) -> Option<PathBuf> {
    let raw = rel_path.replace('\\', "/");
    if raw.is_empty() || raw.starts_with('/') {
        return None;
    }
    let mut parts = Vec::new();
    for comp in Path::new(&raw).components() {
        match comp {
            Component::Normal(os) => {
                let s = os.to_string_lossy();
                if s.is_empty() || s == "." || s == ".." || s.contains(':') {
                    return None;
                }
                parts.push(os.to_os_string());
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if parts.is_empty() {
        return None;
    }
    let mut out = base_dir.to_path_buf();
    for p in parts {
        out.push(p);
    }
    Some(out)
}

fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn manifest_file(out_dir: &Path, path: &Path) -> Result<ManifestFile> {
    let rel = path
        .strip_prefix(out_dir)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/");
    let size = fs::metadata(path)?.len();
    let sha256 = sha256_file(path)?;
    Ok(ManifestFile {
        relative_path: rel,
        size,
        sha256,
    })
}

fn is_backup_encrypted(backup_dir: &Path) -> Result<bool> {
    let mp = plist::Value::from_file(backup_dir.join("Manifest.plist"))
        .with_context(|| format!("reading {}/Manifest.plist", backup_dir.display()))?;
    Ok(mp
        .as_dictionary()
        .and_then(|d| d.get("IsEncrypted"))
        .and_then(|v| v.as_boolean())
        .unwrap_or(false))
}

fn find_file_id(conn: &Connection, domain: &str, relative_path: &str) -> Result<Option<String>> {
    let mut stmt = conn
        .prepare_cached("SELECT fileID FROM Files WHERE domain = ?1 AND relativePath = ?2 LIMIT 1")?;
    let mut rows = stmt.query([domain, relative_path])?;
    if let Some(row) = rows.next()? {
        Ok(Some(row.get::<_, String>(0)?))
    } else {
        Ok(None)
    }
}

fn list_domain_file_ids(
    conn: &Connection,
    domain: &str,
    like_prefix: &str,
) -> Result<Vec<(String, String)>> {
    let pattern = format!("{like_prefix}%");
    let mut stmt = conn.prepare_cached(
        "SELECT fileID, relativePath FROM Files WHERE domain = ?1 AND relativePath LIKE ?2 AND flags = 1",
    )?;
    let rows = stmt.query_map([domain, pattern.as_str()], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

fn extract_one_entry(backup: &Backup, entry: &BackupFileEntry, dest: &Path) -> Result<()> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    if backup.is_encrypted() && entry.metadata.encryption_key.is_some() {
        let mut reader = backup
            .decrypt_entry_stream(entry)
            .with_context(|| format!("decrypting {} ({})", entry.relative_path, entry.file_id))?;
        let mut out = File::create(dest)
            .with_context(|| format!("creating {}", dest.display()))?;
        io::copy(&mut reader, &mut out)?;
    } else {
        let src = backup.backup_path.join(entry.source());
        if !src.exists() {
            bail!("Backup object missing: {}", src.display());
        }
        fs::copy(&src, dest)
            .with_context(|| format!("copying {} -> {}", src.display(), dest.display()))?;
    }
    Ok(())
}

fn extract_with_siblings(
    backup: &Backup,
    conn: &Connection,
    out_dir: &Path,
    domain: &str,
    rel: &str,
    target_sub: &str,
    entry_rep: &mut ExtractCategoryReport,
    log: &mut Vec<String>,
) -> Result<bool> {
    let rel_path = Path::new(rel);
    let parent = rel_path.parent().and_then(|p| {
        if p.as_os_str().is_empty() {
            None
        } else {
            Some(p.to_string_lossy().replace('\\', "/"))
        }
    });
    let base = rel_path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| rel.to_string());

    let mut copied = false;
    for suffix in SQLITE_SIBLINGS {
        let candidate = match &parent {
            Some(p) => format!("{p}/{base}{suffix}"),
            None => format!("{base}{suffix}"),
        };
        let Some(fid) = find_file_id(conn, domain, &candidate)? else {
            continue;
        };
        let file_entry = backup
            .get_file(&fid)
            .with_context(|| format!("loading Manifest.db entry {fid}"))?;
        let dest = out_dir.join(target_sub).join(format!("{base}{suffix}"));
        extract_one_entry(backup, &file_entry, &dest)?;
        let mf = manifest_file(out_dir, &dest)?;
        log.push(format!("    + {} ({} B)", mf.relative_path, mf.size));
        entry_rep.files.push(mf);
        copied = true;
    }
    Ok(copied)
}

fn summarize_extracted(out_dir: &Path, log: &mut Vec<String>) {
    let count_sql = |db: &Path, sql: &str| -> Option<i64> {
        if !db.exists() {
            return None;
        }
        let con = Connection::open_with_flags(
            db,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .ok()?;
        con.query_row(sql, [], |r| r.get::<_, i64>(0)).ok()
    };

    let checks: &[(&str, &str, &str)] = &[
        ("messages/sms.db", "messages", "SELECT COUNT(*) FROM message"),
        (
            "contacts/AddressBook.sqlitedb",
            "contacts",
            "SELECT COUNT(*) FROM ABPerson",
        ),
        (
            "calls/CallHistory.storedata",
            "calls",
            "SELECT COUNT(*) FROM ZCALLRECORD",
        ),
        (
            "voicememos/CloudRecordings.db",
            "voicememos",
            "SELECT COUNT(*) FROM ZCLOUDRECORDING",
        ),
        (
            "notes/NoteStore.sqlite",
            "notes",
            "SELECT COUNT(*) FROM ZICCLOUDSYNCINGOBJECT WHERE ZTITLE1 IS NOT NULL",
        ),
        (
            "whatsapp/ChatStorage.sqlite",
            "whatsapp",
            "SELECT COUNT(*) FROM ZWAMESSAGE",
        ),
        (
            "safari-bookmarks/Bookmarks.db",
            "safari-bookmarks",
            "SELECT COUNT(*) FROM bookmarks",
        ),
        (
            "safari-history/History.db",
            "safari-history",
            "SELECT COUNT(*) FROM history_items",
        ),
        (
            "safari-tabs/SafariTabs.db",
            "safari-tabs",
            "SELECT COUNT(*) FROM tabs",
        ),
        (
            "calendar/Calendar.sqlitedb",
            "calendar",
            "SELECT COUNT(*) FROM CalendarItem",
        ),
        (
            "health/healthdb_secure.sqlite",
            "health",
            "SELECT COUNT(*) FROM samples",
        ),
        (
            "journal/Library/moments.sqlite",
            "journal",
            "SELECT COUNT(*) FROM ZJOURNALENTRYMO",
        ),
    ];

    for (rel, label, sql) in checks {
        let db = out_dir.join(rel);
        if let Some(val) = count_sql(&db, sql) {
            log.push(format!("  [{label}] {val} record(s) -> {}", db.display()));
        }
    }

    let books_dir = out_dir.join("books-annotations");
    if let Ok(rd) = fs::read_dir(&books_dir) {
        let mut dbs: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.starts_with("AEAnnotation") && n.ends_with(".sqlite"))
                    .unwrap_or(false)
            })
            .collect();
        dbs.sort();
        for db in dbs {
            if let Some(val) = count_sql(&db, "SELECT COUNT(*) FROM ZAEANNOTATION") {
                log.push(format!(
                    "  [books-annotations] {val} record(s) -> {}",
                    db.display()
                ));
            }
        }
    }

    for dir_cat in ["preview-documents", "iwork"] {
        let pdir = out_dir.join(dir_cat);
        if pdir.is_dir() {
            let mut count = 0usize;
            let mut stack = vec![pdir.clone()];
            while let Some(d) = stack.pop() {
                if let Ok(rd) = fs::read_dir(&d) {
                    for ent in rd.flatten() {
                        let p = ent.path();
                        if p.is_dir() {
                            stack.push(p);
                        } else if p.is_file() {
                            count += 1;
                        }
                    }
                }
            }
            if count > 0 {
                log.push(format!(
                    "  [{dir_cat}] {count} file(s) -> {}",
                    pdir.display()
                ));
            }
        }
    }
}

/// Extract one category (or `"all"`) from an encrypted or unencrypted iOS backup.
pub fn extract_backup(
    backup_dir: &Path,
    output_dir: &Path,
    category: Option<&str>,
    password: Option<&str>,
    udid: Option<&str>,
) -> Result<ExtractOutput> {
    let bkp_dir = locate_udid_backup(backup_dir, udid)?;
    let out_dir = output_dir.to_path_buf();
    fs::create_dir_all(&out_dir)
        .with_context(|| format!("creating output directory {}", out_dir.display()))?;

    let encrypted = is_backup_encrypted(&bkp_dir)?;
    let effective_password = password
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| std::env::var("BACKUP_PASSWORD").ok().filter(|s| !s.is_empty()));

    let auth = if encrypted {
        match effective_password {
            Some(pw) => Authentication::Password(pw),
            None => bail!(
                "A backup titkosított: nyomj 'p'-t a jelszó megadásához (vagy add meg `-p <jelszó>`-val)."
            ),
        }
    } else {
        Authentication::None
    };

    let backup = Backup::open(&bkp_dir, &auth).map_err(|e| anyhow!("Backup megnyitási hiba: {e}"))?;
    let conn = backup
        .manifest_db
        .db()
        .map_err(|e| anyhow!("Manifest.db megnyitási hiba: {e}"))?;

    let selected_cat = category.unwrap_or("all");
    let cats: Vec<(&str, &str, &str)> = if selected_cat == "all" {
        CATEGORY_TARGETS.to_vec()
    } else {
        let Some(found) = CATEGORY_TARGETS.iter().find(|(c, _, _)| *c == selected_cat) else {
            bail!("Ismeretlen backup kategória: {selected_cat}");
        };
        vec![*found]
    };

    let mut log = Vec::new();
    let mut manifest = ExtractManifest {
        backup_dir: bkp_dir.display().to_string(),
        output_dir: out_dir.display().to_string(),
        udid: bkp_dir
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default(),
        encrypted,
        categories: Vec::new(),
    };

    for (cat, orig_domain, orig_rel) in cats {
        let mut entry_rep = ExtractCategoryReport {
            name: cat.to_string(),
            present: false,
            files: Vec::new(),
            warnings: Vec::new(),
        };
        let target_sub = if cat == "contacts-images" {
            "contacts"
        } else {
            cat
        };

        if cat == "books-annotations" {
            let mut seen = HashSet::new();
            for bdomain in BOOKS_DOMAINS {
                for (_fid, child) in list_domain_file_ids(&conn, bdomain, orig_rel)? {
                    let Some(name) = Path::new(&child).file_name().and_then(|n| n.to_str()) else {
                        continue;
                    };
                    if seen.contains(name) || !name.ends_with(".sqlite") {
                        continue;
                    }
                    if !BOOKS_PREFIXES.iter().any(|p| name.starts_with(p)) {
                        continue;
                    }
                    seen.insert(name.to_string());
                    extract_with_siblings(
                        &backup,
                        &conn,
                        &out_dir,
                        bdomain,
                        &child,
                        target_sub,
                        &mut entry_rep,
                        &mut log,
                    )?;
                }
            }
            if !seen.is_empty() {
                entry_rep.present = true;
            } else {
                entry_rep
                    .warnings
                    .push("no AEAnnotation*/BKLibrary* database found".into());
                log.push(format!(
                    "  [{cat}] not present in backup ({orig_domain}: {orig_rel})"
                ));
            }
            manifest.categories.push(entry_rep);
            continue;
        }

        if cat == "preview-documents" || cat == "iwork" {
            let sources = if cat == "iwork" {
                IWORK_DOC_SOURCES
            } else {
                PREVIEW_DOC_SOURCES
            };
            let mut copied_docs = 0usize;
            let mut skipped_stubs = 0usize;
            for (pdomain, prefix, subdir) in sources {
                for (fid, child) in list_domain_file_ids(&conn, pdomain, prefix)? {
                    let rel_after = child.strip_prefix(prefix).unwrap_or(&child);
                    if rel_after.is_empty()
                        || rel_after.split('/').any(|part| part.starts_with('.'))
                    {
                        continue;
                    }
                    let file_entry = backup
                        .get_file(&fid)
                        .with_context(|| format!("loading Manifest.db entry {fid}"))?;
                    if file_entry.metadata.size == 0 {
                        skipped_stubs += 1;
                        continue;
                    }
                    let Some(dest) = safe_dest(&out_dir.join(target_sub).join(subdir), rel_after)
                    else {
                        entry_rep
                            .warnings
                            .push(format!("skipped unsafe path: {child}"));
                        continue;
                    };
                    extract_one_entry(&backup, &file_entry, &dest)?;
                    entry_rep.files.push(manifest_file(&out_dir, &dest)?);
                    copied_docs += 1;
                }
            }
            if copied_docs > 0 {
                entry_rep.present = true;
                let label = if cat == "iwork" {
                    "iWork (Pages/Numbers/Keynote)"
                } else {
                    "preview/document"
                };
                log.push(format!("    + {copied_docs} {label} file(s)"));
                if skipped_stubs > 0 {
                    entry_rep.warnings.push(format!(
                        "skipped {skipped_stubs} 0-byte iCloud-only stub file(s)"
                    ));
                }
            } else {
                let msg = if cat == "iwork" {
                    "no Pages, Numbers, or Keynote files found in backup"
                } else {
                    "no Preview or local document files found in backup"
                };
                entry_rep.warnings.push(msg.into());
                log.push(format!("  [{cat}] not present in backup"));
            }
            manifest.categories.push(entry_rep);
            continue;
        }

        let mut domain = orig_domain;
        let mut rel = orig_rel;
        let mut found = find_file_id(&conn, domain, rel)?;
        if found.is_none() {
            if let Some((_, fdomain, frel)) = CATEGORY_FALLBACKS.iter().find(|(c, _, _)| *c == cat)
            {
                found = find_file_id(&conn, fdomain, frel)?;
                if found.is_some() {
                    domain = fdomain;
                    rel = frel;
                }
            }
        }
        if found.is_none() {
            entry_rep
                .warnings
                .push(format!("not found: {domain}: {rel}"));
            log.push(format!("  [{cat}] not present in backup ({domain}: {rel})"));
            manifest.categories.push(entry_rep);
            continue;
        }
        entry_rep.present = true;

        if cat == "journal" {
            for (fid, child) in list_domain_file_ids(&conn, domain, "")? {
                let Some(dest) = safe_dest(&out_dir.join(target_sub), &child) else {
                    entry_rep
                        .warnings
                        .push(format!("skipped unsafe path: {child}"));
                    continue;
                };
                let file_entry = backup
                    .get_file(&fid)
                    .with_context(|| format!("loading Manifest.db entry {fid}"))?;
                extract_one_entry(&backup, &file_entry, &dest)?;
                let mf = manifest_file(&out_dir, &dest)?;
                log.push(format!("    + {} ({} B)", mf.relative_path, mf.size));
                entry_rep.files.push(mf);
            }
        } else {
            if !extract_with_siblings(
                &backup,
                &conn,
                &out_dir,
                domain,
                rel,
                target_sub,
                &mut entry_rep,
                &mut log,
            )? {
                entry_rep
                    .warnings
                    .push(format!("empty extraction: {domain}: {rel}"));
            }
            for (_, aux_domain, aux_rel) in AUXILIARY_TARGETS.iter().filter(|(c, _, _)| *c == cat) {
                extract_with_siblings(
                    &backup,
                    &conn,
                    &out_dir,
                    aux_domain,
                    aux_rel,
                    target_sub,
                    &mut entry_rep,
                    &mut log,
                )?;
            }
        }

        if cat == "calendar" {
            for (fid, child) in
                list_domain_file_ids(&conn, domain, "Library/Calendar/Attachments/")?
            {
                let relative = child
                    .strip_prefix("Library/Calendar/")
                    .unwrap_or_else(|| Path::new(&child).file_name().and_then(|s| s.to_str()).unwrap_or(&child));
                let Some(dest) = safe_dest(&out_dir.join(target_sub), relative) else {
                    entry_rep
                        .warnings
                        .push(format!("skipped unsafe path: {child}"));
                    continue;
                };
                let file_entry = backup.get_file(&fid)?;
                extract_one_entry(&backup, &file_entry, &dest)?;
                let mf = manifest_file(&out_dir, &dest)?;
                log.push(format!("    + {} ({} B)", mf.relative_path, mf.size));
                entry_rep.files.push(mf);
            }
        }

        if cat == "voicememos" {
            let vm_sources = [
                (
                    "AppDomainGroup-group.com.apple.VoiceMemos.shared",
                    "Recordings/",
                ),
                ("MediaDomain", "Library/Recordings/"),
            ];
            let mut seen = HashSet::new();
            let mut copied_audio = 0usize;
            for (vm_domain, vm_prefix) in vm_sources {
                for (fid, audio_rel) in list_domain_file_ids(&conn, vm_domain, vm_prefix)? {
                    let rel_path = Path::new(&audio_rel);
                    let ext = rel_path
                        .extension()
                        .and_then(|e| e.to_str())
                        .map(|e| e.to_ascii_lowercase())
                        .unwrap_or_default();
                    if !matches!(ext.as_str(), "m4a" | "qta" | "caf" | "wav" | "aac") {
                        continue;
                    }
                    if audio_rel.split('/').any(|p| p == "ApplicationAssets") {
                        continue;
                    }
                    let Some(name) = rel_path.file_name().and_then(|s| s.to_str()) else {
                        continue;
                    };
                    if !seen.insert(name.to_string()) {
                        continue;
                    }
                    let dest = out_dir.join("voicememos").join(name);
                    let file_entry = backup.get_file(&fid)?;
                    extract_one_entry(&backup, &file_entry, &dest)?;
                    let mf = manifest_file(&out_dir, &dest)?;
                    log.push(format!("    + {} ({} B)", mf.relative_path, mf.size));
                    entry_rep.files.push(mf);
                    copied_audio += 1;
                }
            }
            if copied_audio == 0 {
                entry_rep
                    .warnings
                    .push("no Voice Memos audio files found".into());
            }
        }

        if cat == "messages" {
            let mut jobs = Vec::new();
            for att_domain in [domain, "MediaDomain"] {
                for prefix in ["Library/SMS/Attachments/", "Library/SMS/Parts/"] {
                    for (fid, child) in list_domain_file_ids(&conn, att_domain, prefix)? {
                        let Some(rel_after) = child.strip_prefix("Library/SMS/") else {
                            continue;
                        };
                        if rel_after.is_empty() {
                            continue;
                        }
                        let Some(dest) = safe_dest(&out_dir.join(target_sub), rel_after) else {
                            entry_rep
                                .warnings
                                .push(format!("skipped unsafe path: {child}"));
                            continue;
                        };
                        let file_entry = backup.get_file(&fid)?;
                        match prepare_extract_job(&backup, &file_entry, dest, child) {
                            Ok(job) => jobs.push(job),
                            Err(e) => entry_rep.warnings.push(e),
                        }
                    }
                }
            }
            let (att_files, att_warns) = run_extract_jobs_parallel(jobs, &out_dir, 0);
            let copied_attachments = att_files.len();
            entry_rep.files.extend(att_files);
            entry_rep.warnings.extend(att_warns);
            if copied_attachments > 0 {
                log.push(format!("    + {copied_attachments} message attachment(s)"));
            }
        }

        if cat == "notes" {
            let mut jobs = Vec::new();
            for (fid, child) in list_domain_file_ids(&conn, domain, "Accounts/")? {
                if !child.split('/').any(|p| p == "Media") {
                    continue;
                }
                let Some(dest) = safe_dest(&out_dir.join(target_sub), &child) else {
                    entry_rep
                        .warnings
                        .push(format!("skipped unsafe path: {child}"));
                    continue;
                };
                let file_entry = backup.get_file(&fid)?;
                match prepare_extract_job(&backup, &file_entry, dest, child) {
                    Ok(job) => jobs.push(job),
                    Err(e) => entry_rep.warnings.push(e),
                }
            }
            let (note_files, note_warns) = run_extract_jobs_parallel(jobs, &out_dir, 0);
            let copied_media = note_files.len();
            entry_rep.files.extend(note_files);
            entry_rep.warnings.extend(note_warns);
            if copied_media > 0 {
                log.push(format!("    + {copied_media} note media file(s)"));
            }
        }

        if cat == "whatsapp" {
            let mut jobs = Vec::new();
            for (fid, child) in list_domain_file_ids(&conn, domain, "Message/Media/")? {
                let lower = child.to_ascii_lowercase();
                if lower.ends_with(".thumb") || lower.ends_with(".mmsthumb") {
                    continue;
                }
                let rel_after = child.strip_prefix("Message/").unwrap_or(&child);
                let Some(dest) = safe_dest(&out_dir.join(target_sub), rel_after) else {
                    entry_rep
                        .warnings
                        .push(format!("skipped unsafe path: {child}"));
                    continue;
                };
                let file_entry = backup.get_file(&fid)?;
                match prepare_extract_job(&backup, &file_entry, dest, child) {
                    Ok(job) => jobs.push(job),
                    Err(e) => entry_rep.warnings.push(e),
                }
            }
            let (wa_files, wa_warns) = run_extract_jobs_parallel(jobs, &out_dir, 0);
            let copied_wa_media = wa_files.len();
            entry_rep.files.extend(wa_files);
            entry_rep.warnings.extend(wa_warns);
            if copied_wa_media > 0 {
                log.push(format!("    + {copied_wa_media} whatsapp media file(s)"));
            }
        }

        manifest.categories.push(entry_rep);
    }

    log.push("Extraction complete:".into());
    summarize_extracted(&out_dir, &mut log);

    let report = serde_json::to_value(&manifest)?;
    Ok(ExtractOutput {
        report,
        human_log: log.join("\n"),
    })
}

/// Filter options for custom file/domain backup extraction (`--file`, `--domain`, `--relative`, `--workers`).
#[derive(Debug, Clone, Default)]
pub struct CustomExtractFilter<'a> {
    /// Case-insensitive substring filter on `Files.relativePath` (e.g. `"sms.db"`).
    pub file_pattern: Option<&'a str>,
    /// Case-insensitive substring filter on `Files.domain` (e.g. `"AppDomain-com.apple.Maps"`).
    pub domain_pattern: Option<&'a str>,
    /// Preserve original `<domain>/<relativePath>` hierarchy instead of flat `<fileID>--<name>`.
    pub preserve_relative: bool,
    /// Number of worker threads for parallel decryption/copy (`0` = auto CPU cores).
    pub workers: usize,
}

enum ExtractJobKind {
    Encrypted(crabapple::backup::crypto::AesCbcDecryptReader<std::io::BufReader<File>>),
    PlainCopy(PathBuf),
}

struct ExtractJob {
    label: String,
    dest: PathBuf,
    kind: ExtractJobKind,
}

fn effective_workers(requested: usize) -> usize {
    if requested > 0 {
        return requested.clamp(1, 32);
    }
    std::thread::available_parallelism()
        .map(|n| n.get().clamp(1, 8))
        .unwrap_or(2)
}

fn run_extract_jobs_parallel(
    jobs: Vec<ExtractJob>,
    out_dir: &Path,
    workers: usize,
) -> (Vec<ManifestFile>, Vec<String>) {
    if jobs.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let worker_count = effective_workers(workers).min(jobs.len());
    if worker_count <= 1 {
        let mut files = Vec::with_capacity(jobs.len());
        let mut warnings = Vec::new();
        for job in jobs {
            match run_single_job(job, out_dir) {
                Ok(mf) => files.push(mf),
                Err(e) => warnings.push(e),
            }
        }
        return (files, warnings);
    }

    let queue = std::sync::Mutex::new(jobs.into_iter());
    let out_files = std::sync::Mutex::new(Vec::<ManifestFile>::new());
    let out_warnings = std::sync::Mutex::new(Vec::<String>::new());

    std::thread::scope(|s| {
        for _ in 0..worker_count {
            s.spawn(|| loop {
                let next_job = {
                    let Ok(mut guard) = queue.lock() else {
                        break;
                    };
                    guard.next()
                };
                let Some(job) = next_job else {
                    break;
                };
                match run_single_job(job, out_dir) {
                    Ok(mf) => {
                        if let Ok(mut f) = out_files.lock() {
                            f.push(mf);
                        }
                    }
                    Err(e) => {
                        if let Ok(mut w) = out_warnings.lock() {
                            w.push(e);
                        }
                    }
                }
            });
        }
    });

    let files = out_files.into_inner().unwrap_or_default();
    let warnings = out_warnings.into_inner().unwrap_or_default();
    (files, warnings)
}

fn run_single_job(job: ExtractJob, out_dir: &Path) -> std::result::Result<ManifestFile, String> {
    if let Some(parent) = job.dest.parent()
        && let Err(e) = fs::create_dir_all(parent)
    {
        return Err(format!("creating dir for {}: {e}", job.label));
    }
    match job.kind {
        ExtractJobKind::Encrypted(mut reader) => {
            let mut out = File::create(&job.dest)
                .map_err(|e| format!("creating {} for {}: {e}", job.dest.display(), job.label))?;
            io::copy(&mut reader, &mut out)
                .map_err(|e| format!("decrypting {}: {e}", job.label))?;
        }
        ExtractJobKind::PlainCopy(src) => {
            if !src.exists() {
                return Err(format!("missing backup object for {}: {}", job.label, src.display()));
            }
            fs::copy(&src, &job.dest)
                .map_err(|e| format!("copying {}: {e}", job.label))?;
        }
    }
    manifest_file(out_dir, &job.dest).map_err(|e| format!("hashing {}: {e}", job.label))
}

fn prepare_extract_job(
    backup: &Backup,
    entry: &BackupFileEntry,
    dest: PathBuf,
    label: String,
) -> std::result::Result<ExtractJob, String> {
    if backup.is_encrypted() && entry.metadata.encryption_key.is_some() {
        let reader = backup
            .decrypt_entry_stream(entry)
            .map_err(|e| format!("preparing decryption for {label}: {e}"))?;
        Ok(ExtractJob {
            label,
            dest,
            kind: ExtractJobKind::Encrypted(reader),
        })
    } else {
        Ok(ExtractJob {
            label,
            dest,
            kind: ExtractJobKind::PlainCopy(backup.backup_path.join(entry.source())),
        })
    }
}

/// Extract arbitrary files from an iOS backup matching `--file` and/or `--domain` substrings,
/// optionally preserving the original `<domain>/<relativePath>` tree (`--relative`) and using
/// multiple worker threads (`--workers`) for parallel decryption.
pub fn extract_backup_filtered(
    backup_root: &Path,
    udid: Option<&str>,
    password: Option<&str>,
    output_dir: &Path,
    filter: &CustomExtractFilter<'_>,
) -> Result<ExtractOutput> {
    let backup_dir = locate_udid_backup(backup_root, udid)?;
    let encrypted = is_backup_encrypted(&backup_dir)?;
    let auth = if encrypted {
        let pw = password
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("Backup is encrypted — pass a backup password"))?;
        Authentication::Password(pw.to_string())
    } else {
        Authentication::None
    };

    let backup = Backup::open(&backup_dir, &auth)
        .map_err(|e| anyhow!("opening backup {}: {e}", backup_dir.display()))?;
    let out_dir = output_dir.to_path_buf();
    fs::create_dir_all(&out_dir)?;

    let conn = Connection::open_with_flags(
        backup.manifest_db_path(),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .context("opening decrypted Manifest.db")?;

    let file_pat = filter.file_pattern.map(|s| s.to_ascii_lowercase());
    let dom_pat = filter.domain_pattern.map(|s| s.to_ascii_lowercase());

    let mut stmt =
        conn.prepare("SELECT fileID, domain, relativePath FROM Files WHERE flags = 1")?;
    let mut rows = stmt.query([])?;
    let mut jobs = Vec::new();
    let mut skipped = Vec::new();

    while let Some(row) = rows.next()? {
        let fid: String = row.get(0)?;
        let domain: String = row.get(1)?;
        let rel: String = row.get(2)?;
        if let Some(ref dp) = dom_pat
            && !domain.to_ascii_lowercase().contains(dp)
        {
            continue;
        }
        if let Some(ref fp) = file_pat
            && !rel.to_ascii_lowercase().contains(fp)
        {
            continue;
        }
        let dest = if filter.preserve_relative {
            let safe_dom = domain.replace(['/', '\\', ':'], "_");
            match safe_dest(&out_dir.join(safe_dom), &rel) {
                Some(d) => d,
                None => {
                    skipped.push(format!("unsafe path: {domain}/{rel}"));
                    continue;
                }
            }
        } else {
            let leaf = Path::new(&rel)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("file");
            let safe_leaf = leaf.replace(['/', '\\', ':', '\0'], "_");
            out_dir.join(format!("{fid}--{safe_leaf}"))
        };
        let label = format!("{domain}/{rel}");
        match backup.get_file(&fid) {
            Ok(entry) => match prepare_extract_job(&backup, &entry, dest, label) {
                Ok(job) => jobs.push(job),
                Err(e) => skipped.push(e),
            },
            Err(e) => skipped.push(format!("{label}: {e}")),
        }
    }

    let total_matched = jobs.len();
    let workers = effective_workers(filter.workers);
    let (files, mut warnings) = run_extract_jobs_parallel(jobs, &out_dir, workers);
    warnings.extend(skipped);

    if !warnings.is_empty() {
        let _ = fs::write(out_dir.join("skipped.txt"), warnings.join("\n") + "\n");
    }

    let mut log = vec![
        format!(
            "Custom backup extraction: {} matched, {} extracted, {} skipped ({} worker(s))",
            total_matched,
            files.len(),
            warnings.len(),
            workers
        ),
    ];
    for f in files.iter().take(40) {
        log.push(format!("  + {} ({} B)", f.relative_path, f.size));
    }
    if files.len() > 40 {
        log.push(format!("  ... and {} more file(s)", files.len() - 40));
    }

    let resolved_udid = backup_dir
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let manifest = ExtractManifest {
        backup_dir: backup_dir.display().to_string(),
        output_dir: out_dir.display().to_string(),
        udid: resolved_udid,
        encrypted,
        categories: vec![ExtractCategoryReport {
            name: "custom".to_string(),
            present: !files.is_empty(),
            files,
            warnings,
        }],
    };

    Ok(ExtractOutput {
        report: serde_json::to_value(&manifest)?,
        human_log: log.join("\n"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_dest_rejects_traversal() {
        let base = Path::new("/tmp/test-out");
        assert!(safe_dest(base, "../etc/passwd").is_none());
        assert!(safe_dest(base, "/etc/passwd").is_none());
        assert!(safe_dest(base, "a/../../b").is_none());
        assert!(safe_dest(base, "C:/Windows").is_none());
        assert_eq!(
            safe_dest(base, "Attachments/01/photo.jpg"),
            Some(base.join("Attachments").join("01").join("photo.jpg"))
        );
    }
}
