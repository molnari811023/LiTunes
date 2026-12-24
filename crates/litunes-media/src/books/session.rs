//! Live `com.apple.atc` + AFC session for the `Book` dataclass (EPUB & PDF).

use super::epub::{self, ParsedEpub};
use super::pdf::{self, ParsedPdf};
use super::plist_catalog::{
    BookEntry, BookFormat, encode_books_plist_xml, new_uppercase_uuid_v4, parse_books_plist,
};
use crate::atc::{AtcClient, read_library_id_or_default as atc_read_library_id};
use crate::signing;
use anyhow::{Context, Result, bail, ensure};
use idevice::{
    IdeviceService,
    afc::{AfcClient, errors::AfcError, opcode::AfcFopenMode},
    provider::IdeviceProvider,
};
use plist::{Dictionary, Value};
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::time::Duration;
use tokio::time::{Instant, timeout_at};

const SESSION_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_PLIST_READ: usize = 32 * 1024 * 1024;
const BOOKS_PLIST_PATH: &str = "/Books/Books.plist";
const SYNC_BOOKS_PLIST_PATH: &str = "/Books/Sync/Books.plist";

enum PendingAsset {
    Epub(ParsedEpub),
    Pdf(ParsedPdf),
}

impl PendingAsset {
    fn format(&self) -> BookFormat {
        match self {
            Self::Epub(_) => BookFormat::Epub,
            Self::Pdf(_) => BookFormat::Pdf,
        }
    }
}

/// Summary of a completed `Book` sync operation.
#[derive(Clone, Debug)]
pub struct BookSyncReport {
    pub added: Vec<BookEntry>,
    pub removed_ids: Vec<String>,
    pub total_books: usize,
}

/// Read the current USB-synced books from `/Books/Books.plist` via AFC.
pub async fn list_books(provider: &dyn IdeviceProvider) -> Result<Vec<BookEntry>> {
    let mut afc = AfcClient::connect(provider)
        .await
        .context("connecting AFC to list books")?;
    read_books_plist_if_present(&mut afc).await
}

/// Export a USB-synced book (EPUB or PDF) from `/Books/<Path>` via pure AFC.
/// - If `/Books/<Path>` is a regular file (`S_IFREG`, e.g. PDF), downloads it directly.
/// - If `/Books/<Path>` is an unzipped EPUB directory (`S_IFDIR`), traverses it
///   recursively and re-packs it into a valid `.epub` ZIP (`mimetype` first, stored).
pub async fn pull_book(
    provider: &dyn IdeviceProvider,
    id_or_name: &str,
    dest_path: &Path,
) -> Result<(BookEntry, usize)> {
    let mut afc = AfcClient::connect(provider)
        .await
        .context("connecting AFC to export book")?;
    let books = read_books_plist_if_present(&mut afc).await?;
    let entry = books
        .into_iter()
        .find(|b| b.persistent_id.eq_ignore_ascii_case(id_or_name) || b.name.eq_ignore_ascii_case(id_or_name))
        .with_context(|| format!("book not found in /Books/Books.plist: {id_or_name}"))?;
    ensure!(!entry.path.is_empty(), "book '{}' has empty Path in Books.plist", entry.name);

    let remote_root = format!("/Books/{}", entry.path);
    let info = afc
        .get_file_info(&remote_root)
        .await
        .with_context(|| format!("inspecting {remote_root}"))?;

    let bytes = if info.st_ifmt == "S_IFDIR" {
        let collected = collect_book_dir(&mut afc, &remote_root).await?;
        epub::pack_epub_zip(&collected)?
    } else {
        read_afc_file_if_present(&mut afc, &remote_root, 512 * 1024 * 1024)
            .await?
            .with_context(|| format!("reading book file {remote_root}"))?
    };

    if let Some(parent) = dest_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(dest_path, &bytes)
        .with_context(|| format!("writing exported book to {}", dest_path.display()))?;
    Ok((entry, bytes.len()))
}

