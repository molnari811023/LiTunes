//! Read-only Apple Books (`/Books/Books.plist`) and Synced Photos (`/Photos/Sync`) listing.

use crate::afc_io::{DcimEntry, MAX_DB_BYTES, connect_afc, read_file_if_present};
use anyhow::Result;
use idevice::IdeviceError;
use idevice::afc::errors::AfcError;
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Clone, Debug, Serialize)]
pub struct BookEntry {
    pub persistent_id: String,
    pub name: String,
    pub artist: String,
    pub extension: String,
    pub mime_type: String,
    pub path: String,
    pub afc_path: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct BookAuthorGroup {
    pub artist: String,
    pub book_count: usize,
    pub persistent_ids: Vec<String>,
    pub books: Vec<BookEntry>,
}

#[derive(Clone, Debug, Serialize)]
pub struct BooksListing {
    pub count: usize,
    pub author_count: usize,
    pub authors: Vec<BookAuthorGroup>,
    pub books: Vec<BookEntry>,
}

#[derive(Clone, Debug, Serialize)]
pub struct PhotoAssetEntry {
    pub uuid: String,
    pub original_file_name: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct PhotoAlbumEntry {
    pub uuid: String,
    pub album_name: String,
    pub asset_uuids: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct PhotosListing {
    pub library_uuid: String,
    pub asset_count: usize,
    pub album_count: usize,
    pub file_count: usize,
    pub albums: Vec<PhotoAlbumEntry>,
    pub assets: Vec<PhotoAssetEntry>,
    pub files: Vec<DcimEntry>,
}

/// List USB-synced EPUB/PDF books from `/Books/Books.plist`.
pub async fn list_books(udid: Option<&str>) -> Result<BooksListing> {
    let mut afc = connect_afc(udid).await?;
    let mut books = Vec::new();
    if let Some(bytes) = read_file_if_present(&mut afc, "/Books/Books.plist", MAX_DB_BYTES).await?
        && let Ok(val) = plist::from_bytes::<plist::Value>(&bytes)
        && let Some(arr) = val
            .as_dictionary()
            .and_then(|d| d.get("Books"))
            .and_then(|v| v.as_array())
    {
        for item in arr {
            let Some(dict) = item.as_dictionary() else {
                continue;
            };
            let get_str = |k: &str| {
                dict.get(k)
                    .and_then(|v| v.as_string())
                    .unwrap_or("")
                    .to_string()
            };
            let rel_path = get_str("Path");
            let afc_path = if rel_path.is_empty() {
                String::new()
            } else {
                format!("/Books/{}", rel_path.trim_start_matches('/'))
            };
            books.push(BookEntry {
                persistent_id: get_str("Persistent ID"),
                name: get_str("Name"),
                artist: get_str("Artist"),
                extension: get_str("Extension"),
                mime_type: get_str("MIME Type"),
                path: rel_path,
                afc_path,
            });
        }
    }

    let mut grouped: BTreeMap<String, Vec<BookEntry>> = BTreeMap::new();
    for b in &books {
        grouped.entry(b.artist.clone()).or_default().push(b.clone());
    }
    let authors: Vec<BookAuthorGroup> = grouped
        .into_iter()
        .map(|(artist, mut ab)| {
            ab.sort_by(|a, b| a.name.cmp(&b.name));
            let persistent_ids = ab.iter().map(|b| b.persistent_id.clone()).collect();
            BookAuthorGroup {
                artist,
                book_count: ab.len(),
                persistent_ids,
                books: ab,
            }
        })
        .collect();

    Ok(BooksListing {
        count: books.len(),
        author_count: authors.len(),
        authors,
        books,
    })
}

/// List USB-synced photo albums and assets from `/Photos/Sync/PhotoLibrary.plist(.lastsynced)`.
pub async fn list_photos(udid: Option<&str>) -> Result<PhotosListing> {
    let mut afc = connect_afc(udid).await?;
    let library_uuid = read_file_if_present(&mut afc, "/Photos/Sync/CurrentLibraryUUID.plist", MAX_DB_BYTES)
        .await?
        .and_then(|b| plist::from_bytes::<plist::Value>(&b).ok())
        .and_then(|v| {
            v.as_dictionary()
                .and_then(|d| d.get("libraryUUID"))
                .and_then(|s| s.as_string())
                .map(ToOwned::to_owned)
        })
        .unwrap_or_else(|| "00000000-0000-0000-0000-000000000000".into());

    let mut plist_bytes =
        read_file_if_present(&mut afc, "/Photos/Sync/PhotoLibrary.plist.lastsynced", MAX_DB_BYTES)
            .await?;
    if plist_bytes.is_none() {
        plist_bytes =
            read_file_if_present(&mut afc, "/Photos/Sync/PhotoLibrary.plist", MAX_DB_BYTES).await?;
    }

    let mut assets = Vec::new();
    let mut albums = Vec::new();
    if let Some(bytes) = plist_bytes
        && let Ok(val) = plist::from_bytes::<plist::Value>(&bytes)
        && let Some(updates) = val
            .as_dictionary()
            .and_then(|d| d.get("updates"))
            .and_then(|v| v.as_array())
    {
        for item in updates {
            let Some(dict) = item.as_dictionary() else {
                continue;
            };
            let item_type = dict.get("itemType").and_then(|v| v.as_string()).unwrap_or("");
            let uuid = dict
                .get("uuid")
                .and_then(|v| v.as_string())
                .unwrap_or("")
                .to_string();
            match item_type {
                "Asset" => {
                    let original_file_name = dict
                        .get("originalFileName")
                        .and_then(|v| v.as_string())
                        .unwrap_or("")
                        .to_string();
                    assets.push(PhotoAssetEntry {
                        uuid,
                        original_file_name,
                    });
                }
                "Album" => {
                    let album_name = dict
                        .get("albumName")
                        .and_then(|v| v.as_string())
                        .unwrap_or("")
                        .to_string();
                    let asset_uuids = dict
                        .get("assets")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|v| v.as_string().map(ToOwned::to_owned))
                                .collect()
                        })
                        .unwrap_or_default();
                    albums.push(PhotoAlbumEntry {
                        uuid,
                        album_name,
                        asset_uuids,
                    });
                }
                _ => {}
            }
        }
    }

    let mut files = Vec::new();
    if let Ok(folders) = afc.list_dir("/PhotoData/Sync").await {
        for folder in folders {
            if folder == "." || folder == ".." {
                continue;
            }
            let dir_path = format!("/PhotoData/Sync/{folder}");
            let Ok(info) = afc.get_file_info(&dir_path).await else {
                continue;
            };
            if info.st_ifmt != "S_IFDIR" {
                continue;
            }
            if let Ok(children) = afc.list_dir(&dir_path).await {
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
                    files.push(DcimEntry {
                        path: full,
                        folder: folder.clone(),
                        name,
                        extension: ext,
                        size: cinfo.size as u64,
                    });
                }
            }
        }
    } else if let Err(IdeviceError::Afc(AfcError::ObjectNotFound)) = afc.list_dir("/PhotoData/Sync").await {
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));

    Ok(PhotosListing {
        library_uuid,
        asset_count: assets.len(),
        album_count: albums.len(),
        file_count: files.len(),
        albums,
        assets,
        files,
    })
}
