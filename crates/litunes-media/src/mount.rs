//! Virtual iPhone Media Drive (`ifuse` + `MediaLibrary.sqlitedb` + AFC symlink tree + `ffmpeg` cover-embedded export).

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::symlink;
#[cfg(windows)]
fn symlink(_src: &Path, _dst: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "symlink mount is only supported on Linux/macOS",
    ))
}
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Debug, Serialize)]
pub struct MountReport {
    pub action: String,
    pub afc_mount: String,
    pub out_dir: Option<String>,
    pub export_dir: Option<String>,
    pub total: usize,
    pub counts: BTreeMap<String, usize>,
}

fn safe_name(s: &str) -> String {
    litunes_core::sanitize_filename(s, "Unknown")
}

fn media_type_folder(mtype: i64) -> &'static str {
    match mtype {
        8 => "Music",
        2 => "Audiobooks",
        4 => "Podcasts",
        32 | 2048 => "Movies",
        _ => "Other",
    }
}

fn unique_symlink(src: &Path, dst: &Path) -> bool {
    if !src.exists() {
        return false;
    }
    if let Some(parent) = dst.parent() {
        if fs::create_dir_all(parent).is_err() {
            return false;
        }
    }
    let mut target = dst.to_path_buf();
    if fs::symlink_metadata(&target).is_ok() {
        let stem = dst.file_stem().and_then(|s| s.to_str()).unwrap_or("item");
        let ext = dst
            .extension()
            .and_then(|s| s.to_str())
            .map(|e| format!(".{e}"))
            .unwrap_or_default();
        let src_stem = src.file_stem().and_then(|s| s.to_str()).unwrap_or("dup");
        if let Some(parent) = dst.parent() {
            target = parent.join(format!("{stem}_{src_stem}{ext}"));
        }
        if fs::symlink_metadata(&target).is_ok() {
            return false;
        }
    }
    symlink(src, &target).is_ok()
}

fn detect_image_ext(path: &Path) -> &'static str {
    match fs::read(path).ok().as_deref().and_then(crate::cover::sniff) {
        Some("jpeg") => ".jpg",
        Some("png") => ".png",
        Some("gif") => ".gif",
        Some("bmp") => ".bmp",
        Some("tiff") => ".tiff",
        Some("webp") => ".webp",
        _ => ".bin",
    }
}

fn has_bin(name: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&path_var) {
        let cand = dir.join(name);
        if !cand.is_file() {
            continue;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Ok(meta) = fs::metadata(&cand)
                && meta.permissions().mode() & 0o111 != 0
            {
                return true;
            }
        }
        #[cfg(not(unix))]
        return true;
    }
    false
}

fn embed_cover_with_lofty(dst_audio: &Path, jpeg_bytes: Vec<u8>) -> bool {
    use lofty::config::WriteOptions;
    use lofty::file::{AudioFile, TaggedFileExt};
    use lofty::picture::{MimeType, Picture, PictureType};
    use lofty::tag::Tag;

    let Ok(mut tagged) = lofty::read_from_path(dst_audio) else {
        return false;
    };
    let tag_type = tagged.primary_tag_type();
    if tagged.primary_tag().is_none() {
        tagged.insert_tag(Tag::new(tag_type));
    }
    let Some(tag) = tagged.primary_tag_mut() else {
        return false;
    };
    tag.remove_picture_type(PictureType::CoverFront);
    tag.push_picture(Picture::new_unchecked(
        PictureType::CoverFront,
        Some(MimeType::Jpeg),
        None,
        jpeg_bytes,
    ));
    tagged.save_to_path(dst_audio, WriteOptions::default()).is_ok()
}