/// Recursively read an unpacked EPUB directory from the device into memory entries.
async fn collect_book_dir(
    afc: &mut AfcClient,
    remote_root: &str,
) -> Result<Vec<epub::EpubFileEntry>> {
    let mut collected = Vec::new();
    let mut stack = vec![(remote_root.to_string(), String::new())];
    while let Some((dir_path, rel_prefix)) = stack.pop() {
        let names = afc
            .list_dir(&dir_path)
            .await
            .with_context(|| format!("listing directory {dir_path}"))?;
        for name in names {
            if name == "." || name == ".." {
                continue;
            }
            let child_remote = format!("{dir_path}/{name}");
            let child_rel = if rel_prefix.is_empty() {
                name.clone()
            } else {
                format!("{rel_prefix}/{name}")
            };
            let child_info = afc.get_file_info(&child_remote).await?;
            if child_info.st_ifmt == "S_IFDIR" {
                stack.push((child_remote, child_rel));
            } else if let Some(data) =
                read_afc_file_if_present(afc, &child_remote, 256 * 1024 * 1024).await?
            {
                collected.push(epub::EpubFileEntry {
                    rel_path: child_rel,
                    data,
                });
            }
        }
    }
    Ok(collected)
}

/// Join `rel` below `root` only if it contains plain forward-slash components
/// (no `..`, no absolute prefix, no backslashes, no NUL).
fn safe_join_rel(root: &Path, rel: &str) -> Option<std::path::PathBuf> {
    if rel.is_empty() || rel.contains('\\') || rel.contains('\0') {
        return None;
    }
    let mut out = root.to_path_buf();
    for part in rel.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return None;
        }
        out.push(part);
    }
    Some(out)
}

/// Unpack a USB-synced EPUB into `dest_dir` as plain files (no re-zipping), so an
/// in-app reader can serve `META-INF/container.xml`, the OPF and the XHTML chapters in place.
///
/// - Unzipped EPUB directory on the device (the normal Apple Books layout) -> copied file by file.
/// - ZIP `.epub` file on the device -> unpacked with the bounded in-crate ZIP reader.
///
/// Returns the catalogue entry and the number of files written.
pub async fn unpack_book(
    provider: &dyn IdeviceProvider,
    id_or_name: &str,
    dest_dir: &Path,
) -> Result<(BookEntry, usize)> {
    let mut afc = AfcClient::connect(provider)
        .await
        .context("connecting AFC to unpack book")?;
    let books = read_books_plist_if_present(&mut afc).await?;
    let entry = books
        .into_iter()
        .find(|b| {
            b.persistent_id.eq_ignore_ascii_case(id_or_name)
                || b.name.eq_ignore_ascii_case(id_or_name)
        })
        .with_context(|| format!("book not found in /Books/Books.plist: {id_or_name}"))?;
    ensure!(
        !entry.path.is_empty(),
        "book '{}' has empty Path in Books.plist",
        entry.name
    );

    let remote_root = format!("/Books/{}", entry.path);
    let info = afc
        .get_file_info(&remote_root)
        .await
        .with_context(|| format!("inspecting {remote_root}"))?;

    let entries = if info.st_ifmt == "S_IFDIR" {
        collect_book_dir(&mut afc, &remote_root).await?
    } else {
        let bytes = read_afc_file_if_present(&mut afc, &remote_root, 512 * 1024 * 1024)
            .await?
            .with_context(|| format!("reading book file {remote_root}"))?;
        ensure!(
            bytes.starts_with(b"PK"),
            "'{}' is not an EPUB container (use `media pull` to export it)",
            entry.name
        );
        epub::parse_epub_bytes(&bytes, &entry.name)?.entries
    };
    ensure!(!entries.is_empty(), "book '{}' contains no files", entry.name);

    std::fs::create_dir_all(dest_dir)
        .with_context(|| format!("creating {}", dest_dir.display()))?;
    let mut written = 0usize;
    for e in &entries {
        let Some(target) = safe_join_rel(dest_dir, &e.rel_path) else {
            continue;
        };
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&target, &e.data)
            .with_context(|| format!("writing {}", target.display()))?;
        written += 1;
    }
    ensure!(written > 0, "no safe file paths found in book '{}'", entry.name);
    Ok((entry, written))
}

