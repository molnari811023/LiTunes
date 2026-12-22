//! Single-panel Media File Manager for `litunes-tui` with full-width Local <-> iPhone quick-switch (`v`),
//! hierarchical iPhone browsing (Categories -> Music Artists -> Albums -> Tracks, Audiobook/Podcast Groups, App Documents folders),
//! multi-select (`Space`/`a`) + folder/artist/album/multi-file download (`d`) into `XDG_DOCUMENTS_DIR/iPhone_<Category|App>`,
//! Smart Send dialog (unified sync + App Documents targets + ID3 tag warnings),
//! capability-aware metadata/artwork editing (`e` / `c`), and delete (`x`).

use litunes_apps::InstalledApp;
use litunes_core::Section;
use litunes_media::{
    CameraGalleryListing, GroupedMediaListing, MediaEditPatch, MediaKind, MusicLibrary,
    PhoneBrowseItem, PhoneItemCapabilities, PlaylistEntry, QrImportServer, SmartSendAssignment,
    SmartSendPlan, audit_media_category, browse_app_documents, browse_phone_category,
    clear_media_category, edit_media_item, execute_smart_send_with_progress, list_app_documents,
    list_audiobooks, list_camera_gallery, list_file_sharing_apps, list_music, list_playlists,
    list_podcasts, plan_init, plan_smart_send, pull_afc_file, pull_app_document,
    remove_app_document, remove_media_items, run_init, start_qr_import_server,
};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap},
};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use tokio::sync::mpsc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaViewPane {
    Local,
    Phone,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PhoneLevel {
    Categories,
    MusicArtists,
    MusicAlbums { artist: String },
    MusicTracks { artist: String, album: String },
    GroupedCollections { kind: MediaKind },
    GroupedItems { kind: MediaKind, album: String },
    CameraAlbums,
    CameraAlbumItems { album_id: String, album_name: String },
    AppDocsApps,
    AppDocsFiles { bundle_id: String, dir: Option<String> },
    CategoryItems { kind: MediaKind },
    Playlists,
    PlaylistTracks { sync_id: i64, name: String },
}

#[derive(Clone, Debug)]
pub struct LocalEntry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub size_bytes: u64,
}

#[derive(Clone, Debug)]
pub enum MediaModal {
    None,
    SmartSend {
        plan: SmartSendPlan,
        group_idx: usize,
        selected_options: Vec<usize>,
        album_input: String,
        artist_input: String,
        editing_field: Option<u8>,
    },
    ConfirmDelete {
        items: Vec<PhoneBrowseItem>,
        kind: MediaKind,
        app_bundle: Option<String>,
    },
    QrImport {
        server: QrImportServer,
    },
    PlaylistEdit {
        sync_id: Option<i64>,
        name: String,
        track_pids: Vec<i64>,
    },
    EditMetadata {
        kind: MediaKind,
        item_id: String,
        title: String,
        artist: String,
        album: String,
        field: u8,
    },
    EditArtwork {
        kind: MediaKind,
        item_id: String,
        item_title: String,
        path_input: String,
    },
    ConfirmClearCategory {
        kind: MediaKind,
    },
    ConfirmInitLibrary,
}

#[derive(Debug)]
pub enum MediaAsyncMsg {
    SmartPlanReady(Result<SmartSendPlan, String>),
    SmartSendProgress {
        done: usize,
        total: usize,
        phase: String,
    },
    SmartSendDone(Result<String, String>),
    MusicLoaded(Result<MusicLibrary, String>),
    GroupedLoaded {
        kind: MediaKind,
        listing: Result<GroupedMediaListing, String>,
    },
    CameraGalleryLoaded(Result<CameraGalleryListing, String>),
    PhoneLoaded {
        category_label: String,
        kind: MediaKind,
        app_bundle: Option<String>,
        app_dir: Option<String>,
        items: Result<Vec<PhoneBrowseItem>, String>,
    },
    AppDocsAppsLoaded(Result<Vec<InstalledApp>, String>),
    PlaylistsLoaded(Result<Vec<PlaylistEntry>, String>),
    QrServerStarted(Result<QrImportServer, String>),
    TrashScanned(Result<Vec<litunes_media::AppTrashInfo>, String>),
    ActionDone {
        msg: Result<String, String>,
        refresh_after: bool,
    },
}

#[derive(Clone, Debug)]
pub enum DownloadEntry {
    AfcFile {
        afc_path: String,
        rel_dest: PathBuf,
    },
    BookItem {
        id: String,
        rel_dest: PathBuf,
    },
    SyncedPhotoItem {
        uuid: String,
        rel_dest: PathBuf,
    },
    AppDocFile {
        bundle_id: String,
        remote_path: String,
        rel_dest: PathBuf,
    },
    AppDocDir {
        bundle_id: String,
        remote_dir: String,
        rel_dest_prefix: PathBuf,
    },
}

pub struct MediaManagerState {
    pub pane: MediaViewPane,
    pub local_dir: PathBuf,
    pub local_entries: Vec<LocalEntry>,
    pub local_idx: usize,
    pub local_selected: BTreeSet<PathBuf>,
    local_stamp: Option<(std::time::SystemTime, usize)>,
    local_settle_until: Option<std::time::Instant>,

    pub phone_level: PhoneLevel,
    pub phone_category_idx: usize,
    pub phone_idx: usize,
    pub phone_selected: BTreeSet<usize>,
    pub phone_loaded_label: String,
    pub music_lib: Option<MusicLibrary>,
    pub grouped_lib: Option<GroupedMediaListing>,
    pub camera_gallery: Option<CameraGalleryListing>,
    pub sharing_apps: Vec<InstalledApp>,
    pub app_trash_bytes: std::collections::BTreeMap<String, u64>,
    pub playlists: Vec<PlaylistEntry>,
    pub phone_items: Vec<PhoneBrowseItem>,

    pub modal: MediaModal,
    pub busy_msg: Option<String>,
}

impl MediaManagerState {
    pub fn new() -> Self {
        let start_dir = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        let mut st = Self {
            pane: MediaViewPane::Local,
            local_dir: start_dir,
            local_entries: Vec::new(),
            local_idx: 0,
            local_selected: BTreeSet::new(),
            local_stamp: None,
            local_settle_until: None,
            phone_level: PhoneLevel::Categories,
            phone_category_idx: 0,
            phone_idx: 0,
            phone_selected: BTreeSet::new(),
            phone_loaded_label: "Categories".into(),
            music_lib: None,
            grouped_lib: None,
            camera_gallery: None,
            sharing_apps: Vec::new(),
            app_trash_bytes: std::collections::BTreeMap::new(),
            playlists: Vec::new(),
            phone_items: Vec::new(),
            modal: MediaModal::None,
            busy_msg: None,
        };
        st.reload_local_dir();
        st
    }

    fn compute_dir_stamp(dir: &Path) -> Option<(std::time::SystemTime, usize)> {
        let md = fs::metadata(dir).ok()?;
        let mtime = md.modified().ok()?;
        let count = fs::read_dir(dir).ok()?.flatten().count();
        Some((mtime, count))
    }

    /// Returns `true` if `local_dir` changed externally (or is within the 2s post-change
    /// settle window while a file copy is still growing).
    pub fn local_dir_changed(&mut self) -> bool {
        let stamp = Self::compute_dir_stamp(&self.local_dir);
        let changed = stamp != self.local_stamp;
        self.local_stamp = stamp;
        if changed {
            self.local_settle_until =
                Some(std::time::Instant::now() + std::time::Duration::from_secs(2));
            return true;
        }
        self.local_settle_until
            .is_some_and(|until| until > std::time::Instant::now())
    }

    /// Reload `local_dir` while keeping the cursor anchored on the same path and pruning
    /// any deleted files from `local_selected`.
    pub fn reload_local_dir_preserving_cursor(&mut self) {
        let anchor = self.local_entries.get(self.local_idx).map(|e| e.path.clone());
        self.reload_local_dir();
        if let Some(anchor) = anchor
            && let Some(pos) = self.local_entries.iter().position(|e| e.path == anchor)
        {
            self.local_idx = pos;
        }
        let existing: BTreeSet<PathBuf> = self.local_entries.iter().map(|e| e.path.clone()).collect();
        self.local_selected.retain(|p| existing.contains(p));
    }

    pub fn reload_local_dir(&mut self) {
        self.local_stamp = Self::compute_dir_stamp(&self.local_dir);
        let mut entries = Vec::new();
        if let Some(parent) = self.local_dir.parent() {
            entries.push(LocalEntry {
                path: parent.to_path_buf(),
                name: "..".to_string(),
                is_dir: true,
                size_bytes: 0,
            });
        }
        if let Ok(rd) = fs::read_dir(&self.local_dir) {
            let mut dirs = Vec::new();
            let mut files = Vec::new();
            for e in rd.flatten() {
                let p = e.path();
                let name = e.file_name().to_string_lossy().to_string();
                if name.starts_with('.') {
                    continue;
                }
                let meta = fs::metadata(&p).ok();
                let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
                let size_bytes = if is_dir {
                    0
                } else {
                    meta.as_ref().map_or(0, |m| m.len())
                };
                let item = LocalEntry {
                    path: p,
                    name,
                    is_dir,
                    size_bytes,
                };
                if is_dir {
                    dirs.push(item);
                } else {
                    files.push(item);
                }
            }
            dirs.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
            files.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
            entries.extend(dirs);
            entries.extend(files);
        }
        self.local_entries = entries;
        if self.local_idx >= self.local_entries.len() {
            self.local_idx = 0;
        }
    }

    pub fn toggle_pane(&mut self) {
        self.pane = match self.pane {
            MediaViewPane::Local => MediaViewPane::Phone,
            MediaViewPane::Phone => MediaViewPane::Local,
        };
    }