fn embed_cover_and_copy(
    src_audio: &Path,
    dst_audio: &Path,
    cover_path: Option<&Path>,
) -> Result<()> {
    if let Some(parent) = dst_audio.parent() {
        fs::create_dir_all(parent)?;
    }
    if let Some(cover) = cover_path
        && cover.is_file()
    {
        let ext = dst_audio
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| format!(".{}", e.to_ascii_lowercase()))
            .unwrap_or_default();
        if matches!(ext.as_str(), ".mp3" | ".m4a" | ".m4b" | ".mp4" | ".flac" | ".ogg") {
            // Normalize TIFF/GIF/BMP/WebP/PNG to a white-flattened JPEG;
            // M4A/M4B reject TIFF outright and Apple expects JPEG.
            let normalized = fs::read(cover).ok().and_then(|raw| {
                crate::cover::normalize_for_device(&raw, crate::cover::DEFAULT_MAX_PX).ok()
            });
            if let Some(cover_jpeg) = normalized {
                // Pure-Rust primary path via `lofty` for audio containers (no ffmpeg needed).
                if matches!(ext.as_str(), ".mp3" | ".m4a" | ".m4b" | ".flac" | ".ogg") {
                    fs::copy(src_audio, dst_audio)?;
                    if embed_cover_with_lofty(dst_audio, cover_jpeg.bytes.clone()) {
                        return Ok(());
                    }
                }
                // Fallback to ffmpeg (e.g. .mp4 video or if lofty couldn't write this file).
                if has_bin("ffmpeg") {
                    let tmp_cover = PathBuf::from(format!("{}.cover.jpg", dst_audio.display()));
                    if fs::write(&tmp_cover, &cover_jpeg.bytes).is_ok() {
                        let tmp_out = PathBuf::from(format!("{}.tmp{ext}", dst_audio.display()));
                        let mut cmd = Command::new("ffmpeg");
                        cmd.args(["-y", "-loglevel", "error", "-i"])
                            .arg(src_audio)
                            .arg("-i")
                            .arg(&tmp_cover)
                            .args([
                                "-map",
                                "0:a",
                                "-map",
                                "1:v",
                                "-c",
                                "copy",
                                "-disposition:v:0",
                                "attached_pic",
                            ]);
                        if ext == ".mp3" {
                            cmd.args(["-id3v2_version", "3"]);
                        }
                        cmd.arg(&tmp_out);
                        let embedded =
                            matches!(cmd.status(), Ok(st) if st.success()) && tmp_out.is_file();
                        let _ = fs::remove_file(&tmp_cover);
                        if embedded {
                            fs::rename(&tmp_out, dst_audio)?;
                            return Ok(());
                        }
                        let _ = fs::remove_file(&tmp_out);
                    }
                }
            }
        }
    }
    fs::copy(src_audio, dst_audio)?;
    Ok(())
}

fn mount_ringtones(afc_mount: &Path, out_dir: &Path) -> usize {
    let plist_path = afc_mount.join("iTunes_Control/iTunes/Ringtones.plist");
    if !plist_path.is_file() {
        return 0;
    }
    let Ok(val) = plist::Value::from_file(&plist_path) else {
        return 0;
    };
    let Some(ringtones) = val
        .as_dictionary()
        .and_then(|d| d.get("Ringtones"))
        .and_then(|r| r.as_dictionary())
    else {
        return 0;
    };
    let mut count = 0usize;
    for (filename, meta) in ringtones {
        let Some(meta_dict) = meta.as_dictionary() else {
            continue;
        };
        let fallback = Path::new(filename)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(filename);
        let title = safe_name(
            meta_dict
                .get("Name")
                .and_then(|v| v.as_string())
                .unwrap_or(fallback),
        );
        let ext = Path::new(filename)
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| format!(".{e}"))
            .unwrap_or_else(|| ".m4r".to_string());
        let src = afc_mount.join("iTunes_Control/Ringtones").join(filename);
        let dst = out_dir.join("Ringtones").join(format!("{title}{ext}"));
        if unique_symlink(&src, &dst) {
            count += 1;
        }
    }
    count
}

fn mount_books(afc_mount: &Path, out_dir: &Path) -> usize {
    let plist_path = afc_mount.join("Books/Books.plist");
    if !plist_path.is_file() {
        return 0;
    }
    let Ok(val) = plist::Value::from_file(&plist_path) else {
        return 0;
    };
    let Some(books) = val
        .as_dictionary()
        .and_then(|d| d.get("Books"))
        .and_then(|b| b.as_array())
    else {
        return 0;
    };
    let mut count = 0usize;
    for entry in books {
        let Some(dict) = entry.as_dictionary() else {
            continue;
        };
        let rel = dict
            .get("Path")
            .and_then(|v| v.as_string())
            .unwrap_or("")
            .trim_start_matches('/');
        if rel.is_empty() {
            continue;
        }
        let author = safe_name(
            dict.get("Artist")
                .and_then(|v| v.as_string())
                .unwrap_or("Unknown Author"),
        );
        let fallback_name = Path::new(rel)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(rel);
        let name = safe_name(
            dict.get("Name")
                .and_then(|v| v.as_string())
                .unwrap_or(fallback_name),
        );
        let ext = dict
            .get("Extension")
            .and_then(|v| v.as_string())
            .unwrap_or("")
            .trim_start_matches('.');
        let suffix = if !ext.is_empty()
            && !name
                .to_ascii_lowercase()
                .ends_with(&format!(".{}", ext.to_ascii_lowercase()))
        {
            format!(".{ext}")
        } else {
            String::new()
        };
        let mut src = afc_mount.join("Books").join(rel);
        if !src.exists() {
            src = afc_mount.join(rel);
        }
        let dst = out_dir
            .join("Books")
            .join(author)
            .join(format!("{name}{suffix}"));
        if unique_symlink(&src, &dst) {
            count += 1;
        }
    }
    count
}