/// Add one or more `.epub` / `.pdf` files to the device's Apple Books library.
pub async fn add_books(
    provider: &dyn IdeviceProvider,
    files: &[&Path],
    host_name: &str,
    trace_dir: &Path,
) -> Result<BookSyncReport> {
    add_books_with_overrides(provider, files, None, None, None, host_name, trace_dir).await
}

/// Returns true for non-native ebook formats that LiTunes can convert to EPUB on the fly
/// using the pure-Rust `ebook` crate (Apple Books natively accepts EPUB and PDF).
pub fn is_convertible_book_extension(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "mobi" | "prc" | "azw" | "azw3" | "fb2" | "cbz" | "txt"
    )
}

/// Convert a DRM-free MOBI/PRC/AZW/AZW3/FB2/CBZ/TXT file into a temporary EPUB file for Apple Books.
fn convert_book_to_epub(input_path: &Path, output_epub: &Path) -> Result<()> {
    use ebook::formats::{EpubHandler, operator_for};
    use ebook::traits::EbookWriter;

    let ext = input_path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    // DRM-free Mobipocket `.prc` files share the PalmDB/MOBI container format.
    let op_ext = if ext == "prc" { "mobi" } else { ext.as_str() };
    let mut reader = operator_for(op_ext)
        .map_err(|e| anyhow::anyhow!("unsupported ebook format '{ext}': {e}"))?;
    reader
        .read_from_file(input_path)
        .map_err(|e| anyhow::anyhow!("reading {} (DRM-free required): {e}", input_path.display()))?;

    let mut metadata = reader.get_metadata().unwrap_or_default();
    if metadata.title.as_deref().map(str::trim).unwrap_or("").is_empty() {
        metadata.title = input_path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(ToOwned::to_owned);
    }
    let content = reader
        .get_content()
        .map_err(|e| anyhow::anyhow!("extracting text content from {}: {e}", input_path.display()))?;

    let mut epub_handler = EpubHandler::new();
    epub_handler
        .set_metadata(metadata)
        .map_err(|e| anyhow::anyhow!("setting EPUB metadata: {e}"))?;
    epub_handler
        .set_content(&content)
        .map_err(|e| anyhow::anyhow!("setting EPUB content: {e}"))?;

    let chapters: Vec<&str> = content
        .split("\n\n---\n\n")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if chapters.is_empty() {
        epub_handler
            .add_chapter("Chapter 1", &content)
            .map_err(|e| anyhow::anyhow!("adding EPUB chapter: {e}"))?;
    } else {
        for (idx, chapter) in chapters.iter().enumerate() {
            epub_handler
                .add_chapter(&format!("Chapter {}", idx + 1), chapter)
                .map_err(|e| anyhow::anyhow!("adding EPUB chapter {}: {e}", idx + 1))?;
        }
    }

    if let Some(parent) = output_epub.parent() {
        std::fs::create_dir_all(parent)?;
    }
    epub_handler
        .write_to_file(output_epub)
        .map_err(|e| anyhow::anyhow!("writing converted EPUB {}: {e}", output_epub.display()))?;
    Ok(())
}