    pub fn phone_list_len(&self) -> usize {
        match &self.phone_level {
            PhoneLevel::Categories => Section::Media.sidebar_items().len(),
            PhoneLevel::MusicArtists => self.music_lib.as_ref().map_or(0, |m| m.artists.len()),
            PhoneLevel::MusicAlbums { artist } => self
                .music_lib
                .as_ref()
                .and_then(|m| m.artists.iter().find(|a| &a.artist == artist))
                .map_or(0, |a| a.albums.len()),
            PhoneLevel::MusicTracks { artist, album } => self
                .music_lib
                .as_ref()
                .and_then(|m| m.artists.iter().find(|a| &a.artist == artist))
                .and_then(|a| a.albums.iter().find(|al| &al.album == album))
                .map_or(0, |al| al.tracks.len()),
            PhoneLevel::GroupedCollections { .. } => {
                self.grouped_lib.as_ref().map_or(0, |g| g.groups.len())
            }
            PhoneLevel::GroupedItems { album, .. } => self
                .grouped_lib
                .as_ref()
                .and_then(|g| g.groups.iter().find(|c| &c.album == album))
                .map_or(0, |c| c.items.len()),
            PhoneLevel::CameraAlbums => self
                .camera_gallery
                .as_ref()
                .map_or(0, |g| g.albums.len()),
            PhoneLevel::CameraAlbumItems { album_id, .. } => self
                .camera_gallery
                .as_ref()
                .and_then(|g| g.albums.iter().find(|a| &a.id == album_id))
                .map_or(0, |a| a.items.len()),
            PhoneLevel::AppDocsApps => self.sharing_apps.len(),
            PhoneLevel::Playlists => self.playlists.len(),
            PhoneLevel::PlaylistTracks { sync_id, .. } => self
                .playlists
                .iter()
                .find(|p| p.sync_id == *sync_id)
                .map_or(0, |p| p.tracks.len()),
            PhoneLevel::AppDocsFiles { .. } | PhoneLevel::CategoryItems { .. } => {
                self.phone_items.len()
            }
        }
    }

    pub fn move_list(&mut self, delta: isize) {
        match self.pane {
            MediaViewPane::Local => {
                if !self.local_entries.is_empty() {
                    self.local_idx =
                        (self.local_idx as isize + delta).rem_euclid(self.local_entries.len() as isize)
                            as usize;
                }
            }
            MediaViewPane::Phone => {
                let len = self.phone_list_len();
                if len > 0 {
                    self.phone_idx = (self.phone_idx as isize + delta).rem_euclid(len as isize) as usize;
                }
            }
        }
    }

    pub fn toggle_phone_selection(&mut self) {
        let len = self.phone_list_len();
        if self.phone_idx < len && !matches!(self.phone_level, PhoneLevel::Categories | PhoneLevel::AppDocsApps) {
            if !self.phone_selected.remove(&self.phone_idx) {
                self.phone_selected.insert(self.phone_idx);
            }
        }
    }

    pub fn toggle_phone_select_all(&mut self) {
        let len = self.phone_list_len();
        if len == 0 || matches!(self.phone_level, PhoneLevel::Categories | PhoneLevel::AppDocsApps) {
            return;
        }
        if self.phone_selected.len() == len {
            self.phone_selected.clear();
        } else {
            self.phone_selected = (0..len).collect();
        }
    }

    pub fn selected_phone_indices(&self) -> Vec<usize> {
        if !self.phone_selected.is_empty() {
            return self.phone_selected.iter().copied().collect();
        }
        if self.phone_idx < self.phone_list_len() {
            vec![self.phone_idx]
        } else {
            Vec::new()
        }
    }

    pub fn selected_or_current_local_files(&self) -> Vec<PathBuf> {
        if !self.local_selected.is_empty() {
            return self
                .local_selected
                .iter()
                .filter(|p| p.is_file() || p.is_dir())
                .cloned()
                .collect();
        }
        self.local_entries
            .get(self.local_idx)
            .filter(|e| e.name != ".." && (e.path.is_file() || e.path.is_dir()))
            .map(|e| vec![e.path.clone()])
            .unwrap_or_default()
    }

    pub fn phone_item_at(&self, idx: usize) -> Option<PhoneBrowseItem> {
        match &self.phone_level {
            PhoneLevel::MusicTracks { artist, album } => {
                let t = self
                    .music_lib
                    .as_ref()?
                    .artists
                    .iter()
                    .find(|a| &a.artist == artist)?
                    .albums
                    .iter()
                    .find(|al| &al.album == album)?
                    .tracks
                    .get(idx)?;
                Some(PhoneBrowseItem {
                    category: "music".to_string(),
                    id: t.pid.to_string(),
                    title: t.title.clone(),
                    subtitle: format!("{} — {}", t.artist, t.album),
                    afc_path: Some(t.location.clone()),
                    size_bytes: Some(t.file_size),
                    capabilities: PhoneItemCapabilities {
                        can_edit_metadata: true,
                        can_edit_artwork: true,
                        can_pull: true,
                        can_remove: true,
                    },
                })
            }
            PhoneLevel::GroupedItems { kind, album } => {
                let t = self
                    .grouped_lib
                    .as_ref()?
                    .groups
                    .iter()
                    .find(|c| &c.album == album)?
                    .items
                    .get(idx)?;
                Some(PhoneBrowseItem {
                    category: format!("{kind:?}").to_ascii_lowercase(),
                    id: t.pid.to_string(),
                    title: t.title.clone(),
                    subtitle: format!("{} — {}", t.artist, t.album),
                    afc_path: Some(t.location.clone()),
                    size_bytes: Some(t.file_size),
                    capabilities: PhoneItemCapabilities {
                        can_edit_metadata: true,
                        can_edit_artwork: true,
                        can_pull: true,
                        can_remove: true,
                    },
                })
            }
            PhoneLevel::CameraAlbumItems { album_id, .. } => {
                let it = self
                    .camera_gallery
                    .as_ref()?
                    .albums
                    .iter()
                    .find(|a| &a.id == album_id)?
                    .items
                    .get(idx)?;
                Some(PhoneBrowseItem {
                    category: "camera_dcim".to_string(),
                    id: it.id.clone(),
                    title: it.filename.clone(),
                    subtitle: it
                        .created_at
                        .clone()
                        .unwrap_or_else(|| it.directory.clone()),
                    afc_path: Some(it.afc_path.clone()),
                    size_bytes: it.size_bytes,
                    capabilities: PhoneItemCapabilities {
                        can_edit_metadata: false,
                        can_edit_artwork: false,
                        can_pull: true,
                        can_remove: false,
                    },
                })
            }
            PhoneLevel::AppDocsFiles { .. } | PhoneLevel::CategoryItems { .. } => {
                self.phone_items.get(idx).cloned()
            }
            _ => None,
        }
    }

    pub fn current_phone_item(&self) -> Option<PhoneBrowseItem> {
        self.phone_item_at(self.phone_idx)
    }

    pub fn selected_or_current_phone_items(&self) -> Vec<PhoneBrowseItem> {
        let mut indices = self.selected_phone_indices();
        indices.sort_unstable();
        indices
            .into_iter()
            .filter_map(|i| self.phone_item_at(i))
            .collect()
    }

    pub fn selected_music_track_pids(&self) -> Vec<i64> {
        let mut indices: Vec<usize> = self.phone_selected.iter().copied().collect();
        if indices.is_empty() {
            indices.push(self.phone_idx);
        }
        let mut pids = Vec::new();
        match &self.phone_level {
            PhoneLevel::MusicArtists => {
                if let Some(lib) = &self.music_lib {
                    for i in indices {
                        if let Some(art) = lib.artists.get(i) {
                            for al in &art.albums {
                                pids.extend(al.pids.iter().copied());
                            }
                        }
                    }
                }
            }
            PhoneLevel::MusicAlbums { artist } => {
                if let Some(lib) = &self.music_lib
                    && let Some(art) = lib.artists.iter().find(|a| &a.artist == artist)
                {
                    for i in indices {
                        if let Some(al) = art.albums.get(i) {
                            pids.extend(al.pids.iter().copied());
                        }
                    }
                }
            }
            PhoneLevel::MusicTracks { artist, album } => {
                if let Some(lib) = &self.music_lib
                    && let Some(art) = lib.artists.iter().find(|a| &a.artist == artist)
                    && let Some(al) = art.albums.iter().find(|a| &a.album == album)
                {
                    for i in indices {
                        if let Some(t) = al.tracks.get(i) {
                            pids.push(t.pid);
                        }
                    }
                }
            }
            _ => {}
        }
        pids
    }

    pub fn active_kind_and_bundle(&self) -> (MediaKind, Option<String>) {
        match &self.phone_level {
            PhoneLevel::MusicArtists
            | PhoneLevel::MusicAlbums { .. }
            | PhoneLevel::MusicTracks { .. }
            | PhoneLevel::Playlists
            | PhoneLevel::PlaylistTracks { .. } => (MediaKind::Music, None),
            PhoneLevel::GroupedCollections { kind } | PhoneLevel::GroupedItems { kind, .. } => {
                (*kind, None)
            }
            PhoneLevel::CameraAlbums | PhoneLevel::CameraAlbumItems { .. } => {
                (MediaKind::CameraDcim, None)
            }
            PhoneLevel::AppDocsApps => (MediaKind::AppDocuments, None),
            PhoneLevel::AppDocsFiles { bundle_id, .. } => {
                (MediaKind::AppDocuments, Some(bundle_id.clone()))
            }
            PhoneLevel::CategoryItems { kind } => (*kind, None),
            PhoneLevel::Categories => (sidebar_idx_to_kind(self.phone_category_idx), None),
        }
    }

    pub fn download_dest_dir(&self) -> PathBuf {
        let base = xdg_documents_dir();
        let sub = match &self.phone_level {
            PhoneLevel::MusicArtists
            | PhoneLevel::MusicAlbums { .. }
            | PhoneLevel::MusicTracks { .. }
            | PhoneLevel::Playlists
            | PhoneLevel::PlaylistTracks { .. } => "iPhone_Music".to_string(),
            PhoneLevel::GroupedCollections { kind } | PhoneLevel::GroupedItems { kind, .. } => {
                match kind {
                    MediaKind::Audiobook => "iPhone_Audiobooks".to_string(),
                    MediaKind::Podcast => "iPhone_Podcasts".to_string(),
                    _ => "iPhone".to_string(),
                }
            }
            PhoneLevel::CameraAlbums | PhoneLevel::CameraAlbumItems { .. } => {
                "iPhone_Camera".to_string()
            }
            PhoneLevel::AppDocsFiles { bundle_id, .. } => {
                let app_name = self
                    .sharing_apps
                    .iter()
                    .find(|a| &a.bundle_id == bundle_id)
                    .map(|a| a.name.as_str())
                    .unwrap_or(bundle_id.as_str());
                format!("iPhone_{}", safe_fs_name(app_name))
            }
            PhoneLevel::AppDocsApps => "iPhone_AppDocuments".to_string(),
            PhoneLevel::CategoryItems { kind } => match kind {
                MediaKind::Music => "iPhone_Music".to_string(),
                MediaKind::Audiobook => "iPhone_Audiobooks".to_string(),
                MediaKind::Book => "iPhone_Books".to_string(),
                MediaKind::Movie => "iPhone_Movies".to_string(),
                MediaKind::Podcast => "iPhone_Podcasts".to_string(),
                MediaKind::Ringtone => "iPhone_Ringtones".to_string(),
                MediaKind::SyncedPhoto => "iPhone_Photos".to_string(),
                MediaKind::CameraDcim => "iPhone_Camera".to_string(),
                MediaKind::AppDocuments => "iPhone_AppDocuments".to_string(),
            },
            PhoneLevel::Categories => "iPhone".to_string(),
        };
        base.join(sub)
    }