fn mount_subdir_tree(afc_subdir: &Path, out_subdir: &Path, exts: Option<&[&str]>) -> usize {
    if !afc_subdir.is_dir() {
        return 0;
    }
    let mut count = 0usize;
    let mut stack = vec![afc_subdir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for p in paths {
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            if let Some(allowed) = exts {
                let lower = p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.to_ascii_lowercase())
                    .unwrap_or_default();
                if !allowed.iter().any(|ext| lower.ends_with(ext)) {
                    continue;
                }
            }
            let Ok(rel) = p.strip_prefix(afc_subdir) else {
                continue;
            };
            let dst = out_subdir.join(rel);
            if unique_symlink(&p, &dst) {
                count += 1;
            }
        }
    }
    count
}

#[cfg(target_os = "linux")]
static EMBEDDED_MOUNT: std::sync::OnceLock<std::sync::Mutex<Option<ifuse::MountHandle>>> =
    std::sync::OnceLock::new();

/// Mounts the USB iPhone AFC filesystem at `afc_mount` using the built-in pure-Rust `ifuse` crate
/// (no external `ifuse` binary required). Keeps the `MountHandle` alive until [`unmount_media`] is called.
#[cfg(target_os = "linux")]
pub fn mount_afc_embedded(udid: Option<&str>, afc_mount: &Path) -> Result<()> {
    fs::create_dir_all(afc_mount)
        .with_context(|| format!("Creating AFC mount point {}", afc_mount.display()))?;
    let builder = match udid.map(str::trim).filter(|s| !s.is_empty()) {
        Some(u) => ifuse::IfuseBuilder::usb(u),
        None => ifuse::IfuseBuilder::first_usb(),
    }
    .mount_point(afc_mount);

    let handle = match tokio::runtime::Handle::try_current() {
        Ok(rt) if rt.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(|| rt.block_on(builder.mount()))
                .map_err(|e| anyhow::anyhow!("Embedded ifuse mount failed: {e}"))?
        }
        Ok(_) => std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| anyhow::anyhow!("creating tokio runtime for embedded ifuse: {e}"))?;
            rt.block_on(builder.mount())
                .map_err(|e| anyhow::anyhow!("Embedded ifuse mount failed: {e}"))
        })
        .join()
        .map_err(|_| anyhow::anyhow!("Embedded ifuse mount thread panicked"))??,
        Err(_) => {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .context("creating tokio runtime for embedded ifuse")?;
            rt.block_on(builder.mount())
                .map_err(|e| anyhow::anyhow!("Embedded ifuse mount failed: {e}"))?
        }
    };
    let cell = EMBEDDED_MOUNT.get_or_init(|| std::sync::Mutex::new(None));
    if let Ok(mut guard) = cell.lock() {
        *guard = Some(handle);
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
pub fn mount_afc_embedded(_udid: Option<&str>, _afc_mount: &Path) -> Result<()> {
    anyhow::bail!("Embedded ifuse mount is only supported on Linux")
}

#[cfg(target_os = "linux")]
fn stop_embedded_mount() {
    if let Some(cell) = EMBEDDED_MOUNT.get()
        && let Ok(mut guard) = cell.lock()
        && let Some(handle) = guard.take()
    {
        match tokio::runtime::Handle::try_current() {
            Ok(rt) if rt.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
                let _ = tokio::task::block_in_place(|| rt.block_on(handle.unmount()));
            }
            _ => {
                let _ = std::thread::spawn(move || {
                    if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                    {
                        let _ = rt.block_on(handle.unmount());
                    }
                })
                .join();
            }
        }
    }
}