pub async fn add_books_with_overrides(
    provider: &dyn IdeviceProvider,
    files: &[&Path],
    title_override: Option<&str>,
    artist_override: Option<&str>,
    genre_override: Option<&str>,
    host_name: &str,
    trace_dir: &Path,
) -> Result<BookSyncReport> {
    ensure!(!files.is_empty(), "no book files provided");
    validate_host_name(host_name)?;

    let mut prepared: Vec<(BookEntry, PendingAsset)> = Vec::with_capacity(files.len());
    for (idx, &path) in files.iter().enumerate() {
        let ext_raw = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        let sort_name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("book")
            .to_string();
        let uuid = new_uppercase_uuid_v4()?;
        let (mut entry, asset) = match BookFormat::from_extension(ext_raw) {
            Some(BookFormat::Epub) => {
                let parsed = epub::read_epub(path)?;
                let entry = BookEntry::new(
                    uuid,
                    BookFormat::Epub,
                    parsed.title.clone(),
                    parsed.author.clone(),
                    sort_name,
                );
                (entry, PendingAsset::Epub(parsed))
            }
            Some(BookFormat::Pdf) => {
                let parsed = pdf::read_pdf(path)?;
                let entry = BookEntry::new(
                    uuid,
                    BookFormat::Pdf,
                    parsed.title.clone(),
                    parsed.author.clone(),
                    sort_name,
                );
                (entry, PendingAsset::Pdf(parsed))
            }
            None if is_convertible_book_extension(ext_raw) => {
                let src_owned = path.to_path_buf();
                let tmp_epub = std::env::temp_dir().join(format!(
                    "litunes-book-convert-{}-{idx}.epub",
                    std::process::id()
                ));
                let tmp_out = tmp_epub.clone();
                let parsed = tokio::task::spawn_blocking(move || -> Result<ParsedEpub> {
                    convert_book_to_epub(&src_owned, &tmp_out)?;
                    let parsed = epub::read_epub(&tmp_out);
                    let _ = std::fs::remove_file(&tmp_out);
                    parsed
                })
                .await
                .context("ebook conversion task panicked")??;
                let entry = BookEntry::new(
                    uuid,
                    BookFormat::Epub,
                    parsed.title.clone(),
                    parsed.author.clone(),
                    sort_name,
                );
                (entry, PendingAsset::Epub(parsed))
            }
            None => bail!(
                "unsupported book extension '{}' for {} (supported: epub, pdf, mobi, prc, azw, azw3, fb2, cbz, txt)",
                ext_raw,
                path.display()
            ),
        };
        entry.apply_metadata_overrides(title_override, artist_override, genre_override);
        prepared.push((entry, asset));
    }

    let mut afc = AfcClient::connect(provider)
        .await
        .context("connecting AFC for book sync")?;
    let mut entries = read_books_plist_if_present(&mut afc).await?;
    let mut pending_map: HashMap<String, PendingAsset> = HashMap::new();
    let mut added = Vec::with_capacity(prepared.len());
    for (entry, asset) in prepared {
        pending_map.insert(entry.persistent_id.clone(), asset);
        added.push(entry.clone());
        entries.push(entry);
    }

    run_book_sync_session(
        provider,
        &mut afc,
        &entries,
        &mut pending_map,
        host_name,
        trace_dir,
    )
    .await?;

    Ok(BookSyncReport {
        added,
        removed_ids: Vec::new(),
        total_books: entries.len(),
    })
}

/// Remove specific books by their `Persistent ID` UUID (case-insensitive).
pub async fn remove_books(
    provider: &dyn IdeviceProvider,
    uuids: &[String],
    host_name: &str,
    trace_dir: &Path,
) -> Result<BookSyncReport> {
    ensure!(!uuids.is_empty(), "no book UUIDs provided for removal");
    validate_host_name(host_name)?;

    let mut afc = AfcClient::connect(provider)
        .await
        .context("connecting AFC for book removal")?;
    let existing = read_books_plist_if_present(&mut afc).await?;

    let targets: BTreeSet<String> = uuids.iter().map(|u| u.to_ascii_uppercase()).collect();
    let mut removed_ids = Vec::new();
    let mut remaining = Vec::new();
    for entry in existing {
        if targets.contains(&entry.persistent_id.to_ascii_uppercase()) {
            removed_ids.push(entry.persistent_id);
        } else {
            remaining.push(entry);
        }
    }
    ensure!(
        !removed_ids.is_empty(),
        "none of the requested book UUIDs were found on the device"
    );

    let mut empty_assets = HashMap::new();
    run_book_sync_session(
        provider,
        &mut afc,
        &remaining,
        &mut empty_assets,
        host_name,
        trace_dir,
    )
    .await?;

    Ok(BookSyncReport {
        added: Vec::new(),
        removed_ids,
        total_books: remaining.len(),
    })
}