    /// Collects all files for the selected (or focused) items/folders/artists/albums on the iPhone.
    pub fn collect_download_entries(&self) -> Vec<DownloadEntry> {
        let indices = self.selected_phone_indices();
        let mut out = Vec::new();
        match &self.phone_level {
            PhoneLevel::MusicArtists => {
                if let Some(lib) = &self.music_lib {
                    for idx in indices {
                        if let Some(art) = lib.artists.get(idx) {
                            for alb in &art.albums {
                                for t in &alb.tracks {
                                    let fname = clean_track_filename(t.track_number, &t.title, &t.location);
                                    out.push(DownloadEntry::AfcFile {
                                        afc_path: t.location.clone(),
                                        rel_dest: PathBuf::from(safe_fs_name(&art.artist))
                                            .join(safe_fs_name(&alb.album))
                                            .join(fname),
                                    });
                                }
                            }
                        }
                    }
                }
            }
            PhoneLevel::MusicAlbums { artist } => {
                if let Some(art) = self
                    .music_lib
                    .as_ref()
                    .and_then(|m| m.artists.iter().find(|a| &a.artist == artist))
                {
                    for idx in indices {
                        if let Some(alb) = art.albums.get(idx) {
                            for t in &alb.tracks {
                                let fname = clean_track_filename(t.track_number, &t.title, &t.location);
                                out.push(DownloadEntry::AfcFile {
                                    afc_path: t.location.clone(),
                                    rel_dest: PathBuf::from(safe_fs_name(&art.artist))
                                        .join(safe_fs_name(&alb.album))
                                        .join(fname),
                                });
                            }
                        }
                    }
                }
            }
            PhoneLevel::MusicTracks { artist, album } => {
                if let Some(alb) = self
                    .music_lib
                    .as_ref()
                    .and_then(|m| m.artists.iter().find(|a| &a.artist == artist))
                    .and_then(|a| a.albums.iter().find(|al| &al.album == album))
                {
                    for idx in indices {
                        if let Some(t) = alb.tracks.get(idx) {
                            let fname = clean_track_filename(t.track_number, &t.title, &t.location);
                            out.push(DownloadEntry::AfcFile {
                                afc_path: t.location.clone(),
                                rel_dest: PathBuf::from(safe_fs_name(&t.artist))
                                    .join(safe_fs_name(&t.album))
                                    .join(fname),
                            });
                        }
                    }
                }
            }
            PhoneLevel::GroupedCollections { .. } => {
                if let Some(lib) = &self.grouped_lib {
                    for idx in indices {
                        if let Some(grp) = lib.groups.get(idx) {
                            let folder = if grp.artist.is_empty() {
                                safe_fs_name(&grp.album)
                            } else {
                                format!("{} - {}", safe_fs_name(&grp.artist), safe_fs_name(&grp.album))
                            };
                            for t in &grp.items {
                                let fname = clean_track_filename(t.track_number, &t.title, &t.location);
                                out.push(DownloadEntry::AfcFile {
                                    afc_path: t.location.clone(),
                                    rel_dest: PathBuf::from(&folder).join(fname),
                                });
                            }
                        }
                    }
                }
            }
            PhoneLevel::GroupedItems { album, .. } => {
                if let Some(grp) = self
                    .grouped_lib
                    .as_ref()
                    .and_then(|g| g.groups.iter().find(|c| &c.album == album))
                {
                    let folder = if grp.artist.is_empty() {
                        safe_fs_name(&grp.album)
                    } else {
                        format!("{} - {}", safe_fs_name(&grp.artist), safe_fs_name(&grp.album))
                    };
                    for idx in indices {
                        if let Some(t) = grp.items.get(idx) {
                            let fname = clean_track_filename(t.track_number, &t.title, &t.location);
                            out.push(DownloadEntry::AfcFile {
                                afc_path: t.location.clone(),
                                rel_dest: PathBuf::from(&folder).join(fname),
                            });
                        }
                    }
                }
            }
            PhoneLevel::CameraAlbums => {
                if let Some(gal) = &self.camera_gallery {
                    for idx in indices {
                        if let Some(alb) = gal.albums.get(idx) {
                            let folder = safe_fs_name(&alb.name);
                            for it in &alb.items {
                                let fname = clean_download_filename(&it.filename, &it.afc_path);
                                out.push(DownloadEntry::AfcFile {
                                    afc_path: it.afc_path.clone(),
                                    rel_dest: PathBuf::from(&folder).join(fname),
                                });
                            }
                        }
                    }
                }
            }
            PhoneLevel::CameraAlbumItems { album_id, .. } => {
                if let Some(alb) = self
                    .camera_gallery
                    .as_ref()
                    .and_then(|g| g.albums.iter().find(|a| &a.id == album_id))
                {
                    let folder = safe_fs_name(&alb.name);
                    for idx in indices {
                        if let Some(it) = alb.items.get(idx) {
                            let fname = clean_download_filename(&it.filename, &it.afc_path);
                            out.push(DownloadEntry::AfcFile {
                                afc_path: it.afc_path.clone(),
                                rel_dest: PathBuf::from(&folder).join(fname),
                            });
                        }
                    }
                }
            }
            PhoneLevel::AppDocsFiles { bundle_id, .. } => {
                for idx in indices {
                    if let Some(it) = self.phone_items.get(idx) {
                        let remote = it.afc_path.as_deref().unwrap_or(&it.id).to_string();
                        if it.subtitle == "Mappa" {
                            out.push(DownloadEntry::AppDocDir {
                                bundle_id: bundle_id.clone(),
                                remote_dir: remote,
                                rel_dest_prefix: PathBuf::from(safe_fs_name(&it.title)),
                            });
                        } else {
                            out.push(DownloadEntry::AppDocFile {
                                bundle_id: bundle_id.clone(),
                                remote_path: remote,
                                rel_dest: PathBuf::from(safe_fs_name(&it.title)),
                            });
                        }
                    }
                }
            }
            PhoneLevel::CategoryItems { kind } => {
                for idx in indices {
                    if let Some(it) = self.phone_items.get(idx) {
                        if *kind == MediaKind::Book {
                            let ext = it
                                .afc_path
                                .as_deref()
                                .and_then(|p| Path::new(p).extension())
                                .and_then(|e| e.to_str())
                                .unwrap_or("epub");
                            let base = safe_fs_name(&it.title);
                            let fname = if base
                                .to_ascii_lowercase()
                                .ends_with(&format!(".{}", ext.to_ascii_lowercase()))
                            {
                                base
                            } else {
                                format!("{base}.{ext}")
                            };
                            out.push(DownloadEntry::BookItem {
                                id: it.id.clone(),
                                rel_dest: PathBuf::from(fname),
                            });
                        } else if *kind == MediaKind::SyncedPhoto {
                            let safe = safe_fs_name(&it.title);
                            let fname = if Path::new(&safe).extension().is_some() {
                                safe
                            } else {
                                format!("{safe}.jpg")
                            };
                            out.push(DownloadEntry::SyncedPhotoItem {
                                uuid: it.id.clone(),
                                rel_dest: PathBuf::from(fname),
                            });
                        } else if let Some(afc) = &it.afc_path {
                            let fname = clean_download_filename(&it.title, afc);
                            out.push(DownloadEntry::AfcFile {
                                afc_path: afc.clone(),
                                rel_dest: PathBuf::from(fname),
                            });
                        }
                    }
                }
            }
            PhoneLevel::Categories | PhoneLevel::AppDocsApps | PhoneLevel::Playlists | PhoneLevel::PlaylistTracks { .. } => {}
        }
        out
    }