/// Unmounts `afc_mount` (stopping the embedded ifuse handle if active, plus `fusermount3`/`umount`)
/// and removes the virtual symlink tree `out_dir`.
pub fn unmount_media(afc_mount: &Path, out_dir: &Path) -> Result<MountReport> {
    #[cfg(target_os = "linux")]
    stop_embedded_mount();
    let _ = fs::remove_dir_all(out_dir);
    #[cfg(not(windows))]
    let should_umount = {
        #[cfg(target_os = "linux")]
        {
            litunes_core::mounts::is_mounted(afc_mount)
        }
        #[cfg(not(target_os = "linux"))]
        {
            afc_mount.exists()
        }
    };
    #[cfg(not(windows))]
    if should_umount {
        for (bin, args) in [
            (
                "fusermount3",
                vec!["-u".to_string(), afc_mount.display().to_string()],
            ),
            (
                "fusermount3",
                vec!["-uz".to_string(), afc_mount.display().to_string()],
            ),
            (
                "fusermount",
                vec!["-u".to_string(), afc_mount.display().to_string()],
            ),
            (
                "fusermount",
                vec!["-uz".to_string(), afc_mount.display().to_string()],
            ),
            ("umount", vec![afc_mount.display().to_string()]),
            (
                "umount",
                vec!["-l".to_string(), afc_mount.display().to_string()],
            ),
        ] {
            if has_bin(bin)
                && let Ok(st) = Command::new(bin)
                    .args(&args)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                && st.success()
            {
                break;
            }
        }
    }
    // Remove the mountpoint directory ONLY if it is now empty (safe: never
    // deletes phone contents if the unmount failed).
    let _ = fs::remove_dir(afc_mount);
    Ok(MountReport {
        action: "unmount".to_string(),
        afc_mount: afc_mount.display().to_string(),
        out_dir: Some(out_dir.display().to_string()),
        export_dir: None,
        total: 0,
        counts: BTreeMap::new(),
    })
}