/// Remove all USB-synced books from the device by syncing an empty `Books` list.
pub async fn clear_books(
    provider: &dyn IdeviceProvider,
    host_name: &str,
    trace_dir: &Path,
) -> Result<BookSyncReport> {
    validate_host_name(host_name)?;

    let mut afc = AfcClient::connect(provider)
        .await
        .context("connecting AFC for book clear")?;
    let existing = read_books_plist_if_present(&mut afc).await?;
    let removed_ids: Vec<String> = existing.iter().map(|e| e.persistent_id.clone()).collect();
    if removed_ids.is_empty() {
        return Ok(BookSyncReport {
            added: Vec::new(),
            removed_ids,
            total_books: 0,
        });
    }

    let mut empty_assets = HashMap::new();
    run_book_sync_session(
        provider,
        &mut afc,
        &[],
        &mut empty_assets,
        host_name,
        trace_dir,
    )
    .await?;

    Ok(BookSyncReport {
        added: Vec::new(),
        removed_ids,
        total_books: 0,
    })
}

async fn run_book_sync_session(
    provider: &dyn IdeviceProvider,
    afc: &mut AfcClient,
    desired_books: &[BookEntry],
    pending_assets: &mut HashMap<String, PendingAsset>,
    host_name: &str,
    trace_dir: &Path,
) -> Result<()> {
    let deadline = Instant::now() + SESSION_TIMEOUT;
    let library_id = read_library_id_or_default(afc).await;
    ensure_book_directories(afc).await?;

    let mut atc = timeout_at(deadline, AtcClient::connect(provider))
        .await
        .context("timed out connecting to com.apple.atc")?
        .context("connecting to com.apple.atc")?;
    let mut seq = 0usize;

    // 1. PowerAssertion(true), Capabilities, RequestingSync, Ping
    send_atc(
        &mut atc,
        &mut seq,
        trace_dir,
        deadline,
        dict([
            ("Session", Value::Integer(0.into())),
            ("Command", Value::String("PowerAssertion".into())),
            ("Params", dict([("Enabled", Value::Boolean(true))])),
        ]),
    )
    .await?;

    send_atc(
        &mut atc,
        &mut seq,
        trace_dir,
        deadline,
        dict([
            ("Session", Value::Integer(0.into())),
            ("Command", Value::String("Capabilities".into())),
            (
                "Params",
                dict([("LibraryID", Value::String(library_id.clone()))]),
            ),
        ]),
    )
    .await?;

    send_atc(
        &mut atc,
        &mut seq,
        trace_dir,
        deadline,
        dict([
            ("Session", Value::Integer(1.into())),
            ("Command", Value::String("RequestingSync".into())),
            (
                "Params",
                dict([
                    (
                        "Dataclasses",
                        Value::Array(vec![
                            Value::String("Book".into()),
                            Value::String("Keybag".into()),
                        ]),
                    ),
                    (
                        "DataclassAnchors",
                        dict([("Book", Value::String("0".into()))]),
                    ),
                    (
                        "HostInfo",
                        dict([
                            ("SyncHostName", Value::String(host_name.into())),
                            ("Version", Value::String("n/a".into())),
                            ("LibraryID", Value::String(library_id)),
                            ("Wakeable", Value::Integer(0.into())),
                            ("Grappa", Value::Data(signing::HOST_REQUEST.to_vec())),
                        ]),
                    ),
                ]),
            ),
        ]),
    )
    .await?;

    send_atc(
        &mut atc,
        &mut seq,
        trace_dir,
        deadline,
        dict([
            ("Session", Value::Integer(1.into())),
            ("Command", Value::String("Ping".into())),
        ]),
    )
    .await?;

    // 2. Wait for ReadyForSync
    loop {
        let msg = recv_atc_plist(&mut atc, deadline).await?;
        let cmd = command_name(&msg);
        match cmd.as_deref() {
            Some("ReadyForSync") => break,
            Some("SyncFailed") => {
                bail!("device rejected Book sync with SyncFailed: {msg:?}");
            }
            Some("ConnectionInvalid") => {
                bail!("device closed Book sync with ConnectionInvalid before ReadyForSync");
            }
            Some("Ping") => {
                send_atc(
                    &mut atc,
                    &mut seq,
                    trace_dir,
                    deadline,
                    dict([
                        ("Session", Value::Integer(1.into())),
                        ("Command", Value::String("Pong".into())),
                    ]),
                )
                .await?;
            }
            _ => {}
        }
    }

    // 3. Write /Books/Sync/Books.plist via AFC
    let sync_xml = encode_books_plist_xml(desired_books)?;
    remove_if_exists(afc, SYNC_BOOKS_PLIST_PATH).await?;
    write_afc_file(afc, SYNC_BOOKS_PLIST_PATH, &sync_xml).await?;

    // 4. Send FinishedSyncingMetadata
    send_atc(
        &mut atc,
        &mut seq,
        trace_dir,
        deadline,
        dict([
            ("Session", Value::Integer(1.into())),
            ("Command", Value::String("FinishedSyncingMetadata".into())),
            (
                "Params",
                dict([
                    (
                        "DataclassAnchors",
                        dict([("Book", Value::String("1".into()))]),
                    ),
                    (
                        "SyncTypes",
                        dict([
                            ("Book", Value::String("1".into())),
                            ("Keybag", Value::String("1".into())),
                        ]),
                    ),
                ]),
            ),
        ]),
    )
    .await?;

    // 5. Handle AssetManifest (if adding) and wait for SyncFinished
    loop {
        let msg = recv_atc_plist(&mut atc, deadline).await?;
        match command_name(&msg).as_deref() {
            Some("SyncFinished") => break,
            Some("AssetManifest") => {
                let requested_ids = extract_book_asset_ids(&msg);
                if !requested_ids.is_empty() {
                    send_atc(
                        &mut atc,
                        &mut seq,
                        trace_dir,
                        deadline,
                        dict([
                            ("Session", Value::Integer(1.into())),
                            ("Command", Value::String("SyncStatus".into())),
                            (
                                "Params",
                                dict([(
                                    "StatusMessage",
                                    Value::String("Syncing\nPreparing to copy items".into()),
                                )]),
                            ),
                        ]),
                    )
                    .await?;
                }
                for asset_id in requested_ids {
                    let asset = pending_assets.remove(&asset_id).with_context(|| {
                        format!("device requested unexpected Book AssetID {asset_id}")
                    })?;
                    send_file_progress(&mut atc, &mut seq, trace_dir, deadline, &asset_id, 0.0)
                        .await?;
                    let ext = asset.format().extension();
                    upload_book_asset(afc, &asset_id, asset).await?;
                    send_file_progress(&mut atc, &mut seq, trace_dir, deadline, &asset_id, 1.0)
                        .await?;
                    send_atc(
                        &mut atc,
                        &mut seq,
                        trace_dir,
                        deadline,
                        dict([
                            ("Session", Value::Integer(1.into())),
                            ("Command", Value::String("FileComplete".into())),
                            (
                                "Params",
                                dict([
                                    ("AssetID", Value::String(asset_id.clone())),
                                    (
                                        "AssetPath",
                                        Value::String(format!("Books/{asset_id}.{ext}")),
                                    ),
                                    ("Dataclass", Value::String("Book".into())),
                                ]),
                            ),
                        ]),
                    )
                    .await?;
                }
            }
            Some("SyncFailed") => {
                bail!("Book sync failed on device: {msg:?}");
            }
            Some("ConnectionInvalid") => {
                bail!("device terminated Book sync unexpectedly with ConnectionInvalid");
            }
            _ => {}
        }
    }

    // 6. Close session cleanly
    let _ = send_atc(
        &mut atc,
        &mut seq,
        trace_dir,
        deadline,
        dict([
            ("Session", Value::Integer(1.into())),
            ("Command", Value::String("PowerAssertion".into())),
            ("Params", dict([("Enabled", Value::Boolean(false))])),
        ]),
    )
    .await;
    let _ = send_atc(
        &mut atc,
        &mut seq,
        trace_dir,
        deadline,
        dict([
            ("Session", Value::Integer(1.into())),
            ("Command", Value::String("ConnectionInvalid".into())),
        ]),
    )
    .await;

    Ok(())
}