    pub fn handle_async(
        &mut self,
        msg: MediaAsyncMsg,
        udid: Option<String>,
        tx: mpsc::UnboundedSender<MediaAsyncMsg>,
    ) -> Option<String> {
        self.busy_msg = None;
        match msg {
            MediaAsyncMsg::SmartPlanReady(Ok(plan)) => {
                let n = plan.groups.len();
                self.modal = MediaModal::SmartSend {
                    plan,
                    group_idx: 0,
                    selected_options: vec![0; n],
                    album_input: String::new(),
                    artist_input: String::new(),
                    editing_field: None,
                };
                Some(format!("Smart Send: {n} extension groups"))
            }
            MediaAsyncMsg::SmartPlanReady(Err(e)) => Some(format!("SmartPlan hiba: {e}")),
            MediaAsyncMsg::SmartSendProgress { done, total, phase } => {
                crate::log::progress(crate::log::ProgressUpdate::new(
                    "Média sync",
                    format!("{phase} {done}/{total}"),
                    done as u64,
                    Some(total as u64),
                ));
                None
            }
            MediaAsyncMsg::SmartSendDone(Ok(s)) => {
                self.modal = MediaModal::None;
                self.local_selected.clear();
                Some(s)
            }
            MediaAsyncMsg::SmartSendDone(Err(e)) => {
                self.modal = MediaModal::None;
                Some(format!("Send error: {e}"))
            }
            MediaAsyncMsg::MusicLoaded(Ok(lib)) => {
                let artists_cnt = lib.artists.len();
                let tracks_cnt = lib.matched_tracks;
                self.music_lib = Some(lib);
                self.phone_level = PhoneLevel::MusicArtists;
                self.phone_idx = 0;
                self.phone_selected.clear();
                self.phone_loaded_label = format!("Music — Artists ({artists_cnt})");
                Some(format!("Music loaded: {artists_cnt} artists, {tracks_cnt} tracks"))
            }
            MediaAsyncMsg::MusicLoaded(Err(e)) => Some(format!("Failed to load music: {e}")),
            MediaAsyncMsg::GroupedLoaded { kind, listing } => match listing {
                Ok(lib) => {
                    let grp_cnt = lib.group_count;
                    let cnt = lib.count;
                    self.grouped_lib = Some(lib);
                    self.phone_level = PhoneLevel::GroupedCollections { kind };
                    self.phone_idx = 0;
                    self.phone_selected.clear();
                    self.phone_loaded_label = match kind {
                        MediaKind::Audiobook => format!("Audiobooks ({grp_cnt})"),
                        MediaKind::Podcast => format!("Podcastok ({grp_cnt})"),
                        _ => format!("{kind:?} ({grp_cnt})"),
                    };
                    Some(format!("Loaded: {} ({cnt} items)", self.phone_loaded_label))
                }
                Err(e) => Some(format!("Load error: {e}")),
            },
            MediaAsyncMsg::CameraGalleryLoaded(res) => match res {
                Ok(gal) => {
                    let alb_cnt = gal.album_count;
                    let total = gal.total_items;
                    let src = gal.source.clone();
                    self.camera_gallery = Some(gal);
                    self.phone_level = PhoneLevel::CameraAlbums;
                    self.phone_idx = 0;
                    self.phone_selected.clear();
                    self.phone_loaded_label = format!("Camera Roll Albums ({alb_cnt})");
                    Some(format!(
                        "Loaded Camera Roll: {alb_cnt} albums, {total} items ({src})"
                    ))
                }
                Err(e) => Some(format!("Camera Roll load error: {e}")),
            },
            MediaAsyncMsg::PhoneLoaded {
                category_label,
                kind,
                app_bundle,
                app_dir,
                items,
            } => match items {
                Ok(list) => {
                    self.phone_items = list;
                    self.phone_idx = 0;
                    self.phone_selected.clear();
                    self.phone_loaded_label = category_label;
                    self.phone_level = if let Some(bid) = app_bundle {
                        PhoneLevel::AppDocsFiles {
                            bundle_id: bid,
                            dir: app_dir,
                        }
                    } else {
                        PhoneLevel::CategoryItems { kind }
                    };
                    Some(format!(
                        "Loaded: {} ({} items)",
                        self.phone_loaded_label,
                        self.phone_items.len()
                    ))
                }
                Err(e) => Some(format!("Telefon lista hiba: {e}")),
            },
            MediaAsyncMsg::AppDocsAppsLoaded(Ok(apps)) => {
                self.sharing_apps = apps;
                self.phone_level = PhoneLevel::AppDocsApps;
                self.phone_idx = 0;
                self.phone_selected.clear();
                self.phone_loaded_label = "App Documents (select an app)".into();
                Some(format!("{} file-sharing apps loaded", self.sharing_apps.len()))
            }
            MediaAsyncMsg::AppDocsAppsLoaded(Err(e)) => Some(format!("AppDocs hiba: {e}")),
            MediaAsyncMsg::PlaylistsLoaded(Ok(lists)) => {
                let cnt = lists.len();
                self.playlists = lists;
                self.phone_level = PhoneLevel::Playlists;
                self.phone_idx = 0;
                self.phone_selected.clear();
                self.phone_loaded_label = format!("Music Playlists ({cnt})");
                Some(format!("{cnt} playlists loaded"))
            }
            MediaAsyncMsg::PlaylistsLoaded(Err(e)) => Some(format!("Playlists error: {e}")),
            MediaAsyncMsg::QrServerStarted(Ok(server)) => {
                let url = server.url.clone();
                self.modal = MediaModal::QrImport { server };
                Some(format!("QR Camera Roll import ready: {url}"))
            }
            MediaAsyncMsg::QrServerStarted(Err(e)) => Some(format!("QR import error: {e}")),
            MediaAsyncMsg::TrashScanned(Ok(items)) => {
                self.app_trash_bytes.clear();
                let mut total = 0u64;
                for it in items {
                    total = total.saturating_add(it.trash_bytes);
                    self.app_trash_bytes.insert(it.bundle_id, it.trash_bytes);
                }
                Some(format!(
                    "App .Trash scan: {} ({} app(s))",
                    fmt_size(total),
                    self.app_trash_bytes.len()
                ))
            }
            MediaAsyncMsg::TrashScanned(Err(e)) => Some(format!("Trash scan error: {e}")),
            MediaAsyncMsg::ActionDone { msg, refresh_after } => {
                self.modal = MediaModal::None;
                self.phone_selected.clear();
                self.reload_local_dir();
                if refresh_after && self.pane == MediaViewPane::Phone {
                    match &self.phone_level {
                        PhoneLevel::MusicArtists
                        | PhoneLevel::MusicAlbums { .. }
                        | PhoneLevel::MusicTracks { .. } => {
                            spawn_phone_load(udid, 0, None, None, tx);
                        }
                        PhoneLevel::GroupedCollections { kind }
                        | PhoneLevel::GroupedItems { kind, .. } => {
                            let sidx = if *kind == MediaKind::Audiobook { 1 } else { 4 };
                            spawn_phone_load(udid, sidx, None, None, tx);
                        }
                        PhoneLevel::AppDocsFiles { bundle_id, dir } => {
                            spawn_phone_load(udid, 8, Some(bundle_id.clone()), dir.clone(), tx);
                        }
                        PhoneLevel::CategoryItems { .. } => {
                            spawn_phone_load(udid, self.phone_category_idx, None, None, tx);
                        }
                        PhoneLevel::Playlists | PhoneLevel::PlaylistTracks { .. } => {
                            spawn_phone_load(udid, 9, None, None, tx);
                        }
                        _ => {}
                    }
                }
                match msg {
                    Ok(s) => Some(s),
                    Err(e) => Some(format!("Action error: {e}")),
                }
            }
        }
    }
}

pub fn sidebar_idx_to_kind(idx: usize) -> MediaKind {
    match idx {
        0 => MediaKind::Music,
        1 => MediaKind::Audiobook,
        2 => MediaKind::Book,
        3 => MediaKind::Movie,
        4 => MediaKind::Podcast,
        5 => MediaKind::Ringtone,
        6 => MediaKind::SyncedPhoto,
        7 => MediaKind::CameraDcim,
        _ => MediaKind::AppDocuments,
    }
}

pub fn spawn_qr_import(files: Vec<PathBuf>, tx: mpsc::UnboundedSender<MediaAsyncMsg>) {
    tokio::spawn(async move {
        let res = start_qr_import_server(files, 8080)
            .await
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(MediaAsyncMsg::QrServerStarted(res));
    });
}

pub fn spawn_edit_metadata(
    udid: Option<String>,
    kind: MediaKind,
    item_id: String,
    title: String,
    artist: String,
    album: String,
    tx: mpsc::UnboundedSender<MediaAsyncMsg>,
) {
    tokio::spawn(async move {
        let patch = MediaEditPatch {
            title: Some(title).filter(|s| !s.trim().is_empty()),
            artist: Some(artist).filter(|s| !s.trim().is_empty()),
            album: Some(album).filter(|s| !s.trim().is_empty()),
            genre: None,
            year: None,
            track_number: None,
            cover_image: None,
        };
        let res = edit_media_item(udid.as_deref(), kind, &item_id, patch, "litunes")
            .await
            .map(|r| {
                format!(
                    "Updated {} item {} ({})",
                    r.category,
                    r.item_id,
                    r.updated_fields.join(", ")
                )
            })
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(MediaAsyncMsg::ActionDone {
            msg: res,
            refresh_after: true,
        });
    });
}

pub fn spawn_edit_artwork(
    udid: Option<String>,
    kind: MediaKind,
    item_id: String,
    cover_path: PathBuf,
    tx: mpsc::UnboundedSender<MediaAsyncMsg>,
) {
    tokio::spawn(async move {
        let patch = MediaEditPatch {
            title: None,
            artist: None,
            album: None,
            genre: None,
            year: None,
            track_number: None,
            cover_image: Some(cover_path),
        };
        let res = edit_media_item(udid.as_deref(), kind, &item_id, patch, "litunes")
            .await
            .map(|r| format!("Updated artwork for {} item {}", r.category, r.item_id))
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(MediaAsyncMsg::ActionDone {
            msg: res,
            refresh_after: true,
        });
    });
}

pub fn spawn_verify_media_category(
    udid: Option<String>,
    kind: MediaKind,
    tx: mpsc::UnboundedSender<MediaAsyncMsg>,
) {
    tokio::spawn(async move {
        let res = audit_media_category(udid.as_deref(), kind)
            .await
            .map(|rep| {
                if rep.all_ok {
                    format!(
                        "Verify {:?}: ALL OK ({} item(s) checked against MediaLibrary + AFC)",
                        kind,
                        rep.items.len()
                    )
                } else {
                    let bad = rep.items.iter().filter(|i| !i.ok).count();
                    format!(
                        "Verify {:?}: {bad}/{} item(s) mismatched or missing!",
                        kind,
                        rep.items.len()
                    )
                }
            })
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(MediaAsyncMsg::ActionDone {
            msg: res,
            refresh_after: false,
        });
    });
}

pub fn spawn_clear_media_category(
    udid: Option<String>,
    kind: MediaKind,
    tx: mpsc::UnboundedSender<MediaAsyncMsg>,
) {
    tokio::spawn(async move {
        let res = clear_media_category(udid.as_deref(), kind, true, "litunes")
            .await
            .map(|rep| format!("Cleared {} ({} item(s) removed)", rep.category, rep.removed_count))
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(MediaAsyncMsg::ActionDone {
            msg: res,
            refresh_after: true,
        });
    });
}

pub fn spawn_init_media_library(
    udid: Option<String>,
    tx: mpsc::UnboundedSender<MediaAsyncMsg>,
) {
    tokio::spawn(async move {
        let res = match plan_init(udid.as_deref(), "litunes").await {
            Ok(plan) => run_init(udid.as_deref(), &plan)
                .await
                .map(|rep| format!("Media library initialized ({:?})", rep))
                .map_err(|e| format!("{e:#}")),
            Err(e) => Err(format!("{e:#}")),
        };
        let _ = tx.send(MediaAsyncMsg::ActionDone {
            msg: res,
            refresh_after: true,
        });
    });
}