/// Mounts the iPhone via `ifuse` and builds a categorized virtual symlink tree (Music, Audiobooks,
/// Podcasts, Movies, Ringtones, Books, Camera, SyncedPhotos — Voice Memos are backup-only on iOS 26+
/// and intentionally not mounted), or exports files with embedded cover art when `export_dir` is provided.
pub fn mount_media(
    udid: Option<&str>,
    afc_mount: &Path,
    out_dir: &Path,
    music_only: bool,
    export_dir: Option<&Path>,
) -> Result<MountReport> {
    #[cfg(windows)]
    {
        let _ = (udid, afc_mount, out_dir, music_only, export_dir);
        anyhow::bail!(
            "Virtual iFuse mount is only supported on Linux/macOS; use AFC browsing/download on Windows."
        );
    }
    #[cfg(not(windows))]
    {
        fs::create_dir_all(afc_mount)
            .with_context(|| format!("Creating AFC mount point {}", afc_mount.display()))?;
        let db_path = afc_mount.join("iTunes_Control/iTunes/MediaLibrary.sqlitedb");

        if !db_path.is_file() {
            mount_afc_embedded(udid, afc_mount)?;
            ensure!(
                db_path.is_file(),
                "Embedded ifuse mounted {} but MediaLibrary.sqlitedb was not found (is the phone unlocked and trusted?)",
                afc_mount.display()
            );
        }

        let con = Connection::open_with_flags(&db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .with_context(|| format!("Opening {}", db_path.display()))?;
        let where_clause = if music_only {
            "i.media_type = 8"
        } else {
            "i.media_type IN (2, 4, 8, 32, 2048)"
        };
        let sql = format!(
            "SELECT i.media_type,
                COALESCE(ia.item_artist, 'Unknown Artist'),
                COALESCE(al.album, 'Unknown Album'),
                COALESCE(i.track_number, 0),
                COALESCE(e.title, 'Track'),
                COALESCE(b.path, 'iTunes_Control/Music'),
                COALESCE(e.location, ''),
                a.relative_path
         FROM item i
         JOIN item_extra e USING(item_pid)
         LEFT JOIN item_artist ia USING(item_artist_pid)
         LEFT JOIN album al USING(album_pid)
         LEFT JOIN base_location b USING(base_location_id)
         LEFT JOIN artwork_token t ON t.entity_pid = i.item_pid AND t.artwork_type = 1
         LEFT JOIN artwork a ON a.artwork_token = t.artwork_token
         WHERE {where_clause} AND COALESCE(e.location, '') != ''
         ORDER BY 1, 2, 3, 4, 5"
        );

        let mut stmt = con.prepare(&sql)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, Option<String>>(7)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        let mut total = 0usize;

        if let Some(exp_root) = export_dir {
            fs::create_dir_all(exp_root)?;
            for (mtype, artist, album, trk, title, base, loc, art_rel) in rows {
                let cat = media_type_folder(mtype);
                let target_dir = if music_only {
                    exp_root.join(safe_name(&artist)).join(safe_name(&album))
                } else {
                    exp_root
                        .join(cat)
                        .join(safe_name(&artist))
                        .join(safe_name(&album))
                };
                let ext = Path::new(&loc)
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| format!(".{e}"))
                    .unwrap_or_else(|| ".mp3".to_string());
                let filename = if trk > 0 {
                    format!("{trk:02} - {}{ext}", safe_name(&title))
                } else {
                    format!("{}{ext}", safe_name(&title))
                };
                let src = afc_mount
                    .join(base.trim_start_matches('/'))
                    .join(loc.trim_start_matches('/'));
                if !src.is_file() {
                    continue;
                }
                let cover = art_rel.as_deref().filter(|s| !s.is_empty()).map(|r| {
                    afc_mount
                        .join("iTunes_Control/iTunes/Artwork/Originals")
                        .join(r)
                });
                embed_cover_and_copy(&src, &target_dir.join(filename), cover.as_deref())?;
                *counts.entry(cat.to_string()).or_default() += 1;
                total += 1;
            }
            return Ok(MountReport {
                action: "export".to_string(),
                afc_mount: afc_mount.display().to_string(),
                out_dir: None,
                export_dir: Some(exp_root.display().to_string()),
                total,
                counts,
            });
        }

        let _ = fs::remove_dir_all(out_dir);
        fs::create_dir_all(out_dir)?;

        for (mtype, artist, album, trk, title, base, loc, art_rel) in rows {
            let cat = media_type_folder(mtype);
            let target_dir = if music_only {
                out_dir.join(safe_name(&artist)).join(safe_name(&album))
            } else {
                out_dir
                    .join(cat)
                    .join(safe_name(&artist))
                    .join(safe_name(&album))
            };
            let ext = Path::new(&loc)
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| format!(".{e}"))
                .unwrap_or_else(|| ".mp3".to_string());
            let filename = if trk > 0 {
                format!("{trk:02} - {}{ext}", safe_name(&title))
            } else {
                format!("{}{ext}", safe_name(&title))
            };
            let src = afc_mount
                .join(base.trim_start_matches('/'))
                .join(loc.trim_start_matches('/'));
            let dst = target_dir.join(filename);
            if unique_symlink(&src, &dst) {
                *counts.entry(cat.to_string()).or_default() += 1;
                total += 1;
            }
            if let Some(rel) = art_rel.as_deref().filter(|s| !s.is_empty()) {
                let art_src = afc_mount
                    .join("iTunes_Control/iTunes/Artwork/Originals")
                    .join(rel);
                if art_src.is_file() {
                    let cover_ext = detect_image_ext(&art_src);
                    let cover_dst = target_dir.join(format!("cover{cover_ext}"));
                    if fs::symlink_metadata(&cover_dst).is_err() {
                        let _ = symlink(&art_src, &cover_dst);
                    }
                }
            }
        }

        if !music_only {
            for cat in [
                "Music",
                "Audiobooks",
                "Podcasts",
                "Movies",
                "Ringtones",
                "Books",
                "Camera",
                "SyncedPhotos",
            ] {
                let _ = fs::create_dir_all(out_dir.join(cat));
            }
            let extra = [
                ("Ringtones", mount_ringtones(afc_mount, out_dir)),
                ("Books", mount_books(afc_mount, out_dir)),
                (
                    "Camera",
                    mount_subdir_tree(&afc_mount.join("DCIM"), &out_dir.join("Camera"), None),
                ),
                (
                    "SyncedPhotos",
                    mount_subdir_tree(
                        &afc_mount.join("PhotoData/Sync"),
                        &out_dir.join("SyncedPhotos"),
                        None,
                    ),
                ),
                // VoiceMemos is intentionally not mounted here: on iOS 26+ the
                // recordings live in the app-group domain
                // `AppDomainGroup-group.com.apple.VoiceMemos.shared/Recordings`,
                // which is only reachable from a backup. Use
                // `litunes service backup-extract -c voicememos` instead. The old
                // AFC `/Recordings` path produced an empty, misleading folder.
            ];
            for (cat, cnt) in extra {
                if cnt > 0 {
                    counts.insert(cat.to_string(), cnt);
                    total += cnt;
                }
            }
        }

    Ok(MountReport {
            action: "mount".to_string(),
            afc_mount: afc_mount.display().to_string(),
            out_dir: Some(out_dir.display().to_string()),
            export_dir: None,
            total,
            counts,
        })
    }
}