async fn send_file_progress(
    atc: &mut AtcClient,
    seq: &mut usize,
    trace_dir: &Path,
    deadline: Instant,
    asset_id: &str,
    progress: f64,
) -> Result<()> {
    send_atc(
        atc,
        seq,
        trace_dir,
        deadline,
        dict([
            ("Session", Value::Integer(1.into())),
            ("Command", Value::String("FileProgress".into())),
            (
                "Params",
                dict([
                    ("OverallProgress", Value::Real(progress)),
                    ("AssetProgress", Value::Real(progress)),
                    ("AssetID", Value::String(asset_id.into())),
                    ("Dataclass", Value::String("Book".into())),
                ]),
            ),
        ]),
    )
    .await
}

async fn upload_book_asset(afc: &mut AfcClient, asset_id: &str, asset: PendingAsset) -> Result<()> {
    match asset {
        PendingAsset::Epub(epub) => {
            let root = format!("/Airlock/Book/{asset_id}");
            remove_if_exists(afc, &root).await?;
            ensure_dir(afc, &root).await?;
            let mut created_dirs: BTreeSet<String> = BTreeSet::new();
            for entry in &epub.entries {
                if let Some((parent, _)) = entry.rel_path.rsplit_once('/') {
                    let mut cur = root.clone();
                    for seg in parent.split('/') {
                        cur.push('/');
                        cur.push_str(seg);
                        if created_dirs.insert(cur.clone()) {
                            ensure_dir(afc, &cur).await?;
                        }
                    }
                }
                let dest = format!("{root}/{}", entry.rel_path);
                write_afc_file(afc, &dest, &entry.data).await?;
            }
        }
        PendingAsset::Pdf(pdf) => {
            let dest = format!("/Airlock/Book/{asset_id}");
            remove_if_exists(afc, &dest).await?;
            write_afc_file(afc, &dest, &pdf.bytes).await?;
        }
    }
    Ok(())
}