pub fn spawn_phone_load(
    udid: Option<String>,
    sidebar_idx: usize,
    app_bundle: Option<String>,
    app_dir: Option<String>,
    tx: mpsc::UnboundedSender<MediaAsyncMsg>,
) {
    if sidebar_idx == 9 {
        tokio::spawn(async move {
            let res = list_playlists(udid.as_deref())
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(MediaAsyncMsg::PlaylistsLoaded(res));
        });
        return;
    }
    let kind = sidebar_idx_to_kind(sidebar_idx);
    tokio::spawn(async move {
        if kind == MediaKind::Music {
            let res = list_music(udid.as_deref())
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(MediaAsyncMsg::MusicLoaded(res));
            return;
        }
        if kind == MediaKind::Audiobook {
            let res = list_audiobooks(udid.as_deref())
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(MediaAsyncMsg::GroupedLoaded { kind, listing: res });
            return;
        }
        if kind == MediaKind::Podcast {
            let res = list_podcasts(udid.as_deref())
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(MediaAsyncMsg::GroupedLoaded { kind, listing: res });
            return;
        }
        if kind == MediaKind::CameraDcim {
            let res = list_camera_gallery(udid.as_deref())
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(MediaAsyncMsg::CameraGalleryLoaded(res));
            return;
        }
        if kind == MediaKind::AppDocuments {
            if let Some(bid) = app_bundle {
                let res = browse_app_documents(udid.as_deref(), &bid, app_dir.as_deref())
                    .await
                    .map(|l| l.items)
                    .map_err(|e| format!("{e:#}"));
                let _ = tx.send(MediaAsyncMsg::PhoneLoaded {
                    category_label: match &app_dir {
                        Some(d) => format!("App: {bid} ({d})"),
                        None => format!("App: {bid}"),
                    },
                    kind: MediaKind::AppDocuments,
                    app_bundle: Some(bid),
                    app_dir,
                    items: res,
                });
            } else {
                let res = list_file_sharing_apps(udid.as_deref())
                    .await
                    .map_err(|e| format!("{e:#}"));
                let _ = tx.send(MediaAsyncMsg::AppDocsAppsLoaded(res));
            }
            return;
        }
        let label = format!("{kind:?}");
        let res = browse_phone_category(udid.as_deref(), kind)
            .await
            .map(|l| l.items)
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(MediaAsyncMsg::PhoneLoaded {
            category_label: label,
            kind,
            app_bundle: None,
            app_dir: None,
            items: res,
        });
    });
}

pub fn spawn_smart_plan(
    udid: Option<String>,
    files: Vec<PathBuf>,
    tx: mpsc::UnboundedSender<MediaAsyncMsg>,
) {
    tokio::spawn(async move {
        let res = plan_smart_send(udid.as_deref(), &files)
            .await
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(MediaAsyncMsg::SmartPlanReady(res));
    });
}

pub fn spawn_smart_send(
    udid: Option<String>,
    assignments: Vec<SmartSendAssignment>,
    tx: mpsc::UnboundedSender<MediaAsyncMsg>,
) {
    tokio::spawn(async move {
        let tx_prog = tx.clone();
        let res = execute_smart_send_with_progress(udid.as_deref(), &assignments, "litunes", move |p| {
            let _ = tx_prog.send(MediaAsyncMsg::SmartSendProgress {
                done: p.done,
                total: p.total,
                phase: p.phase,
            });
        })
        .await
        .map(|rep| format!("Smart Send complete: {} groups uploaded", rep.completed))
        .map_err(|e| format!("{e:#}"));
        let _ = tx.send(MediaAsyncMsg::SmartSendDone(res));
    });
}

fn safe_fs_name(s: &str) -> String {
    litunes_core::sanitize_filename(s, "Unknown")
}

