//! Unified phone media & App Documents browser with per-item edit/artwork/pull/remove capability flags.

use crate::MediaKind;
use crate::afc_io::list_dcim;
use crate::app_docs::list_app_documents;
use crate::books_photos::{list_books, list_photos};
use crate::library_db::{list_audiobooks, list_movies, list_music, list_podcasts, list_ringtones};
use anyhow::{Result, bail};
use serde::Serialize;

#[derive(Clone, Copy, Debug, Serialize)]
pub struct PhoneItemCapabilities {
    pub can_edit_metadata: bool,
    pub can_edit_artwork: bool,
    pub can_pull: bool,
    pub can_remove: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct PhoneBrowseItem {
    pub category: String,
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub afc_path: Option<String>,
    pub size_bytes: Option<u64>,
    pub capabilities: PhoneItemCapabilities,
}

#[derive(Clone, Debug, Serialize)]
pub struct PhoneBrowseListing {
    pub category: String,
    pub count: usize,
    pub items: Vec<PhoneBrowseItem>,
}

fn capabilities_for(kind: MediaKind) -> PhoneItemCapabilities {
    match kind {
        MediaKind::Music | MediaKind::Audiobook | MediaKind::Movie | MediaKind::Podcast => {
            PhoneItemCapabilities {
                can_edit_metadata: true,
                can_edit_artwork: true,
                can_pull: true,
                can_remove: true,
            }
        }
        MediaKind::Book | MediaKind::Ringtone => PhoneItemCapabilities {
            can_edit_metadata: true,
            can_edit_artwork: false,
            can_pull: true,
            can_remove: true,
        },
        MediaKind::SyncedPhoto => PhoneItemCapabilities {
            can_edit_metadata: false,
            can_edit_artwork: false,
            can_pull: true,
            can_remove: true,
        },
        MediaKind::CameraDcim => PhoneItemCapabilities {
            can_edit_metadata: false,
            can_edit_artwork: false,
            can_pull: true,
            can_remove: false,
        },
        MediaKind::AppDocuments => PhoneItemCapabilities {
            can_edit_metadata: false,
            can_edit_artwork: false,
            can_pull: true,
            can_remove: true,
        },
    }
}

/// Lists items of a device media category with uniform fields and per-item edit capabilities.
pub async fn browse_phone_category(udid: Option<&str>, kind: MediaKind) -> Result<PhoneBrowseListing> {
    let caps = capabilities_for(kind);
    let cat_name = format!("{kind:?}").to_ascii_lowercase();
    let mut items = Vec::new();

    match kind {
        MediaKind::Music => {
            let lib = list_music(udid).await?;
            for artist in lib.artists {
                for album in artist.albums {
                    for t in album.tracks {
                        items.push(PhoneBrowseItem {
                            category: "music".to_string(),
                            id: t.pid.to_string(),
                            title: t.title,
                            subtitle: format!("{} — {}", t.artist, t.album),
                            afc_path: Some(t.location),
                            size_bytes: Some(t.file_size),
                            capabilities: caps,
                        });
                    }
                }
            }
        }
        MediaKind::Audiobook | MediaKind::Movie | MediaKind::Podcast | MediaKind::Ringtone => {
            let listing = match kind {
                MediaKind::Audiobook => list_audiobooks(udid).await?,
                MediaKind::Movie => list_movies(udid).await?,
                MediaKind::Podcast => list_podcasts(udid).await?,
                MediaKind::Ringtone => list_ringtones(udid).await?,
                _ => unreachable!(),
            };
            for t in listing.items {
                items.push(PhoneBrowseItem {
                    category: cat_name.clone(),
                    id: t.pid.to_string(),
                    title: t.title,
                    subtitle: format!("{} — {}", t.artist, t.album),
                    afc_path: Some(t.location),
                    size_bytes: Some(t.file_size),
                    capabilities: caps,
                });
            }
        }
        MediaKind::Book => {
            let listing = list_books(udid).await?;
            for author in listing.authors {
                for b in author.books {
                    items.push(PhoneBrowseItem {
                        category: "book".to_string(),
                        id: b.persistent_id,
                        title: b.name,
                        subtitle: format!("{} ({})", b.artist, b.extension),
                        afc_path: Some(format!("/Books/{}", b.path.trim_start_matches('/'))),
                        size_bytes: None,
                        capabilities: caps,
                    });
                }
            }
        }
        MediaKind::SyncedPhoto => {
            let listing = list_photos(udid).await?;
            for a in listing.assets {
                items.push(PhoneBrowseItem {
                    category: "synced_photo".to_string(),
                    id: a.uuid,
                    title: a.original_file_name,
                    subtitle: "Synced Photo".to_string(),
                    afc_path: None,
                    size_bytes: None,
                    capabilities: caps,
                });
            }
        }
        MediaKind::CameraDcim => {
            let listing = list_dcim(udid).await?;
            for f in listing.files {
                items.push(PhoneBrowseItem {
                    category: "camera_dcim".to_string(),
                    id: f.path.clone(),
                    title: f.name,
                    subtitle: f.folder,
                    afc_path: Some(f.path),
                    size_bytes: Some(f.size),
                    capabilities: caps,
                });
            }
        }
        MediaKind::AppDocuments => {
            bail!("Use browse_app_documents(udid, bundle_id, dir) for App Documents");
        }
    }

    Ok(PhoneBrowseListing {
        category: cat_name,
        count: items.len(),
        items,
    })
}

/// Lists an app's `/Documents` entries with uniform capability flags.
pub async fn browse_app_documents(
    udid: Option<&str>,
    bundle_id: &str,
    dir: Option<&str>,
) -> Result<PhoneBrowseListing> {
    let ls = list_app_documents(udid, bundle_id, dir).await?;
    let caps = capabilities_for(MediaKind::AppDocuments);
    let items = ls
        .entries
        .into_iter()
        .map(|e| PhoneBrowseItem {
            category: format!("app:{bundle_id}"),
            id: e.path.clone(),
            title: e.name,
            subtitle: if e.is_dir {
                "Mappa".to_string()
            } else {
                format!("{} B", e.size)
            },
            afc_path: Some(e.path),
            size_bytes: (!e.is_dir).then_some(e.size),
            capabilities: PhoneItemCapabilities {
                can_pull: !e.is_dir,
                ..caps
            },
        })
        .collect::<Vec<_>>();

    Ok(PhoneBrowseListing {
        category: format!("app:{bundle_id}"),
        count: items.len(),
        items,
    })
}