async fn read_books_plist_if_present(afc: &mut AfcClient) -> Result<Vec<BookEntry>> {
    match read_afc_file_if_present(afc, BOOKS_PLIST_PATH, MAX_PLIST_READ).await? {
        Some(bytes) if !bytes.is_empty() => parse_books_plist(&bytes),
        _ => Ok(Vec::new()),
    }
}

pub(crate) async fn read_library_id_or_default(afc: &mut AfcClient) -> String {
    atc_read_library_id(afc).await
}

async fn ensure_book_directories(afc: &mut AfcClient) -> Result<()> {
    for dir in ["/Airlock", "/Airlock/Book", "/Books", "/Books/Sync"] {
        ensure_dir(afc, dir).await?;
    }
    Ok(())
}

pub(crate) async fn ensure_dir(afc: &mut AfcClient, path: &str) -> Result<()> {
    match afc.mk_dir(path).await {
        Ok(()) => Ok(()),
        Err(idevice::IdeviceError::Afc(AfcError::ObjectExists)) => Ok(()),
        Err(e) => {
            // Some iOS versions return Success or DirNotEmpty/ObjectExists; verify via get_file_info
            if afc.get_file_info(path).await.is_ok() {
                Ok(())
            } else {
                Err(e).with_context(|| format!("creating AFC directory {path}"))
            }
        }
    }
}

pub(crate) async fn remove_if_exists(afc: &mut AfcClient, path: &str) -> Result<()> {
    match afc.get_file_info(path).await {
        Ok(_) => afc
            .remove_all(path)
            .await
            .with_context(|| format!("removing existing AFC path {path}")),
        Err(idevice::IdeviceError::Afc(AfcError::ObjectNotFound)) => Ok(()),
        Err(e) => Err(e).with_context(|| format!("checking AFC path {path}")),
    }
}