fn clean_track_filename(track_num: u32, title: &str, afc_path: &str) -> String {
    let ext = Path::new(afc_path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("mp3");
    let safe_t = safe_fs_name(title);
    let base = if track_num > 0 {
        format!("{track_num:02} - {safe_t}")
    } else {
        safe_t
    };
    if base
        .to_ascii_lowercase()
        .ends_with(&format!(".{}", ext.to_ascii_lowercase()))
    {
        base
    } else {
        format!("{base}.{ext}")
    }
}

fn clean_download_filename(title: &str, afc_path: &str) -> String {
    let ext = Path::new(afc_path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("bin");
    let safe = safe_fs_name(title);
    if safe
        .to_ascii_lowercase()
        .ends_with(&format!(".{}", ext.to_ascii_lowercase()))
    {
        safe
    } else {
        format!("{safe}.{ext}")
    }
}

async fn download_entries_to_dir(
    udid: Option<&str>,
    entries: Vec<DownloadEntry>,
    dest_root: &Path,
    skip_existing: bool,
    prefer_afc_mount: bool,
) -> anyhow::Result<(Vec<PathBuf>, u64, usize, usize)> {
    let mut downloaded = Vec::new();
    let mut total_bytes = 0u64;
    let mut cached_count = 0usize;
    let mut direct_mount_count = 0usize;
    let afc_mount_root = std::env::temp_dir().join("iphone-afc");
    let afc_mounted = prefer_afc_mount && afc_mount_root.join("DCIM").is_dir();
    let try_mounted = |afc_path: &str| -> Option<(PathBuf, u64)> {
        if !afc_mounted {
            return None;
        }
        let rel = afc_path.trim_start_matches('/');
        let mounted = afc_mount_root.join(rel);
        std::fs::metadata(&mounted)
            .ok()
            .filter(|m| m.is_file() && m.len() > 0)
            .map(|m| (mounted, m.len()))
    };
    let is_cached = |dst: &Path| -> Option<u64> {
        if !skip_existing {
            return None;
        }
        std::fs::metadata(dst)
            .ok()
            .filter(|m| m.is_file() && m.len() > 0)
            .map(|m| m.len())
    };
    for entry in entries {
        match entry {
            DownloadEntry::AfcFile { afc_path, rel_dest } => {
                if let Some((mounted, len)) = try_mounted(&afc_path) {
                    total_bytes += len;
                    direct_mount_count += 1;
                    downloaded.push(mounted);
                    continue;
                }
                let dst = dest_root.join(rel_dest);
                if let Some(len) = is_cached(&dst) {
                    total_bytes += len;
                    cached_count += 1;
                } else {
                    let b = pull_afc_file(udid, &afc_path, &dst).await?;
                    total_bytes += b as u64;
                }
                downloaded.push(dst);
            }
            DownloadEntry::BookItem { id, rel_dest } => {
                let dst = dest_root.join(rel_dest);
                if let Some(len) = is_cached(&dst) {
                    total_bytes += len;
                    cached_count += 1;
                } else {
                    let (_dev, provider) = litunes_core::connect_provider(udid).await?;
                    let (_e, b) = litunes_media::books::pull_book(&*provider, &id, &dst).await?;
                    total_bytes += b as u64;
                }
                downloaded.push(dst);
            }
            DownloadEntry::SyncedPhotoItem { uuid, rel_dest } => {
                let dst = dest_root.join(rel_dest);
                if let Some(len) = is_cached(&dst) {
                    total_bytes += len;
                    cached_count += 1;
                } else {
                    let (_dev, provider) = litunes_core::connect_provider(udid).await?;
                    let (_remote, b) =
                        litunes_media::photos_sync::pull_photo(&*provider, &uuid, &dst).await?;
                    total_bytes += b as u64;
                }
                downloaded.push(dst);
            }
            DownloadEntry::AppDocFile {
                bundle_id,
                remote_path,
                rel_dest,
            } => {
                let dst = dest_root.join(rel_dest);
                if let Some(len) = is_cached(&dst) {
                    total_bytes += len;
                    cached_count += 1;
                } else {
                    let rep = pull_app_document(udid, &bundle_id, &remote_path, &dst).await?;
                    total_bytes += rep.bytes as u64;
                }
                downloaded.push(dst);
            }
            DownloadEntry::AppDocDir {
                bundle_id,
                remote_dir,
                rel_dest_prefix,
            } => {
                let mut stack = vec![(remote_dir, rel_dest_prefix)];
                while let Some((cur_dir, cur_rel)) = stack.pop() {
                    let ls = list_app_documents(udid, &bundle_id, Some(&cur_dir)).await?;
                    for child in ls.entries {
                        let next_rel = cur_rel.join(safe_fs_name(&child.name));
                        if child.is_dir {
                            stack.push((child.path, next_rel));
                        } else {
                            let dst = dest_root.join(&next_rel);
                            if let Some(len) = is_cached(&dst) {
                                total_bytes += len;
                                cached_count += 1;
                            } else {
                                let rep =
                                    pull_app_document(udid, &bundle_id, &child.path, &dst).await?;
                                total_bytes += rep.bytes as u64;
                            }
                            downloaded.push(dst);
                        }
                    }
                }
            }
        }
    }
    Ok((downloaded, total_bytes, cached_count, direct_mount_count))
}

pub fn spawn_batch_download(
    udid: Option<String>,
    entries: Vec<DownloadEntry>,
    dest_root: PathBuf,
    tx: mpsc::UnboundedSender<MediaAsyncMsg>,
) {
    tokio::spawn(async move {
        let res = download_entries_to_dir(udid.as_deref(), entries, &dest_root, false, false)
            .await
            .map(|(files, total_bytes, _, _)| {
                format!(
                    "Downloaded {} files ({}) -> {}",
                    files.len(),
                    fmt_size(total_bytes),
                    dest_root.display()
                )
            });
        let _ = tx.send(MediaAsyncMsg::ActionDone {
            msg: res.map_err(|e| format!("{e:#}")),
            refresh_after: false,
        });
    });
}

fn is_av_file(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    matches!(
        ext.as_str(),
        "mp3" | "m4a" | "m4b" | "m4r" | "flac" | "wav" | "ogg" | "opus" | "aac" | "mp4" | "mov" | "mkv" | "m4v" | "avi" | "webm"
    )
}

/// Open one or more selected iPhone items directly on the PC using the user's default apps:
/// - If `/tmp/iphone-afc` is mounted via `ifuse` (USB), opens AFC media files directly from the
///   mount without copying them to disk.
/// - Otherwise (Wi-Fi, unmounted USB, EPUB books that must be repacked, or App Documents),
///   caches files under the RAM-first session directory (`litunes_core::openroot::session_open_dir()`,
///   deleted on exit).
/// - Multiple audio/video files: writes `playlist.m3u` inside the session directory and opens it via `xdg-open`
///   so players like Audacious/VLC queue every selected track.
/// - Multiple images/documents: passes all paths in one `gio open` call (fallback: per-file `xdg-open`).
pub fn spawn_open_on_pc(
    udid: Option<String>,
    entries: Vec<DownloadEntry>,
    tx: mpsc::UnboundedSender<MediaAsyncMsg>,
) {
    tokio::spawn(async move {
        let res: anyhow::Result<String> = async {
            let dest_root = litunes_core::openroot::session_open_dir();
            fs::create_dir_all(&dest_root)?;
            let (files, total_bytes, cached, direct) =
                download_entries_to_dir(udid.as_deref(), entries, &dest_root, true, true).await?;
            if files.is_empty() {
                anyhow::bail!("No files available to open");
            }
            let mut notes = Vec::new();
            if direct > 0 {
                notes.push(format!("{direct} direct via /tmp/iphone-afc"));
            }
            if cached > 0 {
                notes.push(format!("{cached} cached"));
            }
            let note_str = if notes.is_empty() {
                String::new()
            } else {
                format!(", {}", notes.join(", "))
            };
            if files.len() > 1 && files.iter().all(|p| is_av_file(p)) {
                let playlist_path = dest_root.join("playlist.m3u");
                let mut m3u = String::from("#EXTM3U\n");
                for f in &files {
                    m3u.push_str(&f.display().to_string());
                    m3u.push('\n');
                }
                fs::write(&playlist_path, m3u)?;
                std::process::Command::new("xdg-open")
                    .arg(&playlist_path)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .map_err(|e| {
                        anyhow::anyhow!("launching xdg-open for {}: {e}", playlist_path.display())
                    })?;
                return Ok(format!(
                    "Opened {} track(s) ({}{note_str}) as playlist via xdg-open",
                    files.len(),
                    fmt_size(total_bytes)
                ));
            }
            if files.len() > 1
                && std::process::Command::new("gio")
                    .arg("open")
                    .args(&files)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .is_ok()
            {
                return Ok(format!(
                    "Opened {} file(s) ({}{note_str}) via gio open",
                    files.len(),
                    fmt_size(total_bytes)
                ));
            }
            for f in &files {
                std::process::Command::new("xdg-open")
                    .arg(f)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .map_err(|e| anyhow::anyhow!("launching xdg-open for {}: {e}", f.display()))?;
            }
            Ok(format!(
                "Opened {} file(s) ({}{note_str}) via xdg-open",
                files.len(),
                fmt_size(total_bytes)
            ))
        }
        .await;
        let _ = tx.send(MediaAsyncMsg::ActionDone {
            msg: res.map_err(|e| format!("{e:#}")),
            refresh_after: false,
        });
    });
}

pub fn spawn_delete_items(
    udid: Option<String>,
    items: Vec<PhoneBrowseItem>,
    kind: MediaKind,
    app_bundle: Option<String>,
    tx: mpsc::UnboundedSender<MediaAsyncMsg>,
) {
    tokio::spawn(async move {
        let res: anyhow::Result<String> = async {
            if items.is_empty() {
                return Ok("Nothing to delete".to_string());
            }
            if let Some(bid) = app_bundle {
                let mut deleted = 0usize;
                for item in &items {
                    let remote = item.afc_path.as_deref().unwrap_or(&item.id);
                    remove_app_document(udid.as_deref(), &bid, remote).await?;
                    deleted += 1;
                }
                if deleted == 1 {
                    let remote = items[0].afc_path.as_deref().unwrap_or(&items[0].id);
                    Ok(format!("Deleted from app: {remote}"))
                } else {
                    Ok(format!("Deleted {deleted} file(s) from app"))
                }
            } else {
                match kind {
                    MediaKind::Book => {
                        let (_dev, provider) = litunes_core::connect_provider(udid.as_deref()).await?;
                        let trace = std::env::temp_dir().join("litunes_tui_rm_book");
                        let ids: Vec<String> = items.iter().map(|it| it.id.clone()).collect();
                        litunes_media::books::remove_books(&*provider, &ids, "litunes", &trace).await?;
                        if items.len() == 1 {
                            Ok(format!("Book deleted: {}", items[0].title))
                        } else {
                            Ok(format!("{} books deleted", items.len()))
                        }
                    }
                    MediaKind::SyncedPhoto => {
                        let (_dev, provider) = litunes_core::connect_provider(udid.as_deref()).await?;
                        let trace = std::env::temp_dir().join("litunes_tui_rm_photo");
                        let ids: Vec<String> = items.iter().map(|it| it.id.clone()).collect();
                        litunes_media::photos_sync::remove_photos(&*provider, &ids, "litunes", &trace).await?;
                        if items.len() == 1 {
                            Ok(format!("Photo deleted: {}", items[0].title))
                        } else {
                            Ok(format!("{} photos deleted", items.len()))
                        }
                    }
                    MediaKind::CameraDcim => {
                        anyhow::bail!(
                            "Camera Roll (/DCIM) is read-only on the Media tab — delete photos on the iPhone or in 4. iCloud -> iCloud Photos."
                        );
                    }
                    MediaKind::Music
                    | MediaKind::Audiobook
                    | MediaKind::Movie
                    | MediaKind::Podcast
                    | MediaKind::Ringtone => {
                        let mut pids = Vec::with_capacity(items.len());
                        for item in &items {
                            pids.push(item.id.parse::<i64>()?);
                        }
                        remove_media_items(udid.as_deref(), kind, &pids, "litunes").await?;
                        if items.len() == 1 {
                            Ok(format!("Deleted: {}", items[0].title))
                        } else {
                            Ok(format!("Deleted {} items", items.len()))
                        }
                    }
                    MediaKind::AppDocuments => unreachable!(),
                }
            }
        }
        .await;
        let _ = tx.send(MediaAsyncMsg::ActionDone {
            msg: res.map_err(|e| format!("{e:#}")),
            refresh_after: true,
        });
    });
}

fn xdg_documents_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("XDG_DOCUMENTS_DIR") {
        let pb = PathBuf::from(p);
        if !pb.as_os_str().is_empty() {
            return pb;
        }
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let cfg = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"))
        .join("user-dirs.dirs");
    if let Ok(raw) = fs::read_to_string(&cfg) {
        for line in raw.lines() {
            let trimmed = line.trim();
            if let Some(val) = trimmed.strip_prefix("XDG_DOCUMENTS_DIR=") {
                let unquoted = val.trim().trim_matches('"');
                if let Some(rel) = unquoted.strip_prefix("$HOME/") {
                    return home.join(rel);
                }
                if !unquoted.is_empty() {
                    return PathBuf::from(unquoted);
                }
            }
        }
    }
    let hu = home.join("Dokumentumok");
    if hu.is_dir() {
        return hu;
    }
    home.join("Documents")
}

fn fmt_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

pub fn render_media_pane(f: &mut Frame, area: Rect, state: &MediaManagerState) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(6), Constraint::Length(3)])
        .split(area);

    let local_badge = if state.pane == MediaViewPane::Local {
        Span::styled(
            " [ LOCAL PC ] ",
            Style::default().fg(Color::Black).bg(Color::Cyan).add_modifier(Modifier::BOLD),
        )
    } else {
        Span::styled("  Local PC  ", Style::default().fg(Color::DarkGray))
    };
    let phone_badge = if state.pane == MediaViewPane::Phone {
        Span::styled(
            " [ IPHONE BROWSER ] ",
            Style::default().fg(Color::Black).bg(Color::Green).add_modifier(Modifier::BOLD),
        )
    } else {
        Span::styled("  iPhone Browser  ", Style::default().fg(Color::DarkGray))
    };

    let sub_info = match state.pane {
        MediaViewPane::Local => format!(
            "  Folder: {}  |  Selected: {} items",
            state.local_dir.display(),
            state.local_selected.len()
        ),
        MediaViewPane::Phone => format!(
            "  {}  |  Selected: {}  |  Download target: {}",
            state.phone_loaded_label,
            state.phone_selected.len(),
            state.download_dest_dir().display()
        ),
    };

    let header = Paragraph::new(Line::from(vec![
        local_badge,
        Span::raw(" "),
        phone_badge,
        Span::styled(sub_info, Style::default().fg(Color::Gray)),
    ]))
    .block(
        Block::default()
            .borders(Borders::ALL)
            .title(" 1. Single-Pane Media Manager (v: Switch View) "),
    );
    f.render_widget(header, chunks[0]);

    match state.pane {
        MediaViewPane::Local => {
            let items: Vec<ListItem> = state
                .local_entries
                .iter()
                .map(|e| {
                    let mark = if e.name == ".." {
                        "    📁 ".to_string()
                    } else if e.is_dir {
                        if state.local_selected.contains(&e.path) {
                            "[✓] 📁 ".to_string()
                        } else {
                            "[ ] 📁 ".to_string()
                        }
                    } else if state.local_selected.contains(&e.path) {
                        "[✓] ".to_string()
                    } else {
                        "[ ] ".to_string()
                    };
                    let size_s = if e.is_dir {
                        "<DIR>".to_string()
                    } else {
                        fmt_size(e.size_bytes)
                    };
                    ListItem::new(format!("{mark}{:<56} {:>10}", e.name, size_s))
                })
                .collect();
            let mut ls = ListState::default();
            if !items.is_empty() {
                ls.select(Some(state.local_idx.min(items.len() - 1)));
            }
            let list = List::new(items)
                .block(Block::default().borders(Borders::ALL).title(" Local Files "))
                .highlight_style(
                    Style::default()
                        .fg(Color::Black)
                        .bg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                );
            f.render_stateful_widget(list, chunks[1], &mut ls);
        }
        MediaViewPane::Phone => {
            let sel = &state.phone_selected;
            let (title, items): (String, Vec<ListItem>) = match &state.phone_level {
                PhoneLevel::Categories => {
                    let list: Vec<ListItem> = Section::Media
                        .sidebar_items()
                        .iter()
                        .map(|it| ListItem::new(format!("📂 {}  ({})", it.label, it.id)))
                        .collect();
                    (" iPhone Categories (Enter: open) ".to_string(), list)
                }
                PhoneLevel::MusicArtists => {
                    let list: Vec<ListItem> = state
                        .music_lib
                        .as_ref()
                        .map(|m| {
                            m.artists
                                .iter()
                                .enumerate()
                                .map(|(i, a)| {
                                    let mark = if sel.contains(&i) { "[✓]" } else { "   " };
                                    ListItem::new(format!(
                                        "{mark} 📁 {}  ({} albums, {} tracks)",
                                        a.artist,
                                        a.albums.len(),
                                        a.track_count
                                    ))
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    (
                        " Music — Artists (Enter: albums | Space: select | d: download artist | Backspace: Categories) ".to_string(),
                        list,
                    )
                }
                PhoneLevel::MusicAlbums { artist } => {
                    let list: Vec<ListItem> = state
                        .music_lib
                        .as_ref()
                        .and_then(|m| m.artists.iter().find(|a| &a.artist == artist))
                        .map(|a| {
                            a.albums
                                .iter()
                                .enumerate()
                                .map(|(i, al)| {
                                    let mark = if sel.contains(&i) { "[✓]" } else { "   " };
                                    ListItem::new(format!(
                                        "{mark} 📁 {}  ({} tracks)",
                                        al.album,
                                        al.tracks.len()
                                    ))
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    (
                        format!(" Music / {artist} — Albums (Enter: tracks | Space: select | d: download album | Backspace: Artists) "),
                        list,
                    )
                }
                PhoneLevel::MusicTracks { artist, album } => {
                    let list: Vec<ListItem> = state
                        .music_lib
                        .as_ref()
                        .and_then(|m| m.artists.iter().find(|a| &a.artist == artist))
                        .and_then(|a| a.albums.iter().find(|al| &al.album == album))
                        .map(|al| {
                            al.tracks
                                .iter()
                                .enumerate()
                                .map(|(i, t)| {
                                    let mark = if sel.contains(&i) { "[✓]" } else { "[ ]" };
                                    ListItem::new(format!(
                                        "{mark} [Tag+Art] {:>2}. {:<44} {:>9}",
                                        t.track_number,
                                        t.title,
                                        fmt_size(t.file_size)
                                    ))
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    (
                        format!(" Music / {artist} / {album} (Space: select | Backspace: Albums) "),
                        list,
                    )
                }
                PhoneLevel::GroupedCollections { kind } => {
                    let list: Vec<ListItem> = state
                        .grouped_lib
                        .as_ref()
                        .map(|g| {
                            g.groups
                                .iter()
                                .enumerate()
                                .map(|(i, c)| {
                                    let mark = if sel.contains(&i) { "[✓]" } else { "   " };
                                    let lbl = if c.artist.is_empty() {
                                        c.album.clone()
                                    } else {
                                        format!("{} — {}", c.artist, c.album)
                                    };
                                    ListItem::new(format!(
                                        "{mark} 📁 {lbl}  ({} items, {})",
                                        c.item_count,
                                        fmt_size(c.total_size)
                                    ))
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    (
                        format!(" {kind:?} — Groups (Enter: items | Space: select | d: download folder | Backspace: Categories) "),
                        list,
                    )
                }
                PhoneLevel::GroupedItems { album, .. } => {
                    let list: Vec<ListItem> = state
                        .grouped_lib
                        .as_ref()
                        .and_then(|g| g.groups.iter().find(|c| &c.album == album))
                        .map(|c| {
                            c.items
                                .iter()
                                .enumerate()
                                .map(|(i, t)| {
                                    let mark = if sel.contains(&i) { "[✓]" } else { "[ ]" };
                                    ListItem::new(format!(
                                        "{mark} [Tag+Art] {:>2}. {:<44} {:>9}",
                                        t.track_number,
                                        t.title,
                                        fmt_size(t.file_size)
                                    ))
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    (
                        format!(" {album} — Items (Space: select | Backspace: Groups) "),
                        list,
                    )
                }
                PhoneLevel::CameraAlbums => {
                    let list: Vec<ListItem> = state
                        .camera_gallery
                        .as_ref()
                        .map(|gal| {
                            gal.albums
                                .iter()
                                .enumerate()
                                .map(|(i, a)| {
                                    let mark = if sel.contains(&i) { "[✓]" } else { "   " };
                                    let icon = match a.id.as_str() {
                                        "recents" => "📷",
                                        "favorites" => "⭐",
                                        "videos" => "🎬",
                                        "hidden" => "🔒",
                                        "recently_deleted" => "🗑",
                                        _ => "📁",
                                    };
                                    ListItem::new(format!(
                                        "{mark} {icon} {:<30} ({} items)",
                                        a.name, a.count
                                    ))
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    (
                        " Camera Roll Albums [Read-only] (Enter: open | Space: select | d: download album | Backspace: Categories) "
                            .to_string(),
                        list,
                    )
                }
                PhoneLevel::CameraAlbumItems {
                    album_id,
                    album_name,
                } => {
                    let list: Vec<ListItem> = state
                        .camera_gallery
                        .as_ref()
                        .and_then(|gal| gal.albums.iter().find(|a| &a.id == album_id))
                        .map(|alb| {
                            alb.items
                                .iter()
                                .enumerate()
                                .map(|(i, it)| {
                                    let mark = if sel.contains(&i) { "[✓]" } else { "[ ]" };
                                    let badge = if it.is_favorite && it.media_type == "video" {
                                        "[★ VID]"
                                    } else if it.is_favorite {
                                        "[★ IMG]"
                                    } else if it.media_type == "video" {
                                        "[VID]"
                                    } else {
                                        "[IMG]"
                                    };
                                    let when = it
                                        .created_at
                                        .as_deref()
                                        .unwrap_or(&it.directory);
                                    let sz = it.size_bytes.map(fmt_size).unwrap_or_default();
                                    ListItem::new(format!(
                                        "{mark} {:<9} {:<32} | {:<18} {:>9}",
                                        badge, it.filename, when, sz
                                    ))
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    (
                        format!(
                            " Camera Roll / {album_name} [Read-only: Open/Download] (Space: select | Backspace: Albums) "
                        ),
                        list,
                    )
                }
                PhoneLevel::AppDocsApps => {
                    let list: Vec<ListItem> = state
                        .sharing_apps
                        .iter()
                        .map(|a| {
                            let trash = state
                                .app_trash_bytes
                                .get(&a.bundle_id)
                                .map(|&b| format!("  [Trash: {}]", fmt_size(b)))
                                .unwrap_or_default();
                            ListItem::new(format!("📂 {}  ({}){trash}", a.name, a.bundle_id))
                        })
                        .collect();
                    (
                        " App Documents Apps (Enter: open | t: Trash size | T: Empty all Trash | Backspace: Back) "
                            .to_string(),
                        list,
                    )
                }
                PhoneLevel::Playlists => {
                    let list: Vec<ListItem> = state
                        .playlists
                        .iter()
                        .map(|p| {
                            let tag = if p.sync_id != 0 { "PC" } else { "iOS" };
                            ListItem::new(format!(
                                "🎵 {}  ({} tracks)  [{}]",
                                p.name, p.track_count, tag
                            ))
                        })
                        .collect();
                    (
                        " Music Playlists (Enter: tracks | n: New | e: Rename | x/Del: Delete | Backspace: Back) "
                            .to_string(),
                        list,
                    )
                }
                PhoneLevel::PlaylistTracks { sync_id, name } => {
                    let list: Vec<ListItem> = state
                        .playlists
                        .iter()
                        .find(|p| p.sync_id == *sync_id)
                        .map(|p| {
                            p.tracks
                                .iter()
                                .enumerate()
                                .map(|(idx, t)| {
                                    ListItem::new(format!(
                                        "{:>2}. {} — {} ({})",
                                        idx + 1,
                                        t.title,
                                        t.artist,
                                        t.album
                                    ))
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    (
                        format!(" Playlist: {name} (x/Del: remove track | Backspace: Playlists) "),
                        list,
                    )
                }
                PhoneLevel::AppDocsFiles { .. } | PhoneLevel::CategoryItems { .. } => {
                    let list: Vec<ListItem> = state
                        .phone_items
                        .iter()
                        .enumerate()
                        .map(|(i, it)| {
                            let mark = if sel.contains(&i) { "[✓]" } else { "[ ]" };
                            let edit_tag = if it.capabilities.can_edit_artwork {
                                "[Tag+Art]"
                            } else if it.capabilities.can_edit_metadata {
                                "[Tag]"
                            } else if it.subtitle == "Mappa" {
                                "📁"
                            } else if it.capabilities.can_remove {
                                "[Pull/Del]"
                            } else {
                                "[Read-only]"
                            };
                            let sz = it.size_bytes.map(fmt_size).unwrap_or_default();
                            ListItem::new(format!(
                                "{mark} {:<12} {:<36} | {:<24} {:>9}",
                                edit_tag, it.title, it.subtitle, sz
                            ))
                        })
                        .collect();
                    let list_title = if matches!(
                        state.phone_level,
                        PhoneLevel::CategoryItems {
                            kind: MediaKind::CameraDcim
                        }
                    ) {
                        format!(
                            " {} [Read-only: Open/Download — delete on iPhone or 4. iCloud -> Photos] (Space: select | Backspace: Back) ",
                            state.phone_loaded_label
                        )
                    } else {
                        format!(
                            " {} (Space: select | Backspace: Back) ",
                            state.phone_loaded_label
                        )
                    };
                    (list_title, list)
                }
            };

            let mut ls = ListState::default();
            if !items.is_empty() {
                ls.select(Some(state.phone_idx.min(items.len() - 1)));
            }
            let list = List::new(items)
                .block(Block::default().borders(Borders::ALL).title(title))
                .highlight_style(
                    Style::default()
                        .fg(Color::Black)
                        .bg(Color::Green)
                        .add_modifier(Modifier::BOLD),
                );
            f.render_stateful_widget(list, chunks[1], &mut ls);
        }
    }

    let bar_text = if let Some(busy) = &state.busy_msg {
        vec![Span::styled(
            format!(" ⏳ {busy} "),
            Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
        )]
    } else {
        match state.pane {
            MediaViewPane::Local => vec![
                Span::styled(" Space/a", Style::default().fg(Color::Cyan)),
                Span::raw(": Select  "),
                Span::styled("Enter/Bksp", Style::default().fg(Color::Cyan)),
                Span::raw(": Folder  "),
                Span::styled("s", Style::default().fg(Color::Green).add_modifier(Modifier::BOLD)),
                Span::raw(": Smart Send  "),
                Span::styled("v", Style::default().fg(Color::Yellow)),
                Span::raw(": iPhone View"),
            ],
            MediaViewPane::Phone => {
                let camera_ro = matches!(
                    state.phone_level,
                    PhoneLevel::CameraAlbums
                        | PhoneLevel::CameraAlbumItems { .. }
                        | PhoneLevel::CategoryItems {
                            kind: MediaKind::CameraDcim
                        }
                );
                let mut spans = vec![
                    Span::styled(" Space/a", Style::default().fg(Color::Cyan)),
                    Span::raw(": Select  "),
                    Span::styled("Enter/Bksp", Style::default().fg(Color::Cyan)),
                    Span::raw(": Open/Back  "),
                    Span::styled("d", Style::default().fg(Color::Green)),
                    Span::raw(": Download  "),
                    Span::styled("o", Style::default().fg(Color::Magenta)),
                    Span::raw(": Open PC  "),
                ];
                if camera_ro {
                    spans.push(Span::styled(
                        "Read-only (delete on iPhone or 4. iCloud -> Photos)  ",
                        Style::default().fg(Color::Yellow),
                    ));
                } else {
                    spans.push(Span::styled("x", Style::default().fg(Color::Red)));
                    spans.push(Span::raw(": Delete  "));
                }
                spans.push(Span::styled("v", Style::default().fg(Color::Yellow)));
                spans.push(Span::raw(": Local View"));
                spans
            }
        }
    };
    let bar = Paragraph::new(Line::from(bar_text))
        .block(Block::default().borders(Borders::ALL).title(" Actions "));
    f.render_widget(bar, chunks[2]);

    render_modal(f, area, state);
}

fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let v = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);
    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(v[1])[1]
}

fn render_modal(f: &mut Frame, area: Rect, state: &MediaManagerState) {
    match &state.modal {
        MediaModal::None => {}
        MediaModal::SmartSend {
            plan,
            group_idx,
            selected_options,
            album_input,
            artist_input,
            editing_field,
        } => {
            let popup = centered_rect(82, 82, area);
            f.render_widget(Clear, popup);
            let outer = Block::default()
                .borders(Borders::ALL)
                .style(Style::default().bg(Color::Black))
                .title(" Smart Send (←/→: Format Group | ↑/↓: Target | a/e: Album/Artist | Enter: Send | Esc: Cancel) ");
            let inner = outer.inner(popup);
            f.render_widget(outer, popup);

            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(3),
                    Constraint::Min(6),
                    Constraint::Length(5),
                    Constraint::Length(3),
                ])
                .split(inner);

            let tabs: Vec<Span> = plan
                .groups
                .iter()
                .enumerate()
                .map(|(i, g)| {
                    let lbl = format!(" .{} ({} db) ", g.extension, g.files.len());
                    if i == *group_idx {
                        Span::styled(
                            lbl,
                            Style::default().fg(Color::Black).bg(Color::Green).add_modifier(Modifier::BOLD),
                        )
                    } else {
                        Span::styled(lbl, Style::default().fg(Color::Gray))
                    }
                })
                .collect();
            f.render_widget(
                Paragraph::new(Line::from(tabs)).block(Block::default().borders(Borders::BOTTOM)),
                chunks[0],
            );

            if let Some(grp) = plan.groups.get(*group_idx) {
                let sel_idx = selected_options.get(*group_idx).copied().unwrap_or(0);
                let opts: Vec<ListItem> = grp
                    .options
                    .iter()
                    .map(|o| {
                        let tag = if o.target_type == "sync" {
                            "[Szinkron]"
                        } else {
                            "[AppDocs] "
                        };
                        let note = o.note.as_deref().unwrap_or("");
                        ListItem::new(format!("{tag} {:<42} {note}", o.label))
                    })
                    .collect();
                let mut ls = ListState::default();
                if !opts.is_empty() {
                    ls.select(Some(sel_idx.min(opts.len() - 1)));
                }
                let list = List::new(opts)
                    .block(
                        Block::default()
                            .borders(Borders::ALL)
                            .title(format!(" Select Target (.{} files) ", grp.extension)),
                    )
                    .highlight_style(
                        Style::default().fg(Color::Black).bg(Color::Cyan).add_modifier(Modifier::BOLD),
                    );
                f.render_stateful_widget(list, chunks[1], &mut ls);

                let mut warn_lines = Vec::new();
                for insp in grp.tag_inspections.iter().take(2) {
                    if !insp.tag_warnings.is_empty() {
                        warn_lines.push(Line::from(Span::styled(
                            format!(
                                "⚠ {}: {} — Inferred: {} / {}",
                                Path::new(&insp.path).file_name().and_then(|s| s.to_str()).unwrap_or(""),
                                insp.tag_warnings.join(", "),
                                insp.artist,
                                insp.title
                            ),
                            Style::default().fg(Color::Yellow),
                        )));
                    }
                }
                if warn_lines.is_empty() {
                    warn_lines.push(Line::from(Span::styled(
                        "✓ All selected files have valid metadata / format.",
                        Style::default().fg(Color::Green),
                    )));
                }
                f.render_widget(
                    Paragraph::new(warn_lines)
                        .wrap(Wrap { trim: true })
                        .block(Block::default().borders(Borders::ALL).title(" ID3 / Format Check ")),
                    chunks[2],
                );

                let album_style = if *editing_field == Some(0) {
                    Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(Color::White)
                };
                let artist_style = if *editing_field == Some(1) {
                    Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(Color::White)
                };
                f.render_widget(
                    Paragraph::new(Line::from(vec![
                        Span::raw("Album (a): "),
                        Span::styled(
                            if album_input.is_empty() { "<auto>" } else { album_input },
                            album_style,
                        ),
                        Span::raw("   |   Artist (e): "),
                        Span::styled(
                            if artist_input.is_empty() { "<auto>" } else { artist_input },
                            artist_style,
                        ),
                    ]))
                    .block(Block::default().borders(Borders::ALL)),
                    chunks[3],
                );
            }
        }
        MediaModal::ConfirmDelete { items, .. } => {
            let popup = centered_rect(58, 28, area);
            f.render_widget(Clear, popup);
            let body = if items.len() == 1 {
                format!(
                    "\nDelete this item from the iPhone?\n\n  {}\n\n[y / Enter]: Yes, delete   |   [n / Esc]: Cancel",
                    items[0].title
                )
            } else {
                let preview: Vec<String> = items
                    .iter()
                    .take(4)
                    .map(|it| format!("  • {}", it.title))
                    .collect();
                let extra = if items.len() > 4 {
                    format!("\n  … and {} more", items.len() - 4)
                } else {
                    String::new()
                };
                format!(
                    "\nDelete {} selected items from the iPhone?\n\n{}{}\n\n[y / Enter]: Yes, delete all   |   [n / Esc]: Cancel",
                    items.len(),
                    preview.join("\n"),
                    extra
                )
            };
            let p = Paragraph::new(body)
                .wrap(Wrap { trim: true })
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .style(Style::default().bg(Color::Black).fg(Color::Red))
                        .title(" Confirm Delete "),
                );
            f.render_widget(p, popup);
        }
        MediaModal::QrImport { server } => {
            let popup = centered_rect(70, 82, area);
            f.render_widget(Clear, popup);
            let outer = Block::default()
                .borders(Borders::ALL)
                .style(Style::default().bg(Color::Black).fg(Color::Cyan))
                .title(format!(
                    " Camera Roll QR Import ({} file(s)) — [Esc / Enter: Close] ",
                    server.file_count
                ));
            let inner = outer.inner(popup);
            f.render_widget(outer, popup);

            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Min(10), Constraint::Length(3)])
                .split(inner);

            let qr_lines: Vec<Line> = server
                .qr_lines
                .iter()
                .map(|l| Line::from(Span::styled(l.as_str(), Style::default().fg(Color::Black).bg(Color::White))))
                .collect();
            f.render_widget(
                Paragraph::new(qr_lines)
                    .alignment(ratatui::layout::Alignment::Center)
                    .style(Style::default().bg(Color::White)),
                chunks[0],
            );
            f.render_widget(
                Paragraph::new(format!(
                    "URL: {}\nScan with iPhone Camera -> Save to Photos (or Apple Shortcut /list.json)",
                    server.url
                ))
                .alignment(ratatui::layout::Alignment::Center)
                .style(Style::default().fg(Color::Green)),
                chunks[1],
            );
        }
        MediaModal::PlaylistEdit {
            sync_id,
            name,
            track_pids,
        } => {
            let popup = centered_rect(58, 28, area);
            f.render_widget(Clear, popup);
            let title = if sync_id.is_some() {
                " Edit Playlist Name "
            } else {
                " Create New Playlist "
            };
            let p = Paragraph::new(format!(
                "\nTracks in playlist: {}\n\nName: > {name}_\n\n[Enter: Save]   |   [Esc: Cancel]",
                track_pids.len()
            ))
            .wrap(Wrap { trim: false })
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .style(Style::default().bg(Color::Black).fg(Color::Cyan))
                    .title(title),
            );
            f.render_widget(p, popup);
        }
        MediaModal::EditMetadata {
            title,
            artist,
            album,
            field,
            ..
        } => {
            let popup = centered_rect(62, 34, area);
            f.render_widget(Clear, popup);
            let mk = |idx: u8, label: &str, val: &str| {
                let marker = if *field == idx { ">" } else { " " };
                let suffix = if *field == idx { "_" } else { "" };
                format!("{marker} {label:<8}: {val}{suffix}")
            };
            let body = format!(
                "\n{}\n{}\n{}\n\n[Tab / ↑↓: Field]  [Enter: Save]  [Esc: Cancel]",
                mk(0, "Title", title),
                mk(1, "Artist", artist),
                mk(2, "Album", album),
            );
            f.render_widget(
                Paragraph::new(body)
                    .wrap(Wrap { trim: false })
                    .block(
                        Block::default()
                            .borders(Borders::ALL)
                            .style(Style::default().bg(Color::Black).fg(Color::Cyan))
                            .title(" Edit Media Metadata (e) "),
                    ),
                popup,
            );
        }
        MediaModal::EditArtwork {
            item_title,
            path_input,
            ..
        } => {
            let popup = centered_rect(64, 28, area);
            f.render_widget(Clear, popup);
            let body = format!(
                "\nItem: {item_title}\nLocal image path (JPG/PNG/WebP):\n\n> {path_input}_\n\n[Enter: Apply Cover]  [Esc: Cancel]"
            );
            f.render_widget(
                Paragraph::new(body)
                    .wrap(Wrap { trim: false })
                    .block(
                        Block::default()
                            .borders(Borders::ALL)
                            .style(Style::default().bg(Color::Black).fg(Color::Magenta))
                            .title(" Replace Cover Artwork (c) "),
                    ),
                popup,
            );
        }
        MediaModal::ConfirmClearCategory { kind } => {
            let popup = centered_rect(58, 26, area);
            f.render_widget(Clear, popup);
            f.render_widget(
                Paragraph::new(format!(
                    "\nWARNING! Remove ALL items in category {:?} from the iPhone?\n\n[y / Enter]: Yes, clear all   |   [n / Esc]: Cancel",
                    kind
                ))
                .wrap(Wrap { trim: true })
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .style(Style::default().bg(Color::Black).fg(Color::Red))
                        .title(" Confirm Clear Category (C) "),
                ),
                popup,
            );
        }
        MediaModal::ConfirmInitLibrary => {
            let popup = centered_rect(62, 28, area);
            f.render_widget(Clear, popup);
            f.render_widget(
                Paragraph::new(
                    "\nInitialize a never-synced iPhone media library (`media init`)?\nWrites `iTunesPrefs` identity and creates the library playlist.\n\n[y / Enter]: Initialize   |   [n / Esc]: Cancel",
                )
                .wrap(Wrap { trim: true })
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .style(Style::default().bg(Color::Black).fg(Color::Yellow))
                        .title(" First-Sync Library Init (I) "),
                ),
                popup,
            );
        }
    }
}
