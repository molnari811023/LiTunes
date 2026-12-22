//! 1. Media module: Music, Audiobooks, Books, Movies, Podcasts, Ringtones,
//! Synced Photos, and Camera (DCIM).

pub mod afc_io;
pub mod app_docs;
pub mod atc;
pub mod books;
pub mod books_photos;
pub mod browser;
pub mod camera_gallery;
pub mod cover;
pub mod edit_media;
pub mod init;
pub mod library_db;
pub mod media_sync;
pub mod mount;
pub mod photos_sync;
pub mod playlists;
pub mod prefs;
pub mod qr_import;
pub mod signing;
pub mod smart_send;
pub mod verify;

pub use afc_io::{
    CameraPullReport, DcimEntry, DcimListing, list_dcim, pull_afc_file, pull_dcim_all,
};
pub use app_docs::{
    AppDocEntry, AppDocTransferReport, AppDocsListing, AppTrashInfo, clean_all_apps_trash,
    clean_app_trash, inspect_app_trash, list_app_documents, list_file_sharing_apps,
    pull_app_document, push_app_document, remove_app_document, scan_all_apps_trash,
};
pub use books_photos::{
    BookAuthorGroup, BookEntry, BooksListing, PhotoAlbumEntry, PhotoAssetEntry, PhotosListing,
    list_books, list_photos,
};
pub use browser::{
    PhoneBrowseItem, PhoneBrowseListing, PhoneItemCapabilities, browse_app_documents,
    browse_phone_category,
};
pub use camera_gallery::{
    CameraAlbum, CameraAlbumSummary, CameraAlbumsOverview, CameraGalleryItem,
    CameraGalleryListing, list_camera_gallery,
};
pub use cover::{
    CoverSelection, DEFAULT_MAX_PX, NormalizedCover, normalize_for_device, select_cover, sniff,
};
pub use edit_media::{
    MediaClearReport, MediaEditPatch, MediaEditReport, clear_media_category, edit_media_item,
};
pub use init::{
    DbState, InitPlan, InitReadiness, InitReport, LibraryPlaylist, plan_init, run_init,
};
pub use library_db::{
    AlbumGroup, ArtistGroup, CollectionGroup, GroupedMediaListing, MediaItemEntry, MusicLibrary,
    MusicLibraryStats, list_audiobooks, list_movies, list_music, list_podcasts, list_ringtones,
    music_stats,
};
pub use media_sync::{
    AddedMediaItem, MediaAddProgress, MediaAddReport, MediaRemoveReport, add_media_items,
    add_media_items_with_options, add_media_items_with_progress, remove_media_items,
};
pub use media_sync::{LocalAudioTagInspection, inspect_local_media_tags};
pub use mount::{MountReport, mount_afc_embedded, mount_media, unmount_media};
pub use playlists::{
    PlaylistEntry, PlaylistMutationReport, PlaylistTrackEntry, create_playlist, delete_playlist,
    list_playlists, update_playlist,
};
pub use qr_import::{QrImportServer, detect_lan_ip, render_qr_halfblocks, start_qr_import_server};
pub use smart_send::{
    SmartSendAssignment, SmartSendExecutionItem, SmartSendExecutionReport, SmartSendGroup,
    SmartSendOption, SmartSendPlan, SmartSendProgress, execute_smart_send,
    execute_smart_send_with_progress, plan_smart_send,
};
pub use verify::{
    ExpectedMediaItem, MediaVerifyReport, VerifyItemReport, audit_media_category,
    verify_written_items,
};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    Music,
    Audiobook,
    Book,
    Movie,
    Podcast,
    Ringtone,
    SyncedPhoto,
    CameraDcim,
    AppDocuments,
}

#[derive(Clone, Debug, Serialize)]
pub struct MediaCategoryInfo {
    pub kind: MediaKind,
    pub label: &'static str,
    pub supports_list: bool,
    pub supports_add: bool,
    pub supports_pull: bool,
    pub supports_remove: bool,
}

pub fn supported_categories() -> Vec<MediaCategoryInfo> {
    vec![
        MediaCategoryInfo {
            kind: MediaKind::Music,
            label: "Zene (Music)",
            supports_list: true,
            supports_add: true,
            supports_pull: true,
            supports_remove: true,
        },
        MediaCategoryInfo {
            kind: MediaKind::Audiobook,
            label: "Hangoskönyvek",
            supports_list: true,
            supports_add: true,
            supports_pull: true,
            supports_remove: true,
        },
        MediaCategoryInfo {
            kind: MediaKind::Book,
            label: "Könyvek (EPUB / PDF)",
            supports_list: true,
            supports_add: true,
            supports_pull: true,
            supports_remove: true,
        },
        MediaCategoryInfo {
            kind: MediaKind::Movie,
            label: "Filmek (Apple TV)",
            supports_list: true,
            supports_add: true,
            supports_pull: true,
            supports_remove: true,
        },
        MediaCategoryInfo {
            kind: MediaKind::Podcast,
            label: "Podcastok",
            supports_list: true,
            supports_add: true,
            supports_pull: true,
            supports_remove: true,
        },
        MediaCategoryInfo {
            kind: MediaKind::Ringtone,
            label: "Csengőhangok",
            supports_list: true,
            supports_add: true,
            supports_pull: true,
            supports_remove: true,
        },
        MediaCategoryInfo {
            kind: MediaKind::SyncedPhoto,
            label: "Szinkronizált fotók",
            supports_list: true,
            supports_add: true,
            supports_pull: true,
            supports_remove: true,
        },
        MediaCategoryInfo {
            kind: MediaKind::CameraDcim,
            label: "Kamera (DCIM)",
            supports_list: true,
            supports_add: false,
            supports_pull: true,
            supports_remove: false,
        },
        MediaCategoryInfo {
            kind: MediaKind::AppDocuments,
            label: "App fájlok (VLC stb.)",
            supports_list: true,
            supports_add: true,
            supports_pull: true,
            supports_remove: true,
        },
    ]
}