pub(crate) async fn read_afc_file_if_present(
    afc: &mut AfcClient,
    path: &str,
    max_bytes: usize,
) -> Result<Option<Vec<u8>>> {
    let info = match afc.get_file_info(path).await {
        Ok(info) => info,
        Err(idevice::IdeviceError::Afc(AfcError::ObjectNotFound)) => return Ok(None),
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
    let res = fd.read_entire().await;
    let _ = fd.close().await;
    let bytes = res.with_context(|| format!("reading AFC file {path}"))?;
    Ok(Some(bytes))
}

pub(crate) async fn write_afc_file(afc: &mut AfcClient, path: &str, data: &[u8]) -> Result<()> {
    let mut fd = afc
        .open(path, AfcFopenMode::Rw)
        .await
        .with_context(|| format!("opening AFC file {path} for writing"))?;
    let res = fd.write_entire(data).await;
    let close_res = fd.close().await;
    res.with_context(|| format!("writing AFC file {path}"))?;
    close_res.with_context(|| format!("closing AFC file {path}"))?;
    Ok(())
}

pub(crate) async fn send_atc(
    atc: &mut AtcClient,
    seq: &mut usize,
    _trace_dir: &Path,
    deadline: Instant,
    value: Value,
) -> Result<()> {
    *seq += 1;
    atc.send_plist(&value, deadline).await
}

pub(crate) async fn recv_atc_plist(atc: &mut AtcClient, deadline: Instant) -> Result<Value> {
    atc.recv_plist(deadline).await
}

pub(crate) fn command_name(value: &Value) -> Option<String> {
    value
        .as_dictionary()
        .and_then(|d| d.get("Command"))
        .and_then(|v| v.as_string())
        .map(ToString::to_string)
}

fn extract_book_asset_ids(value: &Value) -> Vec<String> {
    let Some(arr) = value
        .as_dictionary()
        .and_then(|d| d.get("Params"))
        .and_then(|v| v.as_dictionary())
        .and_then(|d| d.get("AssetManifest"))
        .and_then(|v| v.as_dictionary())
        .and_then(|d| d.get("Book"))
        .and_then(|v| v.as_array())
    else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|item| {
            item.as_dictionary()
                .and_then(|d| d.get("AssetID"))
                .and_then(|v| v.as_string())
                .map(ToString::to_string)
        })
        .collect()
}

pub(crate) fn dict<const N: usize>(entries: [(&str, Value); N]) -> Value {
    let mut map = Dictionary::new();
    for (k, v) in entries {
        map.insert(k.to_string(), v);
    }
    Value::Dictionary(map)
}

pub(crate) fn validate_host_name(host_name: &str) -> Result<()> {
    ensure!(
        !host_name.trim().is_empty()
            && host_name.len() <= 1024
            && !host_name.chars().any(char::is_control),
        "host name must contain 1..=1024 bytes of non-control text"
    );
    Ok(())
}

#[cfg(test)]
mod unpack_tests {
    use super::safe_join_rel;
    use std::path::Path;

    #[test]
    fn safe_join_rel_accepts_plain_nested_paths() {
        let root = Path::new("/tmp/book");
        assert_eq!(
            safe_join_rel(root, "OEBPS/text/ch1.xhtml").unwrap(),
            Path::new("/tmp/book/OEBPS/text/ch1.xhtml")
        );
        assert_eq!(
            safe_join_rel(root, "mimetype").unwrap(),
            Path::new("/tmp/book/mimetype")
        );
    }

    #[test]
    fn safe_join_rel_rejects_traversal_and_odd_paths() {
        let root = Path::new("/tmp/book");
        for bad in [
            "",
            "../evil",
            "a/../../evil",
            "/etc/passwd",
            "a//b",
            "a/./b",
            "a\\b",
            "a\0b",
        ] {
            assert!(safe_join_rel(root, bad).is_none(), "should reject {bad:?}");
        }
    }
}
