//! LiTunes TUI — 5-tab header (`0. Home | 1. Media | 2. Service | 3. IPA / Apps | 4. iCloud`)
//! with a dynamic sidebar driven by `litunes-core` and live async backend loaders.

mod apps_manager;
mod log;
mod media_manager;
mod service_icloud_manager;

use anyhow::Result;
use service_icloud_manager::{
    BACKUP_MENU_ITEMS, DriveUploadTargetModal, IcloudAsyncMsg, IcloudDeleteTarget,
    IcloudLoginModal, IcloudLoginStep, IcloudUiState, IcloudViewPane, ServiceAsyncMsg,
    ServiceDangerKind, ServiceDangerModal, ServiceTextPromptKind, ServiceUiState,
    local_ipsw_path_for_url, render_icloud_pane, render_service_pane, spawn_airplay_start,
    spawn_backup_action, spawn_backup_category_export, spawn_backup_diff_action,
    spawn_backup_encryption, spawn_backup_files_search_action, spawn_backup_people_action,
    spawn_backup_person_export_action, spawn_backup_replace_or_delete_action,
    spawn_backup_restore_action, spawn_backup_schedule_action, spawn_backup_search_action,
    spawn_backup_snapshot_action, spawn_backup_verify_action, spawn_doctor_and_report_action, spawn_drive_delete,
    spawn_drive_download, spawn_drive_ls, spawn_drive_open, spawn_drive_upload,
    spawn_erase_device_action, spawn_full_info_date_profiles_action, spawn_icloud_load,
    spawn_icloud_login_sms, spawn_icloud_login_start, spawn_icloud_login_verify,
    spawn_icloud_logout, spawn_icloud_sound, spawn_ipsw_download, spawn_ipsw_flash_action,
    spawn_ipsw_search, spawn_multi_ipsw_flash_action, spawn_pair_action,
    spawn_pairing_export_action, spawn_pairing_push_or_list_action, spawn_photo_delete,
    spawn_photo_download, spawn_photo_open, spawn_photos_upload, spawn_power_action,
    spawn_reveal_devmode, spawn_selective_backup_action, spawn_service_load,
    spawn_speedtest_action, spawn_wifi_sync_toggle,
};
use apps_manager::{
    AppsAsyncMsg, AppsManagerState, AppsModal, InputPromptKind, StoreLoginStep, render_apps_pane,
    spawn_doc_delete, spawn_doc_upload, spawn_install_ipa, spawn_load_installed,
    spawn_load_purchases, spawn_store_auth_info, spawn_store_download, spawn_store_login,
    spawn_store_logout, spawn_store_search, spawn_uninstall,
};
use media_manager::{
    MediaAsyncMsg, MediaManagerState, MediaModal, MediaViewPane, PhoneLevel, render_media_pane,
    spawn_batch_download, spawn_clear_media_category, spawn_delete_items, spawn_edit_artwork,
    spawn_edit_metadata, spawn_init_media_library, spawn_open_on_pc, spawn_phone_load,
    spawn_qr_import, spawn_smart_plan, spawn_smart_send, spawn_verify_media_category,
};
use clap::Parser;
use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use litunes_apps::{AppFilter, InstalledApp, list_installed_apps};
use litunes_core::{
    DeviceSummary, DiscoveredDevice, Section, TransportKind, list_devices, read_device_summary,
    run_wifi_heartbeat,
};
use litunes_media::{
    BooksListing, DcimListing, GroupedMediaListing, MusicLibrary, PhotosListing, list_audiobooks,
    list_books, list_dcim, list_file_sharing_apps, list_movies, list_music, list_photos,
    list_podcasts, list_ringtones,
};
use litunes_service::{
    BatteryInfo, DetailedStorageReport, StorageInfo, read_battery, read_detailed_storage,
};
use ratatui::{
    Frame, Terminal,
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Tabs, Wrap},
};
use std::{
    io,
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

#[derive(Parser)]
#[command(name = "litunes-tui", version, about = "LiTunes interactive TUI")]
struct Args {
    /// Target device UDID (defaults to first connected iOS device).
    #[arg(long)]
    device: Option<String>,
}

enum BackendMsg {
    DevicesList(Result<Vec<DiscoveredDevice>, String>),
    DeviceSummary(Result<DeviceSummary, String>),
    Battery(Result<BatteryInfo, String>),
    Storage(Result<DetailedStorageReport, String>),
    Apps(Result<Vec<InstalledApp>, String>),
    Music(Result<MusicLibrary, String>),
    Audiobooks(Result<GroupedMediaListing, String>),
    Books(Result<BooksListing, String>),
    Movies(Result<GroupedMediaListing, String>),
    Podcasts(Result<GroupedMediaListing, String>),
    Ringtones(Result<GroupedMediaListing, String>),
    Photos(Result<PhotosListing, String>),
    Camera(Result<DcimListing, String>),
    AppDocsApps(Result<Vec<InstalledApp>, String>),
}

struct AppState {
    udid: Option<String>,
    devices: Vec<DiscoveredDevice>,
    section: Section,
    sidebar_idx: usize,
    apps_idx: usize,
    loading: bool,
    status: String,
    log: log::LogBuffer,
    progress: Option<log::ProgressUpdate>,
    /// The last progress stays visible briefly after a task finishes.
    progress_hide_at: Option<Instant>,
    log_hidden: bool,
    log_full: bool,
    log_follow: bool,
    log_scroll: usize,
    log_max_scroll: std::cell::Cell<usize>,
    log_filter: log::Level,
    device: Option<DeviceSummary>,
    device_err: Option<String>,
    battery: Option<BatteryInfo>,
    storage: Option<StorageInfo>,
    detailed_storage: Option<DetailedStorageReport>,
    storage_idx: usize,
    apps: Vec<InstalledApp>,
    apps_err: Option<String>,
    music: Option<MusicLibrary>,
    audiobooks: Option<GroupedMediaListing>,
    books: Option<BooksListing>,
    movies: Option<GroupedMediaListing>,
    podcasts: Option<GroupedMediaListing>,
    ringtones: Option<GroupedMediaListing>,
    photos: Option<PhotosListing>,
    camera: Option<DcimListing>,
    app_docs_apps: Option<Vec<InstalledApp>>,
    media_err: Option<String>,
    media_mgr: MediaManagerState,
    apps_mgr: AppsManagerState,
    service_mgr: ServiceUiState,
    icloud_mgr: IcloudUiState,
    show_exit_menu: bool,
    exit_menu_idx: usize,
    wifi_hb_task: Option<(String, tokio::task::JoinHandle<()>)>,
    last_device_poll: Instant,
    last_local_check: Instant,
}

impl AppState {
    fn new(udid: Option<String>) -> Self {
        Self {
            udid,
            devices: Vec::new(),
            section: Section::Home,
            sidebar_idx: 0,
            apps_idx: 0,
            loading: true,
            status: "Loading device info...".into(),
            log: log::LogBuffer::new(log::DEFAULT_CAPACITY),
            progress: None,
            progress_hide_at: None,
            log_hidden: false,
            log_full: false,
            log_follow: true,
            log_scroll: 0,
            log_max_scroll: std::cell::Cell::new(0),
            log_filter: log::Level::Debug,
            device: None,
            device_err: None,
            battery: None,
            storage: None,
            detailed_storage: None,
            storage_idx: 0,
            apps: Vec::new(),
            apps_err: None,
            music: None,
            audiobooks: None,
            books: None,
            movies: None,
            podcasts: None,
            ringtones: None,
            photos: None,
            camera: None,
            app_docs_apps: None,
            media_err: None,
            media_mgr: MediaManagerState::new(),
            apps_mgr: AppsManagerState::new(),
            service_mgr: ServiceUiState::new(),
            icloud_mgr: IcloudUiState::new(),
            show_exit_menu: false,
            exit_menu_idx: 0,
            wifi_hb_task: None,
            last_device_poll: Instant::now(),
            last_local_check: Instant::now(),
        }
    }

    fn set_section(&mut self, section: Section) {
        self.section = section;
        self.sidebar_idx = 0;
    }

    fn next_section(&mut self) {
        let next = (self.section.index() + 1) % Section::ALL.len();
        self.set_section(Section::ALL[next]);
    }

    fn prev_section(&mut self) {
        let idx = self.section.index();
        let prev = if idx == 0 {
            Section::ALL.len() - 1
        } else {
            idx - 1
        };
        self.set_section(Section::ALL[prev]);
    }

    fn move_sidebar(&mut self, delta: isize) {
        let len = self.section.sidebar_items().len();
        if len == 0 {
            return;
        }
        let next = (self.sidebar_idx as isize + delta).rem_euclid(len as isize);
        self.sidebar_idx = next as usize;
    }

    fn move_apps(&mut self, delta: isize) {
        if self.section == Section::Home && self.sidebar_idx == 1 {
            if let Some(ds) = &self.detailed_storage
                && !ds.apps.is_empty()
            {
                self.storage_idx =
                    (self.storage_idx as isize + delta).rem_euclid(ds.apps.len() as isize) as usize;
            }
            return;
        }
        if self.apps.is_empty() {
            return;
        }
        let next = (self.apps_idx as isize + delta).rem_euclid(self.apps.len() as isize);
        self.apps_idx = next as usize;
    }

    /// `true` while a modal owns the keyboard for free-text input, so the log
    /// toggle keys must not steal printable characters (e.g. the backtick).
    fn text_input_active(&self) -> bool {
        if self.service_mgr.danger_modal.is_some()
            || self.service_mgr.backup_password_prompt.is_some()
            || self.service_mgr.backup_selective_prompt.is_some()
            || self.service_mgr.text_prompt.is_some()
            || self.service_mgr.firmware_model_prompt.is_some()
            || self.icloud_mgr.upload_target_modal.is_some()
            || matches!(
                self.media_mgr.modal,
                MediaModal::PlaylistEdit { .. }
                    | MediaModal::EditMetadata { .. }
                    | MediaModal::EditArtwork { .. }
            )
            || self.icloud_mgr.login_modal.is_some()
            || matches!(
                self.apps_mgr.modal,
                AppsModal::InputPrompt { .. } | AppsModal::StoreLogin { .. }
            )
        {
            return true;
        }
        matches!(
            self.media_mgr.modal,
            MediaModal::SmartSend {
                editing_field: Some(_),
                ..
            }
        )
    }

    fn open_full_log(&mut self) {
        self.log_full = true;
        self.log_follow = true;
        self.log_scroll = 0;
    }

    fn scroll_log_up(&mut self, lines: usize) {
        self.log_follow = false;
        let max = self.log_max_scroll.get();
        self.log_scroll = (self.log_scroll + lines).min(max);
    }

    fn cycle_log_filter(&mut self) {
        self.log_filter = match self.log_filter {
            log::Level::Debug => log::Level::Info,
            log::Level::Info => log::Level::Warn,
            log::Level::Warn => log::Level::Error,
            log::Level::Error => log::Level::Debug,
        };
        self.log_scroll = 0;
        self.log_follow = true;
    }

    fn scroll_log_down(&mut self, lines: usize) {
        self.log_scroll = self.log_scroll.saturating_sub(lines);
        if self.log_scroll == 0 {
            self.log_follow = true;
        }
    }

    /// Maintain a single background Wi-Fi heartbeat supervisor per selected UDID
    /// (only when connected over Wi-Fi; skipped while connected over USB).
    fn ensure_wifi_heartbeat(&mut self) {
        let Some(udid) = self.udid.clone() else {
            return;
        };
        let is_usb = self
            .devices
            .iter()
            .any(|d| d.udid.eq_ignore_ascii_case(&udid) && d.transport == TransportKind::Usb);
        if is_usb {
            if let Some((_, old)) = self.wifi_hb_task.take() {
                old.abort();
            }
            return;
        }
        if let Some((cur, handle)) = &self.wifi_hb_task
            && cur.eq_ignore_ascii_case(&udid)
            && !handle.is_finished()
        {
            return;
        }
        if let Some((_, old)) = self.wifi_hb_task.take() {
            old.abort();
        }
        let u = udid.clone();
        let handle = tokio::spawn(async move {
            let mut backoff_secs = 5u64;
            let mut logged_standby = false;
            loop {
                match run_wifi_heartbeat(Some(&u)).await {
                    Ok(()) => {
                        backoff_secs = 5;
                        logged_standby = false;
                    }
                    Err(e) => {
                        if !logged_standby {
                            log::debug("wifi", format!("heartbeat standby ({u}): {e:#}"));
                            logged_standby = true;
                        }
                        backoff_secs = (backoff_secs * 2).min(60);
                    }
                }
                tokio::time::sleep(Duration::from_secs(backoff_secs)).await;
            }
        });
        self.wifi_hb_task = Some((udid, handle));
    }

    fn apply_log_event(&mut self, event: log::LogEvent) {
        match event {
            log::LogEvent::Line(line) => {
                let opened_on_error = line.level == log::Level::Error;
                self.log.push(line);
                if opened_on_error && !self.log_full {
                    self.open_full_log();
                }
            }
            log::LogEvent::Progress(Some(update)) => {
                self.progress = Some(update);
                self.progress_hide_at = None;
            }
            log::LogEvent::Progress(None) => {
                // Let a completed bar linger for a moment instead of blinking.
                if self.progress.is_some() {
                    self.progress_hide_at = Some(Instant::now() + Duration::from_millis(1200));
                }
            }
        }
    }
}

fn spawn_refresh(udid: Option<String>, tx: mpsc::UnboundedSender<BackendMsg>) {
    let tx_list = tx.clone();
    tokio::spawn(async move {
        let res = list_devices().await.map_err(|e| format!("{e:#}"));
        let _ = tx_list.send(BackendMsg::DevicesList(res));
    });

    let tx_dev = tx.clone();
    let u_dev = udid.clone();
    tokio::spawn(async move {
        let res = read_device_summary(u_dev.as_deref())
            .await
            .map_err(|e| format!("{e:#}"));
        let _ = tx_dev.send(BackendMsg::DeviceSummary(res));
    });

    let tx_bat = tx.clone();
    let u_bat = udid.clone();
    tokio::spawn(async move {
        let res = read_battery(u_bat.as_deref())
            .await
            .map_err(|e| format!("{e:#}"));
        let _ = tx_bat.send(BackendMsg::Battery(res));
    });

    let tx_sto = tx.clone();
    let u_sto = udid.clone();
    tokio::spawn(async move {
        let res = read_detailed_storage(u_sto.as_deref())
            .await
            .map_err(|e| format!("{e:#}"));
        let _ = tx_sto.send(BackendMsg::Storage(res));
    });

    let u_apps = udid.clone();
    let tx_apps = tx.clone();
    tokio::spawn(async move {
        let res = list_installed_apps(u_apps.as_deref(), AppFilter::Removable)
            .await
            .map_err(|e| format!("{e:#}"));
        let _ = tx_apps.send(BackendMsg::Apps(res));
    });
}

fn spawn_media_load(udid: Option<String>, idx: usize, tx: mpsc::UnboundedSender<BackendMsg>) {
    tokio::spawn(async move {
        let msg = match idx {
            0 => BackendMsg::Music(list_music(udid.as_deref()).await.map_err(|e| format!("{e:#}"))),
            1 => BackendMsg::Audiobooks(list_audiobooks(udid.as_deref()).await.map_err(|e| format!("{e:#}"))),
            2 => BackendMsg::Books(list_books(udid.as_deref()).await.map_err(|e| format!("{e:#}"))),
            3 => BackendMsg::Movies(list_movies(udid.as_deref()).await.map_err(|e| format!("{e:#}"))),
            4 => BackendMsg::Podcasts(list_podcasts(udid.as_deref()).await.map_err(|e| format!("{e:#}"))),
            5 => BackendMsg::Ringtones(list_ringtones(udid.as_deref()).await.map_err(|e| format!("{e:#}"))),
            6 => BackendMsg::Photos(list_photos(udid.as_deref()).await.map_err(|e| format!("{e:#}"))),
            7 => BackendMsg::Camera(list_dcim(udid.as_deref()).await.map_err(|e| format!("{e:#}"))),
            _ => BackendMsg::AppDocsApps(
                list_file_sharing_apps(udid.as_deref())
                    .await
                    .map_err(|e| format!("{e:#}")),
            ),
        };
        let _ = tx.send(msg);
    });
}

fn fmt_gb(bytes: Option<u64>) -> String {
    match bytes {
        Some(b) => format!("{:.1} GB", (b as f64) / 1_000_000_000.0),
        None => "-".into(),
    }
}

fn render_header(f: &mut Frame<'_>, area: Rect, app: &AppState) {
    let titles: Vec<Line<'_>> = Section::ALL
        .iter()
        .map(|s| Line::from(Span::raw(s.label())))
        .collect();
    let tabs = Tabs::new(titles)
        .select(app.section.index())
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(" LiTunes  ·  0-4/Tab: tab  ·  q: quit  ·  F12/Ctrl+L: log  ·  Ctrl+Y: copy log  ·  `: bar "),
        )
        .style(Style::default().fg(Color::Gray))
        .highlight_style(
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
        );
    f.render_widget(tabs, area);
}

fn render_sidebar(f: &mut Frame<'_>, area: Rect, app: &AppState) {
    let items: Vec<ListItem<'_>> = app
        .section
        .sidebar_items()
        .iter()
        .map(|item| ListItem::new(item.label))
        .collect();
    let sidebar_focused = (app.section == Section::Apps && app.apps_mgr.focus_sidebar)
        || (app.section == Section::Service && app.service_mgr.focus_sidebar)
        || (app.section == Section::Icloud && app.icloud_mgr.focus_sidebar);
    let border_style = if sidebar_focused {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default()
    };
    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(border_style)
                .title(format!(" {} ", app.section.label())),
        )
        .highlight_style(
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▸ ");
    let mut state = ListState::default();
    state.select(Some(app.sidebar_idx));
    f.render_stateful_widget(list, area, &mut state);
}

fn fmt_mb_gb(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.2} GB", bytes as f64 / 1e9)
    } else {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    }
}

fn render_home(f: &mut Frame<'_>, area: Rect, app: &AppState) {
    if app.sidebar_idx == 1 {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(14), Constraint::Min(6)])
            .split(area);

        let mut lines = Vec::new();
        if let Some(st) = &app.storage {
            let total = st.total_disk_capacity.unwrap_or(0);
            let data_cap = st.total_data_capacity.unwrap_or(0);
            let data_avail = st.amount_data_available.unwrap_or(0);
            let data_used = data_cap.saturating_sub(data_avail);
            let apps_u = st.mobile_application_usage.unwrap_or(0);
            let photo_u = st.photo_usage.unwrap_or(0);
            let music_u = app
                .detailed_storage
                .as_ref()
                .map(|d| d.music_bytes)
                .unwrap_or(0);
            let podcasts_u = app
                .detailed_storage
                .as_ref()
                .map(|d| d.podcasts_bytes)
                .unwrap_or(0);
            let ringtones_u = app
                .detailed_storage
                .as_ref()
                .map(|d| d.ringtones_bytes)
                .unwrap_or(0);
            let books_u = app
                .detailed_storage
                .as_ref()
                .map(|d| d.books_bytes)
                .unwrap_or(0);
            let media_known = music_u
                .saturating_add(podcasts_u)
                .saturating_add(ringtones_u)
                .max(st.media_usage.unwrap_or(0));
            let known_u = apps_u
                .saturating_add(photo_u)
                .saturating_add(media_known)
                .saturating_add(books_u);
            let other_u = data_used.saturating_sub(known_u);
            let pct = |val: u64| -> f64 {
                if total > 0 {
                    (val as f64 / total as f64) * 100.0
                } else {
                    0.0
                }
            };

            lines.push(Line::from(Span::styled(
                format!(
                    "Total capacity: {}   |   Free: {} ({:.1}%)",
                    fmt_gb(st.total_disk_capacity),
                    fmt_gb(st.amount_data_available),
                    pct(data_avail)
                ),
                Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
            )));
            lines.push(Line::from(format!(
                "  System (OS):       {:>10}  ({:.1}%)",
                fmt_gb(st.total_system_capacity),
                pct(st.total_system_capacity.unwrap_or(0))
            )));
            lines.push(Line::from(format!(
                "  Data partition:    {:>10}  (Used: {} | Reserved: {})",
                fmt_gb(st.total_data_capacity),
                fmt_gb(Some(data_used)),
                fmt_gb(st.amount_data_reserved)
            )));
            lines.push(Line::from(format!(
                "  Apps total:        {:>10}  ({:.1}%)",
                fmt_gb(Some(apps_u)),
                pct(apps_u)
            )));
            lines.push(Line::from(format!(
                "  Photos & Videos:   {:>10}  ({:.1}%)",
                fmt_gb(Some(photo_u)),
                pct(photo_u)
            )));
            lines.push(Line::from(format!(
                "  Music:             {:>10}  ({:.1}%)",
                fmt_gb(Some(music_u)),
                pct(music_u)
            )));
            lines.push(Line::from(format!(
                "  Podcasts:          {:>10}  ({:.1}%)",
                fmt_gb(Some(podcasts_u)),
                pct(podcasts_u)
            )));
            lines.push(Line::from(format!(
                "  Ringtones:         {:>10}  ({:.1}%)",
                fmt_gb(Some(ringtones_u)),
                pct(ringtones_u)
            )));
            lines.push(Line::from(format!(
                "  Books:             {:>10}  ({:.1}%)",
                fmt_gb(Some(books_u)),
                pct(books_u)
            )));
            lines.push(Line::from(format!(
                "  Other data:        {:>10}  ({:.1}%)",
                fmt_gb(Some(other_u)),
                pct(other_u)
            )));
        } else {
            lines.push(Line::from("Loading storage info... (press 'r' to refresh)"));
        }
        let p = Paragraph::new(lines)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(" Storage Summary "),
            )
            .wrap(Wrap { trim: false });
        f.render_widget(p, chunks[0]);

        let total = app
            .storage
            .as_ref()
            .and_then(|s| s.total_disk_capacity)
            .unwrap_or(0);
        let items: Vec<ListItem<'_>> = app
            .detailed_storage
            .as_ref()
            .map(|ds| {
                ds.apps
                    .iter()
                    .map(|a| {
                        let p = if total > 0 {
                            (a.total_bytes as f64 / total as f64) * 100.0
                        } else {
                            0.0
                        };
                        ListItem::new(format!(
                            "{:<26} {:>10} ({:>4.1}%)  [App: {} + Adat: {}]",
                            a.name,
                            fmt_mb_gb(a.total_bytes),
                            p,
                            fmt_mb_gb(a.static_bytes),
                            fmt_mb_gb(a.dynamic_bytes)
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let app_cnt = items.len();
        let mut ls = ListState::default();
        if !items.is_empty() {
            ls.select(Some(app.storage_idx.min(items.len() - 1)));
        }
        let list = List::new(items)
            .block(Block::default().borders(Borders::ALL).title(format!(
                " Per-App Disk Usage ({app_cnt} apps) [j/k or PgUp/PgDn] "
            )))
            .highlight_style(
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            );
        f.render_stateful_widget(list, chunks[1], &mut ls);
        return;
    }

    let mut lines = Vec::new();
    if let Some(err) = &app.device_err {
        lines.push(Line::from(Span::styled(
            format!("No iOS device connected: {err}"),
            Style::default().fg(Color::Red),
        )));
    } else if let Some(dev) = &app.device {
        let dev_count = app.devices.len().max(1);
        let dev_pos = app
            .devices
            .iter()
            .position(|d| d.udid.eq_ignore_ascii_case(&dev.udid))
            .map_or(1, |i| i + 1);
        let dev_mode = match dev.developer_mode {
            Some(true) => "ON",
            Some(false) => "OFF",
            None => "Unknown",
        };
        lines.push(Line::from(vec![
            Span::styled("Device: ", Style::default().fg(Color::Cyan)),
            Span::raw(format!(
                "{} — {} ({}, {})  [{dev_pos}/{dev_count} F2: Switch]",
                dev.device_name, dev.model_name, dev.product_type, dev.device_class
            )),
        ]));
        lines.push(Line::from(format!(
            "iOS: {} ({})   Activation: {}   DevMode: {dev_mode}",
            dev.product_version, dev.build_version, dev.activation_state
        )));
        lines.push(Line::from(format!(
            "CPU: {} ({}, {})   Board: {}   Serial: {}",
            dev.cpu_name, dev.hardware_platform, dev.cpu_architecture, dev.hardware_model, dev.serial_number
        )));
        lines.push(Line::from(format!(
            "UDID: {}   Transport: {:?}   Wi-Fi MAC: {}",
            dev.udid,
            dev.transport,
            dev.wifi_address.as_deref().unwrap_or("-")
        )));
    } else {
        lines.push(Line::from("Loading device info..."));
    }

    lines.push(Line::from(""));
    if let Some(bat) = &app.battery {
        let cap = bat.current_capacity.map_or("-".into(), |v| format!("{v}%"));
        let chg = if bat.is_charging == Some(true) {
            "Charging"
        } else {
            "On battery"
        };
        let cyc = bat.cycle_count.map_or("-".into(), |v| v.to_string());
        let ma = bat.instant_amperage_ma.map_or("-".into(), |v| format!("{v} mA"));
        let mv = bat.voltage_mv.map_or("-".into(), |v| format!("{v} mV"));
        let health = bat.health_percent.map_or("-".into(), |v| format!("{v:.1}%"));
        lines.push(Line::from(format!(
            "Battery: {cap} ({chg})   Cycles: {cyc}   Health: {health}   {ma} @ {mv}"
        )));
    }

    if let Some(st) = &app.storage {
        lines.push(Line::from(format!(
            "Storage: {} total   |   {} free",
            fmt_gb(st.total_disk_capacity),
            fmt_gb(st.amount_data_available)
        )));
    }

    let p = Paragraph::new(lines)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(" Device Overview "),
        )
        .wrap(Wrap { trim: false });
    f.render_widget(p, area);
}

fn ui(f: &mut Frame<'_>, app: &AppState) {
    let bar_rows = log_bar_rows(app, f.area().height);
    let root = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(8),
            Constraint::Length(bar_rows),
        ])
        .split(f.area());

    render_header(f, root[0], app);

    if app.log_full {
        render_full_log(f, root[1], app);
    } else if app.section == Section::Media {
        render_media_pane(f, root[1], &app.media_mgr);
    } else {
        let body = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(34), Constraint::Min(40)])
            .split(root[1]);

        render_sidebar(f, body[0], app);
        match app.section {
            Section::Home => render_home(f, body[1], app),
            Section::Media => {}
            Section::Service => render_service_pane(
                f,
                body[1],
                app.sidebar_idx,
                app.battery.as_ref(),
                app.storage.as_ref(),
                &app.service_mgr,
            ),
            Section::Apps => render_apps_pane(f, body[1], app.sidebar_idx, &app.apps_mgr),
            Section::Icloud => render_icloud_pane(f, body[1], app.sidebar_idx, &app.icloud_mgr),
        }
    }

    if bar_rows > 0 {
        render_log_bar(f, root[2], app);
    }

    if app.show_exit_menu {
        render_exit_menu(f, f.area(), app);
    }
}

/// Height of the bottom bar for the current terminal size.
fn log_bar_rows(app: &AppState, height: u16) -> u16 {
    if app.log_hidden || app.log_full {
        return 0;
    }
    match height {
        h if h >= 32 => 6,
        h if h >= 26 => 5,
        h if h >= 20 => 4,
        h if h >= 14 => 2,
        _ => 0,
    }
}

fn render_progress_line(f: &mut Frame<'_>, area: Rect, app: &AppState) {
    let line = if let Some(progress) = &app.progress {
        let width = area.width.saturating_sub(48).clamp(6, 20) as usize;
        let ratio = progress.ratio().unwrap_or(0.0);
        let filled = (ratio * width as f64).round() as usize;
        let bar = format!(
            "{}{}",
            "█".repeat(filled.min(width)),
            "░".repeat(width.saturating_sub(filled))
        );
        let lead = match progress.percent() {
            Some(_) => "▶",
            None => log::spinner_frame(progress),
        };
        let mut spans = vec![
            Span::styled(format!(" {lead} "), Style::default().fg(Color::Cyan)),
            Span::styled(
                progress.task.clone(),
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
        ];
        if let Some(pct) = progress.percent() {
            spans.push(Span::styled(
                format!("{pct:>3}% "),
                Style::default().fg(Color::Green),
            ));
            spans.push(Span::styled(bar, Style::default().fg(Color::Green)));
            spans.push(Span::raw(" "));
        }
        spans.push(Span::styled(
            progress.phase.clone(),
            Style::default().fg(Color::Gray),
        ));
        Line::from(spans)
    } else {
        Line::from(Span::styled(
            format!(" {}", app.status),
            Style::default().fg(Color::DarkGray),
        ))
    };
    f.render_widget(Paragraph::new(line), area);
}

fn render_log_bar(f: &mut Frame<'_>, area: Rect, app: &AppState) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(0)])
        .split(area);
    render_progress_line(f, rows[0], app);

    let visible = rows[1].height as usize;
    let lines: Vec<Line<'_>> = app
        .log
        .tail_filtered(app.log_filter, visible)
        .into_iter()
        .map(log::LogLine::render)
        .collect();
    f.render_widget(Paragraph::new(lines), rows[1]);
}

fn copy_text_to_clipboard(text: &str) -> std::result::Result<&'static str, &'static str> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    if let Ok(mut clipboard) = arboard::Clipboard::new()
        && clipboard.set_text(text.to_owned()).is_ok()
    {
        return Ok("arboard");
    }

    let candidates: &[(&str, &[&str])] = &[
        ("wl-copy", &[]),
        ("xclip", &["-selection", "clipboard"]),
        ("xsel", &["--clipboard", "--input"]),
    ];
    for &(bin, args) in candidates {
        if let Ok(mut child) = Command::new(bin)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            if let Ok(st) = child.wait()
                && st.success()
            {
                return Ok(bin);
            }
        }
    }
    Err("clipboard unavailable (install wl-clipboard or xclip)")
}

fn copy_log_to_clipboard(text: &str, count: usize) -> String {
    use std::io::Write;
    use std::process::{Command, Stdio};

    if let Ok(mut clipboard) = arboard::Clipboard::new()
        && clipboard.set_text(text.to_owned()).is_ok()
    {
        return format!("Copied {count} log line(s) to clipboard (arboard)");
    }

    let candidates: &[(&str, &[&str])] = &[
        ("wl-copy", &[]),
        ("xclip", &["-selection", "clipboard"]),
        ("xsel", &["--clipboard", "--input"]),
    ];
    for &(bin, args) in candidates {
        if let Ok(mut child) = Command::new(bin)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            if let Ok(st) = child.wait()
                && st.success()
            {
                return format!("Copied {count} log line(s) to clipboard ({bin})");
            }
        }
    }
    let fallback = std::env::temp_dir().join("litunes-tui.log");
    match std::fs::write(&fallback, text) {
        Ok(()) => format!(
            "Clipboard unavailable; saved {count} line(s) to {}",
            fallback.display()
        ),
        Err(e) => format!("Failed to copy or save log: {e}"),
    }
}

fn render_full_log(f: &mut Frame<'_>, area: Rect, app: &AppState) {
    let inner_width = area.width.saturating_sub(2) as usize;
    let inner_height = area.height.saturating_sub(3) as usize; // borders (2) + progress row (1)
    let mut visual_lines: Vec<Line<'static>> = Vec::new();
    for line in app.log.iter().filter(|l| l.level.allows(app.log_filter)) {
        visual_lines.extend(line.render_wrapped(inner_width));
    }
    let total_rows = visual_lines.len();
    let max_scroll = total_rows.saturating_sub(inner_height.max(1));
    app.log_max_scroll.set(max_scroll);

    let scroll = if app.log_follow {
        0
    } else {
        app.log_scroll.min(max_scroll)
    };
    let pos_label = if scroll == 0 {
        format!("{total_rows} rows · live")
    } else {
        format!("{total_rows} rows · +{scroll} up")
    };
    let title = format!(
        " Log ({pos_label}) · ↑/↓/PgUp/PgDn: scroll · f: follow ({}) · l: {} · y: copy · c: clear · Esc: back ",
        if app.log_follow { "on" } else { "off" },
        app.log_filter.badge()
    );
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Cyan))
        .title(title);
    let inner = block.inner(area);
    f.render_widget(block, area);

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(1)])
        .split(inner);

    let visible = rows[0].height as usize;
    let slice: Vec<Line<'static>> = if visual_lines.is_empty() {
        vec![Line::from(Span::styled(
            "(no log entries yet)",
            Style::default().fg(Color::DarkGray),
        ))]
    } else {
        let end = visual_lines.len().saturating_sub(scroll);
        let start = end.saturating_sub(visible);
        visual_lines[start..end].to_vec()
    };
    f.render_widget(Paragraph::new(slice), rows[0]);
    render_progress_line(f, rows[1], app);
}

fn render_exit_menu(f: &mut Frame<'_>, area: Rect, app: &AppState) {
    let v = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage(34),
            Constraint::Length(10),
            Constraint::Percentage(34),
        ])
        .split(area);
    let popup = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage(24),
            Constraint::Percentage(52),
            Constraint::Percentage(24),
        ])
        .split(v[1])[1];

    f.render_widget(ratatui::widgets::Clear, popup);
    let opts = [
        "1. Back to LiTunes",
        "2. Quit LiTunes",
        "3. Quit + Unmount AFC media (/tmp/iphone-afc)",
    ];
    let items: Vec<ListItem> = opts.iter().map(|s| ListItem::new(format!("  {s}"))).collect();
    let mut ls = ListState::default();
    ls.select(Some(app.exit_menu_idx.min(opts.len() - 1)));
    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .style(Style::default().bg(Color::Black).fg(Color::White))
                .title(" Exit Menu (↑↓: Select | Enter: OK | y: Quit Now | Esc: Back) "),
        )
        .highlight_style(
            Style::default()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        );
    f.render_stateful_widget(list, popup, &mut ls);
}

fn restore_terminal() {
    let _ = disable_raw_mode();
    let mut stdout = io::stdout();
    let _ = execute!(stdout, LeaveAlternateScreen, crossterm::cursor::Show);
}

struct TerminalGuard;

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore_terminal();
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();

    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        prev_hook(info);
    }));

    enable_raw_mode()?;
    let _guard = TerminalGuard;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let (tx, mut rx) = mpsc::unbounded_channel();
    litunes_core::openroot::cleanup_stale_open_dirs();
    let mut app = AppState::new(args.device.clone());
    let mut log_rx = log::init();
    spawn_refresh(args.device.clone(), tx.clone());

    let res = run_loop(&mut terminal, &mut app, &mut rx, &tx, &mut log_rx).await;
    drop(_guard);
    let tmp = std::env::temp_dir();
    let afc_mount = tmp.join("iphone-afc");
    if AFC_MOUNTED.swap(false, std::sync::atomic::Ordering::SeqCst)
        || litunes_core::mounts::is_mounted(&afc_mount)
        || afc_mount.exists()
    {
        let _ = litunes_media::unmount_media(&afc_mount, &tmp.join("iphone_media"));
    }
    litunes_core::openroot::cleanup_session_open_dir();
    let _ = std::fs::remove_dir_all(tmp.join(format!("litunes-photos-cache-{}", std::process::id())));
    res
}

static AFC_MOUNTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static AFC_MOUNT_IN_FLIGHT: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static AFC_MOUNT_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static AFC_MOUNT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn sync_usb_afc_mount(usb_udid: Option<String>) {
    use std::sync::atomic::Ordering;
    let tmp = std::env::temp_dir();
    let afc_mount = tmp.join("iphone-afc");
    let out_dir = tmp.join("iphone_media");

    match usb_udid {
        Some(udid) => {
            if AFC_MOUNTED.load(Ordering::SeqCst)
                || AFC_MOUNT_IN_FLIGHT
                    .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                    .is_err()
            {
                return;
            }
            let my_gen = AFC_MOUNT_GEN.fetch_add(1, Ordering::SeqCst).wrapping_add(1);
            tokio::task::spawn_blocking(move || {
                struct ResetFlag;
                impl Drop for ResetFlag {
                    fn drop(&mut self) {
                        AFC_MOUNT_IN_FLIGHT.store(false, Ordering::SeqCst);
                    }
                }
                let _reset = ResetFlag;
                let _guard = AFC_MOUNT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                if AFC_MOUNT_GEN.load(Ordering::SeqCst) != my_gen {
                    return;
                }
                if afc_mount.join("DCIM").is_dir() {
                    AFC_MOUNTED.store(true, Ordering::SeqCst);
                    return;
                }
                // Clear any stale FUSE mount left over from an earlier USB unplug
                // (is_mounted catches dead FUSE mounts even when exists() returns ENOTCONN).
                if litunes_core::mounts::is_mounted(&afc_mount) || afc_mount.exists() {
                    let _ = litunes_media::unmount_media(&afc_mount, &out_dir);
                }
                if std::fs::create_dir_all(&afc_mount).is_err() {
                    return;
                }
                if litunes_media::mount_afc_embedded(Some(&udid), &afc_mount).is_ok() {
                    if AFC_MOUNT_GEN.load(Ordering::SeqCst) != my_gen {
                        let _ = litunes_media::unmount_media(&afc_mount, &out_dir);
                        return;
                    }
                    AFC_MOUNTED.store(true, Ordering::SeqCst);
                    log::info(
                        "mount",
                        format!(
                            "Mounted USB AFC at {} via built-in ifuse-rs (zero-copy Open PC ready)",
                            afc_mount.display()
                        ),
                    );
                } else {
                    let _ = std::fs::remove_dir(&afc_mount);
                }
            });
        }
        None => {
            let was_mounted = AFC_MOUNTED.swap(false, Ordering::SeqCst);
            let was_in_flight = AFC_MOUNT_IN_FLIGHT.load(Ordering::SeqCst);
            if was_mounted || was_in_flight {
                AFC_MOUNT_GEN.fetch_add(1, Ordering::SeqCst);
                tokio::task::spawn_blocking(move || {
                    let _guard = AFC_MOUNT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                    let _ = litunes_media::unmount_media(&afc_mount, &out_dir);
                    log::info("mount", "Unmounted /tmp/iphone-afc (USB disconnected)");
                });
            }
        }
    }
}

async fn run_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut AppState,
    rx: &mut mpsc::UnboundedReceiver<BackendMsg>,
    tx: &mpsc::UnboundedSender<BackendMsg>,
    log_rx: &mut mpsc::UnboundedReceiver<log::LogEvent>,
) -> Result<()> {
    let (media_tx, mut media_rx) = mpsc::unbounded_channel::<MediaAsyncMsg>();
    let (apps_tx, mut apps_rx) = mpsc::unbounded_channel::<AppsAsyncMsg>();
    let (svc_tx, mut svc_rx) = mpsc::unbounded_channel::<ServiceAsyncMsg>();
    let (ic_tx, mut ic_rx) = mpsc::unbounded_channel::<IcloudAsyncMsg>();
    loop {
        // Drain at most 50 log events per tick so a burst cannot stall the UI.
        for _ in 0..50 {
            match log_rx.try_recv() {
                Ok(event) => app.apply_log_event(event),
                Err(_) => break,
            }
        }
        if let Some(hide_at) = app.progress_hide_at
            && Instant::now() >= hide_at
        {
            app.progress = None;
            app.progress_hide_at = None;
        }

        while let Ok(msg) = media_rx.try_recv() {
            if matches!(&msg, MediaAsyncMsg::SmartSendDone(_)) {
                log::progress_clear();
            }
            if let Some(st) = app.media_mgr.handle_async(msg, app.udid.clone(), media_tx.clone()) {
                log::info("media", &st);
                app.status = st;
            }
        }
        while let Ok(msg) = apps_rx.try_recv() {
            match &msg {
                AppsAsyncMsg::Progress(line) => {
                    log::info("apps", line);
                    log::progress(
                        log::parse_progress("Install", line).unwrap_or_else(|| {
                            log::ProgressUpdate::indeterminate("Install", line.clone())
                        }),
                    );
                }
                AppsAsyncMsg::ActionDone { .. } => log::progress_clear(),
                _ => {}
            }
            if let Some(st) = app.apps_mgr.handle_async(msg, app.udid.clone(), apps_tx.clone()) {
                log::info("apps", &st);
                app.status = st;
            }
        }
        while let Ok(msg) = svc_rx.try_recv() {
            match &msg {
                ServiceAsyncMsg::BackupProgress(line) => {
                    log::info("backup", line);
                    log::progress(log::parse_progress("Backup", line).unwrap_or_else(|| {
                        log::ProgressUpdate::indeterminate("Backup", line.clone())
                    }));
                }
                ServiceAsyncMsg::ActionText(_) => log::progress_clear(),
                _ => {}
            }
            if let Some(st) = app.service_mgr.handle_async(msg) {
                log::info("service", &st);
                app.status = st;
            }
        }
        while let Ok(msg) = ic_rx.try_recv() {
            if let Some(st) = app.icloud_mgr.handle_async(msg) {
                log::info("icloud", &st);
                app.status = st;
            }
        }
        while let Ok(msg) = rx.try_recv() {
            match msg {
                BackendMsg::DevicesList(Ok(devs)) => {
                    let prev_transport = app.device.as_ref().map(|d| d.transport);
                    let prev_udid = app.udid.clone();
                    app.devices = devs;
                    if app.devices.is_empty() {
                        app.udid = None;
                    } else if app.udid.is_none()
                        && let Some(first) = app
                            .devices
                            .iter()
                            .find(|d| d.transport == TransportKind::Usb)
                            .or_else(|| app.devices.first())
                    {
                        app.udid = Some(first.udid.clone());
                    }
                    app.ensure_wifi_heartbeat();
                    let usb_udid = app
                        .devices
                        .iter()
                        .find(|d| {
                            d.transport == TransportKind::Usb
                                && app
                                    .udid
                                    .as_deref()
                                    .is_none_or(|u| d.udid.eq_ignore_ascii_case(u))
                        })
                        .map(|d| d.udid.clone());
                    sync_usb_afc_mount(usb_udid);
                    let device_present = app.udid.as_deref().is_some_and(|u| {
                        app.devices.iter().any(|d| d.udid.eq_ignore_ascii_case(u))
                    });
                    if prev_udid.is_none() && device_present {
                        log::info(
                            "device",
                            format!(
                                "Device connected ({}) — loading automatically",
                                app.udid.as_deref().unwrap_or("unknown")
                            ),
                        );
                        app.loading = true;
                        spawn_refresh(app.udid.clone(), tx.clone());
                    } else if let (Some(sel_udid), Some(old_t)) = (app.udid.as_deref(), prev_transport)
                        && let Some(cur_dev) = app
                            .devices
                            .iter()
                            .find(|d| d.udid.eq_ignore_ascii_case(sel_udid))
                        && cur_dev.transport != old_t
                    {
                        log::info(
                            "wifi",
                            format!(
                                "Transport changed ({:?} → {:?}) — reconnecting",
                                old_t, cur_dev.transport
                            ),
                        );
                        spawn_refresh(app.udid.clone(), tx.clone());
                    }
                }
                BackendMsg::DevicesList(Err(e)) => {
                    log::warn("device", format!("device discovery failed: {e}"));
                }
                BackendMsg::DeviceSummary(Ok(d)) => {
                    app.device = Some(d);
                    app.device_err = None;
                    app.loading = false;
                    app.status = "Ready".into();
                }
                BackendMsg::DeviceSummary(Err(e)) => {
                    app.device_err = Some(e);
                    app.loading = false;
                    app.status = "No device".into();
                }
                BackendMsg::Battery(Ok(b)) => app.battery = Some(b),
                BackendMsg::Battery(Err(e)) => {
                    log::warn("battery", format!("battery read failed: {e}"));
                }
                BackendMsg::Storage(Ok(ds)) => {
                    app.storage = Some(ds.summary.clone());
                    app.detailed_storage = Some(ds);
                }
                BackendMsg::Storage(Err(e)) => {
                    log::warn("storage", format!("storage read failed: {e}"));
                }
                BackendMsg::Apps(Ok(a)) => {
                    app.apps = a;
                    app.apps_err = None;
                }
                BackendMsg::Apps(Err(e)) => app.apps_err = Some(e),
                BackendMsg::Music(Ok(m)) => {
                    app.music = Some(m);
                    app.media_err = None;
                    app.status = "Music loaded".into();
                }
                BackendMsg::Audiobooks(Ok(v)) => {
                    app.audiobooks = Some(v);
                    app.media_err = None;
                    app.status = "Audiobooks loaded".into();
                }
                BackendMsg::Books(Ok(v)) => {
                    app.books = Some(v);
                    app.media_err = None;
                    app.status = "Books loaded".into();
                }
                BackendMsg::Movies(Ok(v)) => {
                    app.movies = Some(v);
                    app.media_err = None;
                    app.status = "Movies loaded".into();
                }
                BackendMsg::Podcasts(Ok(v)) => {
                    app.podcasts = Some(v);
                    app.media_err = None;
                    app.status = "Podcasts loaded".into();
                }
                BackendMsg::Ringtones(Ok(v)) => {
                    app.ringtones = Some(v);
                    app.media_err = None;
                    app.status = "Ringtones loaded".into();
                }
                BackendMsg::Photos(Ok(v)) => {
                    app.photos = Some(v);
                    app.media_err = None;
                    app.status = "Photos loaded".into();
                }
                BackendMsg::Camera(Ok(v)) => {
                    app.camera = Some(v);
                    app.media_err = None;
                    app.status = "Camera Roll (DCIM) loaded".into();
                }
                BackendMsg::AppDocsApps(Ok(v)) => {
                    app.app_docs_apps = Some(v);
                    app.media_err = None;
                    app.status = "File-sharing apps loaded".into();
                }
                BackendMsg::Music(Err(e))
                | BackendMsg::Audiobooks(Err(e))
                | BackendMsg::Books(Err(e))
                | BackendMsg::Movies(Err(e))
                | BackendMsg::Podcasts(Err(e))
                | BackendMsg::Ringtones(Err(e))
                | BackendMsg::Photos(Err(e))
                | BackendMsg::Camera(Err(e))
                | BackendMsg::AppDocsApps(Err(e)) => {
                    app.media_err = Some(e);
                    app.status = "Media load error".into();
                }
            }
        }

        // 1 Hz local folder auto-refresh (only when a Local pane is visible and no modal is open).
        if app.last_local_check.elapsed() >= Duration::from_secs(1) {
            app.last_local_check = Instant::now();
            if app.section == Section::Media
                && app.media_mgr.pane == MediaViewPane::Local
                && matches!(app.media_mgr.modal, MediaModal::None)
                && app.media_mgr.local_dir_changed()
            {
                app.media_mgr.reload_local_dir_preserving_cursor();
            } else if app.section == Section::Icloud
                && app.icloud_mgr.pane == IcloudViewPane::Local
                && app.icloud_mgr.confirm_delete.is_none()
                && app.icloud_mgr.upload_target_modal.is_none()
                && app.icloud_mgr.local_dir_changed()
            {
                app.icloud_mgr.reload_local_dir_preserving_cursor();
            }
        }

        // Periodic device/transport poll (every 6s when idle) so USB unplug -> Wi-Fi auto-reconnects seamlessly.
        if !app.loading && app.last_device_poll.elapsed() >= Duration::from_secs(6) {
            app.last_device_poll = Instant::now();
            let poll_tx = tx.clone();
            tokio::spawn(async move {
                let res = litunes_core::list_devices()
                    .await
                    .map_err(|e| format!("{e:#}"));
                let _ = poll_tx.send(BackendMsg::DevicesList(res));
            });
        }

        terminal.draw(|f| ui(f, app))?;

        if event::poll(Duration::from_millis(50))?
            && let Event::Key(key) = event::read()?
            && key.kind == KeyEventKind::Press
        {
            if app.show_exit_menu {
                match key.code {
                    KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('1') => {
                        app.show_exit_menu = false;
                    }
                    KeyCode::Char('y') | KeyCode::Char('2') => break,
                    KeyCode::Char('3') => {
                        let tmp = std::env::temp_dir();
                        if let Err(e) = litunes_media::unmount_media(
                            &tmp.join("iphone-afc"),
                            &tmp.join("iphone_media"),
                        ) {
                            log::warn("mount", format!("unmount on exit failed: {e:#}"));
                            eprintln!("Warning: unmount_media failed on exit: {e:#}");
                        }
                        break;
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        app.exit_menu_idx = if app.exit_menu_idx == 0 { 2 } else { app.exit_menu_idx - 1 };
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        app.exit_menu_idx = (app.exit_menu_idx + 1) % 3;
                    }
                    KeyCode::Enter => match app.exit_menu_idx {
                        0 => app.show_exit_menu = false,
                        1 => break,
                        _ => {
                            let tmp = std::env::temp_dir();
                            if let Err(e) = litunes_media::unmount_media(
                                &tmp.join("iphone-afc"),
                                &tmp.join("iphone_media"),
                            ) {
                                log::warn("mount", format!("unmount on exit failed: {e:#}"));
                                eprintln!("Warning: unmount_media failed on exit: {e:#}");
                            }
                            break;
                        }
                    },
                    _ => {}
                }
                continue;
            }
            if app.log_full {
                if key.code == KeyCode::Char('l')
                    && key.modifiers.contains(KeyModifiers::CONTROL)
                {
                    app.log_full = false;
                    continue;
                }
                match key.code {
                    KeyCode::F(12) | KeyCode::Char('`') | KeyCode::Esc => {
                        app.log_full = false;
                    }
                    KeyCode::Char('q') | KeyCode::F(10) => {
                        app.show_exit_menu = true;
                        app.exit_menu_idx = 0;
                    }
                    KeyCode::PageUp => app.scroll_log_up(10),
                    KeyCode::PageDown => app.scroll_log_down(10),
                    KeyCode::Up | KeyCode::Char('k') => app.scroll_log_up(1),
                    KeyCode::Down | KeyCode::Char('j') => app.scroll_log_down(1),
                    KeyCode::Home | KeyCode::Char('g') => {
                        app.log_follow = false;
                        app.log_scroll = app.log_max_scroll.get();
                    }
                    KeyCode::End | KeyCode::Char('G') => {
                        app.log_follow = true;
                        app.log_scroll = 0;
                    }
                    KeyCode::Char('f') => {
                        app.log_follow = !app.log_follow;
                        if app.log_follow {
                            app.log_scroll = 0;
                        }
                    }
                    KeyCode::Char('l') => app.cycle_log_filter(),
                    KeyCode::Char('y') => {
                        let (count, text) = app.log.format_plain(log::Level::Debug);
                        if count == 0 {
                            log::info("log", "Nothing to copy (log is empty)");
                        } else {
                            let msg = copy_log_to_clipboard(&text, count);
                            log::info("log", msg);
                        }
                    }
                    KeyCode::Char('c') => {
                        app.log.clear();
                        app.log_scroll = 0;
                        app.log_follow = true;
                    }
                    _ => {}
                }
                continue;
            }
            let log_toggle = key.code == KeyCode::F(12)
                || (key.code == KeyCode::Char('l')
                    && key.modifiers.contains(KeyModifiers::CONTROL));
            if log_toggle {
                app.open_full_log();
                continue;
            }
            if key.code == KeyCode::Char('y')
                && key.modifiers.contains(KeyModifiers::CONTROL)
            {
                let (count, text) = app.log.format_plain(log::Level::Debug);
                if count == 0 {
                    log::info("log", "Nothing to copy (log is empty)");
                } else {
                    let msg = copy_log_to_clipboard(&text, count);
                    log::info("log", msg);
                }
                continue;
            }
            if key.code == KeyCode::Char('`') && !app.text_input_active() {
                app.log_hidden = !app.log_hidden;
                continue;
            }
            if key.code == KeyCode::F(2) && !app.devices.is_empty() {
                let next_idx = app
                    .udid
                    .as_deref()
                    .and_then(|cur| {
                        app.devices
                            .iter()
                            .position(|d| d.udid.eq_ignore_ascii_case(cur))
                    })
                    .map_or(0, |i| (i + 1) % app.devices.len());
                let next = &app.devices[next_idx];
                app.udid = Some(next.udid.clone());
                app.loading = true;
                app.status = format!("Switched device: {} ({:?})", next.udid, next.transport);
                spawn_refresh(app.udid.clone(), tx.clone());
                continue;
            }
            if app.section == Section::Media
                && handle_media_modal_key(key.code, app, &media_tx)
            {
                continue;
            }
            if app.section == Section::Media
                && handle_media_pane_key(key.code, app, &media_tx)
            {
                continue;
            }
            if app.section == Section::Apps
                && handle_apps_modal_key(key.code, app, &apps_tx)
            {
                continue;
            }
            if app.section == Section::Apps
                && handle_apps_pane_key(key.code, app, &apps_tx)
            {
                continue;
            }
            if app.section == Section::Service
                && handle_service_pane_key(key.code, app, &svc_tx)
            {
                continue;
            }
            if app.section == Section::Icloud
                && handle_icloud_pane_key(key.code, app, &ic_tx)
            {
                continue;
            }
            match key.code {
                KeyCode::Char('q') | KeyCode::Esc | KeyCode::F(10) => {
                    app.show_exit_menu = true;
                    app.exit_menu_idx = 0;
                }
                KeyCode::Char('0') => app.set_section(Section::Home),
                KeyCode::Char('1') => app.set_section(Section::Media),
                KeyCode::Char('2') => app.set_section(Section::Service),
                KeyCode::Char('3') => {
                    app.set_section(Section::Apps);
                    ensure_apps_submenu_loaded(app, &apps_tx);
                }
                KeyCode::Char('4') => app.set_section(Section::Icloud),
                KeyCode::Tab | KeyCode::Right => {
                    app.next_section();
                    if app.section == Section::Apps {
                        ensure_apps_submenu_loaded(app, &apps_tx);
                    }
                }
                KeyCode::BackTab | KeyCode::Left => {
                    app.prev_section();
                    if app.section == Section::Apps {
                        ensure_apps_submenu_loaded(app, &apps_tx);
                    }
                }
                KeyCode::Up => app.move_sidebar(-1),
                KeyCode::Down => app.move_sidebar(1),
                KeyCode::Enter if app.section == Section::Media => {
                    app.status = "Loading media...".into();
                    spawn_media_load(app.udid.clone(), app.sidebar_idx, tx.clone());
                }
                KeyCode::Char('k') | KeyCode::PageUp => app.move_apps(-1),
                KeyCode::Char('j') | KeyCode::PageDown => app.move_apps(1),
                KeyCode::Char('r') => {
                    app.loading = true;
                    app.status = "Refreshing...".into();
                    if app.section == Section::Media {
                        spawn_media_load(app.udid.clone(), app.sidebar_idx, tx.clone());
                    } else {
                        spawn_refresh(app.udid.clone(), tx.clone());
                    }
                }
                _ => {}
            }
        }
    }
    Ok(())
}

fn handle_media_modal_key(
    code: KeyCode,
    app: &mut AppState,
    media_tx: &mpsc::UnboundedSender<MediaAsyncMsg>,
) -> bool {
    match &mut app.media_mgr.modal {
        MediaModal::None => false,
        MediaModal::SmartSend {
            plan,
            group_idx,
            selected_options,
            album_input,
            artist_input,
            editing_field,
        } => {
            if let Some(field) = *editing_field {
                match code {
                    KeyCode::Esc | KeyCode::Enter => *editing_field = None,
                    KeyCode::Backspace => {
                        let target = if field == 0 { album_input } else { artist_input };
                        target.pop();
                    }
                    KeyCode::Char(c) => {
                        let target = if field == 0 { album_input } else { artist_input };
                        target.push(c);
                    }
                    _ => {}
                }
                return true;
            }
            match code {
                KeyCode::Esc => {
                    app.media_mgr.modal = MediaModal::None;
                }
                KeyCode::Left | KeyCode::BackTab => {
                    if !plan.groups.is_empty() {
                        *group_idx = if *group_idx == 0 {
                            plan.groups.len() - 1
                        } else {
                            *group_idx - 1
                        };
                    }
                }
                KeyCode::Right | KeyCode::Tab => {
                    if !plan.groups.is_empty() {
                        *group_idx = (*group_idx + 1) % plan.groups.len();
                    }
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    if let Some(grp) = plan.groups.get(*group_idx)
                        && !grp.options.is_empty()
                    {
                        let cur = selected_options[*group_idx];
                        selected_options[*group_idx] = if cur == 0 {
                            grp.options.len() - 1
                        } else {
                            cur - 1
                        };
                    }
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if let Some(grp) = plan.groups.get(*group_idx)
                        && !grp.options.is_empty()
                    {
                        let cur = selected_options[*group_idx];
                        selected_options[*group_idx] = (cur + 1) % grp.options.len();
                    }
                }
                KeyCode::Char('a') => *editing_field = Some(0),
                KeyCode::Char('e') => *editing_field = Some(1),
                KeyCode::Enter => {
                    let album = (!album_input.trim().is_empty()).then(|| album_input.trim().to_string());
                    let artist = (!artist_input.trim().is_empty()).then(|| artist_input.trim().to_string());
                    let mut assignments = Vec::new();
                    for (i, grp) in plan.groups.iter().enumerate() {
                        let opt_idx = selected_options.get(i).copied().unwrap_or(0);
                        if let Some(opt) = grp.options.get(opt_idx) {
                            assignments.push(litunes_media::SmartSendAssignment {
                                target_id: opt.target_id.clone(),
                                files: grp.files.iter().map(std::path::PathBuf::from).collect(),
                                remote_names: Some(grp.remote_names.clone()),
                                album: album.clone(),
                                artist: artist.clone(),
                            });
                        }
                    }
                    app.media_mgr.modal = MediaModal::None;
                    app.media_mgr.busy_msg = Some("Smart Send in progress...".into());
                    app.status = "Smart Send uploading...".into();
                    spawn_smart_send(app.udid.clone(), assignments, media_tx.clone());
                }
                _ => {}
            }
            true
        }
        MediaModal::ConfirmDelete {
            items,
            kind,
            app_bundle,
        } => {
            match code {
                KeyCode::Char('n') | KeyCode::Esc => {
                    app.media_mgr.modal = MediaModal::None;
                }
                KeyCode::Char('y') | KeyCode::Enter => {
                    let items_c = items.clone();
                    let bid = app_bundle.clone();
                    let k = *kind;
                    app.media_mgr.modal = MediaModal::None;
                    app.media_mgr.phone_selected.clear();
                    app.media_mgr.busy_msg = Some(if items_c.len() == 1 {
                        "Deleting...".into()
                    } else {
                        format!("Deleting {} items...", items_c.len())
                    });
                    spawn_delete_items(app.udid.clone(), items_c, k, bid, media_tx.clone());
                }
                _ => {}
            }
            true
        }
        MediaModal::QrImport { server } => match code {
            KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') => {
                server.stop();
                app.media_mgr.modal = MediaModal::None;
                app.status = "Camera Roll QR import server stopped".into();
                true
            }
            _ => true,
        },
        MediaModal::PlaylistEdit {
            sync_id,
            name,
            track_pids,
        } => {
            match code {
                KeyCode::Esc => {
                    app.media_mgr.modal = MediaModal::None;
                }
                KeyCode::Backspace => {
                    name.pop();
                }
                KeyCode::Char(c) => {
                    name.push(c);
                }
                KeyCode::Enter => {
                    let trimmed = name.trim().to_string();
                    if trimmed.is_empty() {
                        app.status = "Playlist name cannot be empty.".into();
                        return true;
                    }
                    let sid = *sync_id;
                    let pids = track_pids.clone();
                    let udid = app.udid.clone();
                    let tx = media_tx.clone();
                    app.media_mgr.modal = MediaModal::None;
                    app.media_mgr.busy_msg = Some(format!("Saving playlist '{trimmed}'..."));
                    tokio::spawn(async move {
                        let res = if let Some(id) = sid {
                            litunes_media::update_playlist(
                                udid.as_deref(),
                                id,
                                &trimmed,
                                &pids,
                                "litunes",
                            )
                            .await
                            .map(|r| format!("Updated playlist '{}' ({} tracks)", trimmed, r.track_count))
                        } else {
                            litunes_media::create_playlist(
                                udid.as_deref(),
                                &trimmed,
                                &pids,
                                "litunes",
                            )
                            .await
                            .map(|r| format!("Created playlist '{}' ({} tracks)", trimmed, r.track_count))
                        }
                        .map_err(|e| format!("{e:#}"));
                        let _ = tx.send(MediaAsyncMsg::ActionDone {
                            msg: res,
                            refresh_after: true,
                        });
                    });
                }
                _ => {}
            }
            true
        }
        MediaModal::EditMetadata {
            kind,
            item_id,
            title,
            artist,
            album,
            field,
        } => {
            match code {
                KeyCode::Esc => app.media_mgr.modal = MediaModal::None,
                KeyCode::Tab | KeyCode::Down => *field = (*field + 1) % 3,
                KeyCode::BackTab | KeyCode::Up => *field = (*field + 2) % 3,
                KeyCode::Backspace => match *field {
                    0 => {
                        title.pop();
                    }
                    1 => {
                        artist.pop();
                    }
                    _ => {
                        album.pop();
                    }
                },
                KeyCode::Char(c) => match *field {
                    0 => title.push(c),
                    1 => artist.push(c),
                    _ => album.push(c),
                },
                KeyCode::Enter => {
                    let (k, id, t, ar, al) = (
                        *kind,
                        item_id.clone(),
                        title.clone(),
                        artist.clone(),
                        album.clone(),
                    );
                    app.media_mgr.modal = MediaModal::None;
                    app.media_mgr.busy_msg = Some("Updating media metadata...".into());
                    spawn_edit_metadata(app.udid.clone(), k, id, t, ar, al, media_tx.clone());
                }
                _ => {}
            }
            true
        }
        MediaModal::EditArtwork {
            kind,
            item_id,
            path_input,
            ..
        } => {
            match code {
                KeyCode::Esc => app.media_mgr.modal = MediaModal::None,
                KeyCode::Backspace => {
                    path_input.pop();
                }
                KeyCode::Char(c) => path_input.push(c),
                KeyCode::Enter => {
                    let p = std::path::PathBuf::from(path_input.trim());
                    let (k, id) = (*kind, item_id.clone());
                    app.media_mgr.modal = MediaModal::None;
                    if p.as_os_str().is_empty() {
                        app.status = "Cover image path cannot be empty.".into();
                    } else {
                        app.media_mgr.busy_msg = Some("Updating cover artwork...".into());
                        spawn_edit_artwork(app.udid.clone(), k, id, p, media_tx.clone());
                    }
                }
                _ => {}
            }
            true
        }
        MediaModal::ConfirmClearCategory { kind } => {
            match code {
                KeyCode::Char('n') | KeyCode::Esc => app.media_mgr.modal = MediaModal::None,
                KeyCode::Char('y') | KeyCode::Enter => {
                    let k = *kind;
                    app.media_mgr.modal = MediaModal::None;
                    app.media_mgr.busy_msg = Some(format!("Clearing category {:?}...", k));
                    spawn_clear_media_category(app.udid.clone(), k, media_tx.clone());
                }
                _ => {}
            }
            true
        }
        MediaModal::ConfirmInitLibrary => {
            match code {
                KeyCode::Char('n') | KeyCode::Esc => app.media_mgr.modal = MediaModal::None,
                KeyCode::Char('y') | KeyCode::Enter => {
                    app.media_mgr.modal = MediaModal::None;
                    app.media_mgr.busy_msg = Some("Initializing iPhone media library...".into());
                    spawn_init_media_library(app.udid.clone(), media_tx.clone());
                }
                _ => {}
            }
            true
        }
    }
}

fn handle_media_pane_key(
    code: KeyCode,
    app: &mut AppState,
    media_tx: &mpsc::UnboundedSender<MediaAsyncMsg>,
) -> bool {
    match code {
        KeyCode::Char('v') => {
            app.media_mgr.toggle_pane();
            true
        }
        KeyCode::Down | KeyCode::Char('j') | KeyCode::PageDown => {
            app.media_mgr.move_list(1);
            true
        }
        KeyCode::Up | KeyCode::Char('k') | KeyCode::PageUp => {
            app.media_mgr.move_list(-1);
            true
        }
        KeyCode::Char('[') => {
            app.move_sidebar(-1);
            if app.media_mgr.pane == MediaViewPane::Phone {
                app.media_mgr.phone_category_idx = app.sidebar_idx;
                app.media_mgr.busy_msg = Some("Loading category...".into());
                spawn_phone_load(app.udid.clone(), app.sidebar_idx, None, None, media_tx.clone());
            }
            true
        }
        KeyCode::Char(']') => {
            app.move_sidebar(1);
            if app.media_mgr.pane == MediaViewPane::Phone {
                app.media_mgr.phone_category_idx = app.sidebar_idx;
                app.media_mgr.busy_msg = Some("Loading category...".into());
                spawn_phone_load(app.udid.clone(), app.sidebar_idx, None, None, media_tx.clone());
            }
            true
        }
        KeyCode::Char(' ') => {
            match app.media_mgr.pane {
                MediaViewPane::Local => {
                    if let Some(entry) = app.media_mgr.local_entries.get(app.media_mgr.local_idx)
                        && entry.name != ".."
                    {
                        let p = entry.path.clone();
                        if !app.media_mgr.local_selected.remove(&p) {
                            app.media_mgr.local_selected.insert(p);
                        }
                    }
                }
                MediaViewPane::Phone => {
                    app.media_mgr.toggle_phone_selection();
                }
            }
            true
        }
        KeyCode::Char('a') => {
            match app.media_mgr.pane {
                MediaViewPane::Local => {
                    let selectable: Vec<std::path::PathBuf> = app
                        .media_mgr
                        .local_entries
                        .iter()
                        .filter(|e| e.name != "..")
                        .map(|e| e.path.clone())
                        .collect();
                    if selectable.iter().all(|f| app.media_mgr.local_selected.contains(f)) {
                        app.media_mgr.local_selected.clear();
                    } else {
                        app.media_mgr.local_selected.extend(selectable);
                    }
                }
                MediaViewPane::Phone => {
                    app.media_mgr.toggle_phone_select_all();
                }
            }
            true
        }
        KeyCode::Char('s') if app.media_mgr.pane == MediaViewPane::Local => {
            let files = app.media_mgr.selected_or_current_local_files();
            if files.is_empty() {
                app.status = "Select at least one file for Smart Send!".into();
            } else {
                app.media_mgr.busy_msg = Some("Analyzing targets & ID3 tags...".into());
                spawn_smart_plan(app.udid.clone(), files, media_tx.clone());
            }
            true
        }
        KeyCode::Enter => {
            match app.media_mgr.pane {
                MediaViewPane::Local => {
                    if let Some(entry) = app.media_mgr.local_entries.get(app.media_mgr.local_idx)
                        && entry.is_dir
                    {
                        app.media_mgr.local_dir = entry.path.clone();
                        app.media_mgr.local_idx = 0;
                        app.media_mgr.reload_local_dir();
                    }
                }
                MediaViewPane::Phone => match app.media_mgr.phone_level.clone() {
                    PhoneLevel::Categories => {
                        app.sidebar_idx = app.media_mgr.phone_idx;
                        app.media_mgr.phone_category_idx = app.media_mgr.phone_idx;
                        app.media_mgr.busy_msg = Some("Loading category...".into());
                        spawn_phone_load(
                            app.udid.clone(),
                            app.media_mgr.phone_idx,
                            None,
                            None,
                            media_tx.clone(),
                        );
                    }
                    PhoneLevel::MusicArtists => {
                        if let Some(lib) = &app.media_mgr.music_lib
                            && let Some(art) = lib.artists.get(app.media_mgr.phone_idx)
                        {
                            app.media_mgr.phone_level = PhoneLevel::MusicAlbums {
                                artist: art.artist.clone(),
                            };
                            app.media_mgr.phone_idx = 0;
                            app.media_mgr.phone_loaded_label = format!("Music / {}", art.artist);
                        }
                    }
                    PhoneLevel::MusicAlbums { artist } => {
                        if let Some(lib) = &app.media_mgr.music_lib
                            && let Some(art) = lib.artists.iter().find(|a| a.artist == artist)
                            && let Some(alb) = art.albums.get(app.media_mgr.phone_idx)
                        {
                            app.media_mgr.phone_level = PhoneLevel::MusicTracks {
                                artist: artist.clone(),
                                album: alb.album.clone(),
                            };
                            app.media_mgr.phone_idx = 0;
                            app.media_mgr.phone_selected.clear();
                            app.media_mgr.phone_loaded_label =
                                format!("Music / {artist} / {}", alb.album);
                        }
                    }
                    PhoneLevel::GroupedCollections { kind } => {
                        if let Some(lib) = &app.media_mgr.grouped_lib
                            && let Some(grp) = lib.groups.get(app.media_mgr.phone_idx)
                        {
                            app.media_mgr.phone_level = PhoneLevel::GroupedItems {
                                kind,
                                album: grp.album.clone(),
                            };
                            app.media_mgr.phone_idx = 0;
                            app.media_mgr.phone_selected.clear();
                            app.media_mgr.phone_loaded_label = format!("{kind:?} / {}", grp.album);
                        }
                    }
                    PhoneLevel::CameraAlbums => {
                        if let Some(gal) = &app.media_mgr.camera_gallery
                            && let Some(alb) = gal.albums.get(app.media_mgr.phone_idx)
                        {
                            app.media_mgr.phone_level = PhoneLevel::CameraAlbumItems {
                                album_id: alb.id.clone(),
                                album_name: alb.name.clone(),
                            };
                            app.media_mgr.phone_idx = 0;
                            app.media_mgr.phone_selected.clear();
                            app.media_mgr.phone_loaded_label =
                                format!("Camera Roll / {}", alb.name);
                        }
                    }
                    PhoneLevel::AppDocsApps => {
                        if let Some(selected_app) =
                            app.media_mgr.sharing_apps.get(app.media_mgr.phone_idx)
                        {
                            let bid = selected_app.bundle_id.clone();
                            app.media_mgr.busy_msg =
                                Some(format!("Loading {} /Documents...", selected_app.name));
                            spawn_phone_load(
                                app.udid.clone(),
                                8,
                                Some(bid),
                                None,
                                media_tx.clone(),
                            );
                        }
                    }
                    PhoneLevel::AppDocsFiles { bundle_id, .. } => {
                        if let Some(item) = app.media_mgr.current_phone_item()
                            && item.subtitle == "Mappa"
                        {
                            let next_dir = item.afc_path.clone().or(Some(item.id.clone()));
                            app.media_mgr.busy_msg =
                                Some(format!("Opening folder: {}...", item.title));
                            spawn_phone_load(
                                app.udid.clone(),
                                8,
                                Some(bundle_id),
                                next_dir,
                                media_tx.clone(),
                            );
                        }
                    }
                    PhoneLevel::Playlists => {
                        if let Some(pl) = app.media_mgr.playlists.get(app.media_mgr.phone_idx) {
                            let pl_name = pl.name.clone();
                            app.media_mgr.phone_level = PhoneLevel::PlaylistTracks {
                                sync_id: pl.sync_id,
                                name: pl_name.clone(),
                            };
                            app.media_mgr.phone_idx = 0;
                            app.media_mgr.phone_loaded_label = format!("Playlist / {pl_name}");
                        }
                    }
                    PhoneLevel::PlaylistTracks { .. }
                    | PhoneLevel::MusicTracks { .. }
                    | PhoneLevel::GroupedItems { .. }
                    | PhoneLevel::CameraAlbumItems { .. }
                    | PhoneLevel::CategoryItems { .. } => {}
                },
            }
            true
        }
        KeyCode::Backspace => {
            match app.media_mgr.pane {
                MediaViewPane::Local => {
                    if let Some(parent) = app.media_mgr.local_dir.parent() {
                        app.media_mgr.local_dir = parent.to_path_buf();
                        app.media_mgr.local_idx = 0;
                        app.media_mgr.reload_local_dir();
                    }
                }
                MediaViewPane::Phone => match app.media_mgr.phone_level.clone() {
                    PhoneLevel::MusicTracks { artist, .. } => {
                        app.media_mgr.phone_level = PhoneLevel::MusicAlbums {
                            artist: artist.clone(),
                        };
                        app.media_mgr.phone_idx = 0;
                        app.media_mgr.phone_loaded_label = format!("Music / {artist}");
                    }
                    PhoneLevel::MusicAlbums { .. } => {
                        app.media_mgr.phone_level = PhoneLevel::MusicArtists;
                        app.media_mgr.phone_idx = 0;
                        app.media_mgr.phone_selected.clear();
                        app.media_mgr.phone_loaded_label = "Music — Artists".into();
                    }
                    PhoneLevel::GroupedItems { kind, .. } => {
                        app.media_mgr.phone_level = PhoneLevel::GroupedCollections { kind };
                        app.media_mgr.phone_idx = 0;
                        app.media_mgr.phone_selected.clear();
                        app.media_mgr.phone_loaded_label = format!("{kind:?} — Csoportok");
                    }
                    PhoneLevel::CameraAlbumItems { .. } => {
                        app.media_mgr.phone_level = PhoneLevel::CameraAlbums;
                        app.media_mgr.phone_idx = 0;
                        app.media_mgr.phone_selected.clear();
                        app.media_mgr.phone_loaded_label = "Camera Roll Albums".into();
                    }
                    PhoneLevel::AppDocsFiles {
                        bundle_id,
                        dir: Some(cur_dir),
                    } => {
                        let parent_dir = std::path::Path::new(&cur_dir)
                            .parent()
                            .and_then(|p| p.to_str())
                            .filter(|&p| p != "/" && p != "/Documents" && !p.is_empty())
                            .map(ToString::to_string);
                        app.media_mgr.busy_msg = Some("Going back...".into());
                        spawn_phone_load(
                            app.udid.clone(),
                            8,
                            Some(bundle_id),
                            parent_dir,
                            media_tx.clone(),
                        );
                    }
                    PhoneLevel::AppDocsFiles {
                        bundle_id: _,
                        dir: None,
                    } => {
                        app.media_mgr.phone_level = PhoneLevel::AppDocsApps;
                        app.media_mgr.phone_idx = 0;
                        app.media_mgr.phone_loaded_label = "App Documents".into();
                    }
                    PhoneLevel::PlaylistTracks { .. } => {
                        app.media_mgr.phone_level = PhoneLevel::Playlists;
                        app.media_mgr.phone_idx = 0;
                        app.media_mgr.phone_loaded_label = "Music Playlists".into();
                    }
                    PhoneLevel::MusicArtists
                    | PhoneLevel::GroupedCollections { .. }
                    | PhoneLevel::CameraAlbums
                    | PhoneLevel::AppDocsApps
                    | PhoneLevel::Playlists
                    | PhoneLevel::CategoryItems { .. } => {
                        app.media_mgr.phone_level = PhoneLevel::Categories;
                        app.media_mgr.phone_idx = app.media_mgr.phone_category_idx;
                        app.media_mgr.phone_selected.clear();
                        app.media_mgr.phone_loaded_label = "Categories".into();
                    }
                    PhoneLevel::Categories => {}
                },
            }
            true
        }
        KeyCode::Char('r') => {
            match app.media_mgr.pane {
                MediaViewPane::Local => {
                    app.media_mgr.reload_local_dir();
                    app.status = "Local folder refreshed".into();
                }
                MediaViewPane::Phone => match &app.media_mgr.phone_level {
                    PhoneLevel::Categories => {
                        app.status = "Select a category and press Enter".into();
                    }
                    PhoneLevel::MusicArtists
                    | PhoneLevel::MusicAlbums { .. }
                    | PhoneLevel::MusicTracks { .. } => {
                        app.media_mgr.busy_msg = Some("Refreshing music...".into());
                        spawn_phone_load(app.udid.clone(), 0, None, None, media_tx.clone());
                    }
                    PhoneLevel::GroupedCollections { kind }
                    | PhoneLevel::GroupedItems { kind, .. } => {
                        let sidx = if *kind == litunes_media::MediaKind::Audiobook { 1 } else { 4 };
                        app.media_mgr.busy_msg = Some("Refreshing...".into());
                        spawn_phone_load(app.udid.clone(), sidx, None, None, media_tx.clone());
                    }
                    PhoneLevel::CameraAlbums | PhoneLevel::CameraAlbumItems { .. } => {
                        app.media_mgr.busy_msg = Some("Refreshing Camera Roll albums...".into());
                        spawn_phone_load(app.udid.clone(), 7, None, None, media_tx.clone());
                    }
                    PhoneLevel::AppDocsApps => {
                        app.media_mgr.busy_msg = Some("Refreshing app list...".into());
                        spawn_phone_load(app.udid.clone(), 8, None, None, media_tx.clone());
                    }
                    PhoneLevel::AppDocsFiles { bundle_id, dir } => {
                        app.media_mgr.busy_msg = Some("Refreshing...".into());
                        spawn_phone_load(
                            app.udid.clone(),
                            8,
                            Some(bundle_id.clone()),
                            dir.clone(),
                            media_tx.clone(),
                        );
                    }
                    PhoneLevel::Playlists | PhoneLevel::PlaylistTracks { .. } => {
                        app.media_mgr.busy_msg = Some("Refreshing playlists...".into());
                        spawn_phone_load(app.udid.clone(), 9, None, None, media_tx.clone());
                    }
                    PhoneLevel::CategoryItems { .. } => {
                        app.media_mgr.busy_msg = Some("Refreshing...".into());
                        spawn_phone_load(
                            app.udid.clone(),
                            app.media_mgr.phone_category_idx,
                            None,
                            None,
                            media_tx.clone(),
                        );
                    }
                },
            }
            true
        }
        KeyCode::Char('i') if app.media_mgr.pane == MediaViewPane::Local => {
            let mut files: Vec<std::path::PathBuf> = app
                .media_mgr
                .local_selected
                .iter()
                .filter(|p| p.is_file())
                .cloned()
                .collect();
            if files.is_empty()
                && let Some(entry) = app.media_mgr.local_entries.get(app.media_mgr.local_idx)
                && !entry.is_dir
            {
                files.push(entry.path.clone());
            }
            if files.is_empty() {
                app.status = "Select at least one local photo/video for Camera Roll QR import".into();
            } else {
                app.media_mgr.busy_msg = Some("Starting Camera Roll QR HTTP server...".into());
                spawn_qr_import(files, media_tx.clone());
            }
            true
        }
        KeyCode::Char('P') if app.media_mgr.pane == MediaViewPane::Phone => {
            let pids = app.media_mgr.selected_music_track_pids();
            if pids.is_empty() {
                app.status = "Select tracks/albums/artists in Music first (Space or highlight), then press Shift+P.".into();
            } else {
                app.media_mgr.modal = MediaModal::PlaylistEdit {
                    sync_id: None,
                    name: String::new(),
                    track_pids: pids,
                };
            }
            true
        }
        KeyCode::Char('n')
            if app.media_mgr.pane == MediaViewPane::Phone
                && matches!(app.media_mgr.phone_level, PhoneLevel::Playlists) =>
        {
            app.media_mgr.modal = MediaModal::PlaylistEdit {
                sync_id: None,
                name: String::new(),
                track_pids: Vec::new(),
            };
            true
        }
        KeyCode::Char('e')
            if app.media_mgr.pane == MediaViewPane::Phone
                && matches!(app.media_mgr.phone_level, PhoneLevel::Playlists) =>
        {
            if let Some(pl) = app.media_mgr.playlists.get(app.media_mgr.phone_idx) {
                if pl.sync_id == 0 {
                    app.status = "Only PC-synced playlists (sync_id != 0) can be edited.".into();
                } else {
                    app.media_mgr.modal = MediaModal::PlaylistEdit {
                        sync_id: Some(pl.sync_id),
                        name: pl.name.clone(),
                        track_pids: pl.tracks.iter().map(|t| t.pid).collect(),
                    };
                }
            }
            true
        }
        KeyCode::Char('t') if app.media_mgr.pane == MediaViewPane::Phone => {
            if matches!(
                app.media_mgr.phone_level,
                PhoneLevel::AppDocsApps | PhoneLevel::AppDocsFiles { .. }
            ) {
                let udid = app.udid.clone();
                let tx = media_tx.clone();
                app.media_mgr.busy_msg = Some("Scanning app .Trash sizes...".into());
                tokio::spawn(async move {
                    let res = litunes_media::scan_all_apps_trash(udid.as_deref())
                        .await
                        .map_err(|e| format!("{e:#}"));
                    let _ = tx.send(MediaAsyncMsg::TrashScanned(res));
                });
                return true;
            }
            false
        }
        KeyCode::Char('T') if app.media_mgr.pane == MediaViewPane::Phone => {
            match &app.media_mgr.phone_level {
                PhoneLevel::AppDocsFiles { bundle_id, .. } => {
                    let bid = bundle_id.clone();
                    let udid = app.udid.clone();
                    let tx = media_tx.clone();
                    app.media_mgr.busy_msg = Some(format!("Emptying .Trash for {bid}..."));
                    tokio::spawn(async move {
                        let res = litunes_media::clean_app_trash(udid.as_deref(), &bid)
                            .await
                            .map(|p| format!("Cleaned {} trash path(s) in {bid}", p.len()))
                            .map_err(|e| format!("{e:#}"));
                        let _ = tx.send(MediaAsyncMsg::ActionDone {
                            msg: res,
                            refresh_after: true,
                        });
                    });
                    return true;
                }
                PhoneLevel::AppDocsApps => {
                    let udid = app.udid.clone();
                    let tx = media_tx.clone();
                    app.media_mgr.busy_msg = Some("Emptying .Trash across all apps...".into());
                    tokio::spawn(async move {
                        let res = litunes_media::clean_all_apps_trash(udid.as_deref())
                            .await
                            .map(|(n, b)| {
                                format!(
                                    "Emptied Trash in {n} app(s) (freed {:.2} MiB)",
                                    b as f64 / 1_048_576.0
                                )
                            })
                            .map_err(|e| format!("{e:#}"));
                        let _ = tx.send(MediaAsyncMsg::ActionDone {
                            msg: res,
                            refresh_after: false,
                        });
                    });
                    return true;
                }
                _ => {}
            }
            false
        }
        KeyCode::Char('e')
            if app.media_mgr.pane == MediaViewPane::Phone
                && !matches!(app.media_mgr.phone_level, PhoneLevel::Playlists) =>
        {
            if let Some(item) = app.media_mgr.current_phone_item() {
                if item.capabilities.can_edit_metadata {
                    let (kind, _) = app.media_mgr.active_kind_and_bundle();
                    app.media_mgr.modal = MediaModal::EditMetadata {
                        kind,
                        item_id: item.id,
                        title: item.title,
                        artist: item.subtitle,
                        album: String::new(),
                        field: 0,
                    };
                } else {
                    app.status = "Selected item does not support metadata editing.".into();
                }
            }
            true
        }
        KeyCode::Char('c') if app.media_mgr.pane == MediaViewPane::Phone => {
            if let Some(item) = app.media_mgr.current_phone_item() {
                if item.capabilities.can_edit_artwork {
                    let (kind, _) = app.media_mgr.active_kind_and_bundle();
                    app.media_mgr.modal = MediaModal::EditArtwork {
                        kind,
                        item_id: item.id,
                        item_title: item.title,
                        path_input: String::new(),
                    };
                } else {
                    app.status = "Selected item does not support cover artwork editing.".into();
                }
            }
            true
        }
        KeyCode::Char('V') if app.media_mgr.pane == MediaViewPane::Phone => {
            let (kind, _) = app.media_mgr.active_kind_and_bundle();
            app.media_mgr.busy_msg = Some(format!("Verifying {:?} against MediaLibrary + AFC...", kind));
            spawn_verify_media_category(app.udid.clone(), kind, media_tx.clone());
            true
        }
        KeyCode::Char('C') if app.media_mgr.pane == MediaViewPane::Phone => {
            let (kind, _) = app.media_mgr.active_kind_and_bundle();
            if kind == litunes_media::MediaKind::CameraDcim {
                app.status = "Camera Roll (/DCIM) is read-only (Open/Download only). Delete photos on the iPhone or in 4. iCloud -> iCloud Photos.".into();
                return true;
            }
            app.media_mgr.modal = MediaModal::ConfirmClearCategory { kind };
            true
        }
        KeyCode::Char('I') => {
            app.media_mgr.modal = MediaModal::ConfirmInitLibrary;
            true
        }
        KeyCode::Char('o') if app.media_mgr.pane == MediaViewPane::Phone => {
            let entries = app.media_mgr.collect_download_entries();
            if entries.is_empty() {
                app.status = "Select at least one file, album, or folder to open on PC".into();
            } else {
                app.media_mgr.busy_msg = Some(format!(
                    "Opening ({} item(s)/group(s)) on PC...",
                    entries.len()
                ));
                spawn_open_on_pc(app.udid.clone(), entries, media_tx.clone());
            }
            true
        }
        KeyCode::Char('d') if app.media_mgr.pane == MediaViewPane::Phone => {
            let entries = app.media_mgr.collect_download_entries();
            if entries.is_empty() {
                app.status = "Select at least one file, folder, album, or artist to download".into();
            } else {
                let dest = app.media_mgr.download_dest_dir();
                app.media_mgr.busy_msg = Some(format!("Downloading ({} items/groups)...", entries.len()));
                spawn_batch_download(app.udid.clone(), entries, dest, media_tx.clone());
            }
            true
        }
        KeyCode::Char('x') | KeyCode::Delete if app.media_mgr.pane == MediaViewPane::Phone => {
            if matches!(app.media_mgr.phone_level, PhoneLevel::Playlists) {
                if let Some(pl) = app.media_mgr.playlists.get(app.media_mgr.phone_idx).cloned() {
                    if pl.sync_id == 0 {
                        app.status = "Only PC-synced playlists (sync_id != 0) can be deleted.".into();
                    } else {
                        let udid = app.udid.clone();
                        let tx = media_tx.clone();
                        app.media_mgr.busy_msg = Some(format!("Deleting playlist '{}'...", pl.name));
                        tokio::spawn(async move {
                            let res = litunes_media::delete_playlist(udid.as_deref(), pl.sync_id, "litunes")
                                .await
                                .map(|_| format!("Deleted playlist '{}'", pl.name))
                                .map_err(|e| format!("{e:#}"));
                            let _ = tx.send(MediaAsyncMsg::ActionDone {
                                msg: res,
                                refresh_after: true,
                            });
                        });
                    }
                }
                return true;
            }
            if let PhoneLevel::PlaylistTracks { sync_id, name } =
                app.media_mgr.phone_level.clone()
            {
                if sync_id == 0 {
                    app.status = "Only PC-synced playlists (sync_id != 0) can be edited.".into();
                    return true;
                }
                if let Some(pl) = app
                    .media_mgr
                    .playlists
                    .iter()
                    .find(|p| p.sync_id == sync_id)
                {
                    let mut pids: Vec<i64> = pl.tracks.iter().map(|t| t.pid).collect();
                    if app.media_mgr.phone_idx < pids.len() {
                        pids.remove(app.media_mgr.phone_idx);
                        let udid = app.udid.clone();
                        let tx = media_tx.clone();
                        app.media_mgr.busy_msg = Some(format!("Removing track from '{name}'..."));
                        tokio::spawn(async move {
                            let res = litunes_media::update_playlist(
                                udid.as_deref(),
                                sync_id,
                                &name,
                                &pids,
                                "litunes",
                            )
                            .await
                            .map(|r| format!("Updated '{name}' ({} tracks remaining)", r.track_count))
                            .map_err(|e| format!("{e:#}"));
                            let _ = tx.send(MediaAsyncMsg::ActionDone {
                                msg: res,
                                refresh_after: true,
                            });
                        });
                    }
                }
                return true;
            }
            let (active_kind, _) = app.media_mgr.active_kind_and_bundle();
            if active_kind == litunes_media::MediaKind::CameraDcim {
                app.status = "Camera Roll (/DCIM) is read-only (Open/Download only). Delete photos on the iPhone or in 4. iCloud -> iCloud Photos.".into();
                return true;
            }
            let items: Vec<_> = app
                .media_mgr
                .selected_or_current_phone_items()
                .into_iter()
                .filter(|it| it.capabilities.can_remove)
                .collect();
            if !items.is_empty() {
                let (kind, bid) = app.media_mgr.active_kind_and_bundle();
                app.media_mgr.modal = MediaModal::ConfirmDelete {
                    items,
                    kind,
                    app_bundle: bid,
                };
            }
            true
        }
        _ => false,
    }
}

fn handle_service_pane_key(
    code: KeyCode,
    app: &mut AppState,
    svc_tx: &mpsc::UnboundedSender<ServiceAsyncMsg>,
) -> bool {
    if app.service_mgr.focus_sidebar {
        match code {
            KeyCode::Down | KeyCode::Char('j') => {
                app.move_sidebar(1);
                app.service_mgr.scroll = 0;
                return true;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                app.move_sidebar(-1);
                app.service_mgr.scroll = 0;
                return true;
            }
            KeyCode::Enter => {
                app.service_mgr.focus_sidebar = false;
                if app.sidebar_idx == 5 {
                    let model = app
                        .device
                        .as_ref()
                        .map(|d| d.product_type.clone())
                        .unwrap_or_else(|| app.service_mgr.firmware_model.clone());
                    app.service_mgr.busy_msg = Some(format!("Searching IPSW ({model})..."));
                    spawn_ipsw_search(model, svc_tx.clone());
                } else if app.sidebar_idx != 6 {
                    app.service_mgr.busy_msg = Some("Loading service data...".into());
                    spawn_service_load(app.udid.clone(), app.sidebar_idx, svc_tx.clone());
                }
                return true;
            }
            _ => return false,
        }
    }

    if let Some(ref mut prompt) = app.service_mgr.firmware_model_prompt {
        match code {
            KeyCode::Esc => {
                app.service_mgr.firmware_model_prompt = None;
            }
            KeyCode::Enter => {
                let q = prompt.trim().to_string();
                app.service_mgr.firmware_model_prompt = None;
                if !q.is_empty() {
                    app.service_mgr.busy_msg = Some(format!("Searching ipsw.me: {q}..."));
                    spawn_ipsw_search(q, svc_tx.clone());
                }
            }
            KeyCode::Backspace => {
                prompt.pop();
            }
            KeyCode::Char(c) => {
                prompt.push(c);
            }
            _ => {}
        }
        return true;
    }

    if let Some(mut modal) = app.service_mgr.danger_modal.take() {
        if modal.required_word.is_empty() {
            match code {
                KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('N') => {}
                KeyCode::Enter | KeyCode::Char('y') | KeyCode::Char('Y') => {
                    if matches!(modal.kind, ServiceDangerKind::UnpairDevice) {
                        log::info("service", "Unpairing device...");
                        app.service_mgr.busy_msg = Some("Unpairing device...".into());
                        spawn_pair_action(app.udid.clone(), true, svc_tx.clone());
                    }
                }
                _ => {
                    app.service_mgr.danger_modal = Some(modal);
                }
            }
            return true;
        }
        match code {
            KeyCode::Esc => {}
            KeyCode::Enter => {
                let confirmed = match modal.kind {
                    ServiceDangerKind::UnpairDevice => {
                        modal.typed.trim().eq_ignore_ascii_case(&modal.required_word)
                    }
                    _ => modal.typed.trim() == modal.required_word,
                };
                if confirmed {
                    match modal.kind {
                        ServiceDangerKind::RestoreBackup => {
                            app.service_mgr.busy_msg =
                                Some("Restoring backup...".into());
                            spawn_backup_restore_action(
                                app.udid.clone(),
                                app.service_mgr.backup_password.clone(),
                                svc_tx.clone(),
                            );
                        }
                        ServiceDangerKind::EraseDevice => {
                            app.service_mgr.busy_msg =
                                Some("Sending factory reset (EraseDevice)...".into());
                            spawn_erase_device_action(app.udid.clone(), svc_tx.clone());
                        }
                        ServiceDangerKind::UnpairDevice => {
                            log::info("service", "Unpairing device...");
                            app.service_mgr.busy_msg = Some("Unpairing device...".into());
                            spawn_pair_action(app.udid.clone(), true, svc_tx.clone());
                        }
                        ServiceDangerKind::Power(act) => {
                            app.service_mgr.busy_msg = Some(format!("Sending power action {:?}...", act));
                            spawn_power_action(app.udid.clone(), act, svc_tx.clone());
                        }
                        ServiceDangerKind::IpswFlash {
                            ipsw_path,
                            erase,
                            version,
                        } => {
                            let mode = if erase { "Clean Restore" } else { "Update" };
                            app.service_mgr.busy_msg =
                                Some(format!("Running iOS {version} {mode}..."));
                            spawn_ipsw_flash_action(
                                app.udid.clone(),
                                ipsw_path,
                                erase,
                                svc_tx.clone(),
                            );
                        }
                        ServiceDangerKind::MultiIpswFlash {
                            ipsw_path,
                            erase,
                            version,
                        } => {
                            let mode = if erase { "Clean Restore" } else { "Update" };
                            app.service_mgr.busy_msg =
                                Some(format!("Running parallel multi-device iOS {version} {mode}..."));
                            spawn_multi_ipsw_flash_action(ipsw_path, erase, svc_tx.clone());
                        }
                    }
                } else {
                    let msg = format!(
                        "Invalid confirmation word (expected: {}) — action cancelled.",
                        modal.required_word
                    );
                    log::warn("service", &msg);
                    app.status = msg;
                }
            }
            KeyCode::Backspace => {
                modal.typed.pop();
                app.service_mgr.danger_modal = Some(modal);
            }
            KeyCode::Char(c) => {
                modal.typed.push(c);
                app.service_mgr.danger_modal = Some(modal);
            }
            _ => {
                app.service_mgr.danger_modal = Some(modal);
            }
        }
        return true;
    }

    if let Some((kind, mut val)) = app.service_mgr.text_prompt.take() {
        match code {
            KeyCode::Esc => {}
            KeyCode::Enter => match kind {
                ServiceTextPromptKind::BackupSearch => {
                    let q = val.trim().to_string();
                    if !q.is_empty() {
                        app.service_mgr.busy_msg = Some(format!("Searching backup for '{q}'..."));
                        spawn_backup_search_action(q, svc_tx.clone());
                    }
                }
                ServiceTextPromptKind::BackupPerson => {
                    let p = val.trim().to_string();
                    if !p.is_empty() {
                        app.service_mgr.busy_msg = Some(format!("Exporting timeline for '{p}'..."));
                        spawn_backup_person_export_action(p, svc_tx.clone());
                    }
                }
                ServiceTextPromptKind::BackupFilesLike => {
                    let spec = val.trim().to_string();
                    app.service_mgr.busy_msg = Some("Searching Manifest.db files...".into());
                    spawn_backup_files_search_action(
                        app.udid.clone(),
                        app.service_mgr.backup_password.clone(),
                        spec,
                        svc_tx.clone(),
                    );
                }
                ServiceTextPromptKind::BackupReplaceOrDelete => {
                    let spec = val.trim().to_string();
                    if !spec.is_empty() {
                        app.service_mgr.busy_msg = Some("Updating backup file & Manifest.db...".into());
                        spawn_backup_replace_or_delete_action(
                            app.udid.clone(),
                            app.service_mgr.backup_password.clone(),
                            spec,
                            svc_tx.clone(),
                        );
                    }
                }
                ServiceTextPromptKind::PairingPushBundle => {
                    let b = val.trim().to_string();
                    app.service_mgr.busy_msg = Some(if b.is_empty() {
                        "Listing pairing target apps...".into()
                    } else {
                        format!("Pushing pairing file to {b}...")
                    });
                    spawn_pairing_push_or_list_action(app.udid.clone(), b, svc_tx.clone());
                }
            },
            KeyCode::Backspace => {
                val.pop();
                app.service_mgr.text_prompt = Some((kind, val));
            }
            KeyCode::Char(c) => {
                val.push(c);
                app.service_mgr.text_prompt = Some((kind, val));
            }
            _ => {
                app.service_mgr.text_prompt = Some((kind, val));
            }
        }
        return true;
    }

    if let Some(ref mut sel) = app.service_mgr.backup_selective_prompt {
        match code {
            KeyCode::Esc => {
                app.service_mgr.backup_selective_prompt = None;
            }
            KeyCode::Enter => {
                let spec = sel.trim().to_string();
                app.service_mgr.backup_selective_prompt = None;
                if spec.is_empty() {
                    app.status = "Selective backup cancelled (empty category list).".into();
                } else {
                    app.service_mgr.busy_msg =
                        Some(format!("Running selective backup (--only {spec})..."));
                    spawn_selective_backup_action(app.udid.clone(), spec, svc_tx.clone());
                }
            }
            KeyCode::Backspace => {
                sel.pop();
            }
            KeyCode::Char(c) => {
                sel.push(c);
            }
            _ => {}
        }
        return true;
    }

    if let Some(ref mut pw) = app.service_mgr.backup_password_prompt {
        match code {
            KeyCode::Esc => {
                app.service_mgr.backup_password_prompt = None;
                app.service_mgr.pending_backup_export = None;
            }
            KeyCode::Enter => {
                let val = pw.trim().to_string();
                app.service_mgr.backup_password_prompt = None;
                app.service_mgr.backup_password = if val.is_empty() { None } else { Some(val) };
                app.service_mgr.backup_password_checked = true;
                if let Some((label, cat, exp_opt)) = app.service_mgr.pending_backup_export.take() {
                    app.service_mgr.busy_msg = Some(format!("Running: {label}..."));
                    spawn_backup_category_export(
                        app.udid.clone(),
                        cat,
                        exp_opt,
                        app.service_mgr.backup_password.clone(),
                        svc_tx.clone(),
                    );
                }
            }
            KeyCode::Backspace => {
                pw.pop();
            }
            KeyCode::Char(c) => {
                pw.push(c);
            }
            _ => {}
        }
        return true;
    }

    if let Some(cancel) = &app.service_mgr.firmware_dl_cancel
        && matches!(code, KeyCode::Char('c') | KeyCode::Esc)
    {
        cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        app.service_mgr.firmware_dl_status = Some("Cancelling download...".into());
        return true;
    }

    match code {
        KeyCode::Char('b') | KeyCode::Backspace => {
            app.service_mgr.focus_sidebar = true;
            true
        }
        KeyCode::Down | KeyCode::Char('j') | KeyCode::PageDown => {
            if app.sidebar_idx == 4 {
                let n = BACKUP_MENU_ITEMS.len();
                app.service_mgr.backup_idx = (app.service_mgr.backup_idx + 1) % n;
            } else if app.sidebar_idx == 5 {
                let n = app.service_mgr.firmware_releases.len();
                if n > 0 {
                    app.service_mgr.firmware_idx = (app.service_mgr.firmware_idx + 1) % n;
                }
            } else {
                app.service_mgr.scroll = app.service_mgr.scroll.saturating_add(1);
            }
            true
        }
        KeyCode::Up | KeyCode::Char('k') | KeyCode::PageUp => {
            if app.sidebar_idx == 4 {
                let n = BACKUP_MENU_ITEMS.len();
                app.service_mgr.backup_idx = if app.service_mgr.backup_idx == 0 {
                    n - 1
                } else {
                    app.service_mgr.backup_idx - 1
                };
            } else if app.sidebar_idx == 5 {
                let n = app.service_mgr.firmware_releases.len();
                if n > 0 {
                    app.service_mgr.firmware_idx = if app.service_mgr.firmware_idx == 0 {
                        n - 1
                    } else {
                        app.service_mgr.firmware_idx - 1
                    };
                }
            } else {
                app.service_mgr.scroll = app.service_mgr.scroll.saturating_sub(1);
            }
            true
        }
        KeyCode::Char('p') if app.sidebar_idx == 4 => {
            app.service_mgr.backup_password_prompt = Some(String::new());
            true
        }
        KeyCode::Char('e') | KeyCode::Char('E') if app.sidebar_idx == 4 => {
            let enable = code == KeyCode::Char('e');
            if let Some(pw) = app
                .service_mgr
                .backup_password
                .clone()
                .filter(|s| !s.is_empty())
            {
                app.service_mgr.busy_msg = Some(format!(
                    "Turning backup encryption {}...",
                    if enable { "ON" } else { "OFF" }
                ));
                spawn_backup_encryption(app.udid.clone(), enable, pw, svc_tx.clone());
            } else {
                app.service_mgr.backup_password_prompt = Some(String::new());
                app.status = "Enter backup password first (Enter), then press e / E.".into();
            }
            true
        }
        KeyCode::Enter if app.sidebar_idx == 4 => {
            if let Some(&(label, cat_opt, exp_opt)) =
                BACKUP_MENU_ITEMS.get(app.service_mgr.backup_idx)
            {
                if label.starts_with("♻️") {
                    if !app.service_mgr.backup_ready {
                        app.status = "Create a backup first (row 1)!".into();
                        return true;
                    }
                    app.service_mgr.danger_modal = Some(ServiceDangerModal {
                        kind: ServiceDangerKind::RestoreBackup,
                        required_word: "RESTORE",
                        typed: String::new(),
                        warning: "WARNING! Full backup will be restored to your iPhone (overwrites current data)!".into(),
                    });
                    return true;
                }
                if label.starts_with("⚠️") {
                    app.service_mgr.danger_modal = Some(ServiceDangerModal {
                        kind: ServiceDangerKind::EraseDevice,
                        required_word: "ERASE",
                        typed: String::new(),
                        warning: "WARNING! Factory reset (Erase All Content & Settings): ALL data on the iPhone will be erased!".into(),
                    });
                    return true;
                }
                if cat_opt.is_some() && !app.service_mgr.backup_ready {
                    app.status = "Create a backup first (row 1: Incremental Backup)!".into();
                    return true;
                }
                if let Some(cat) = cat_opt {
                    if app.service_mgr.backup_password.is_none()
                        && !app.service_mgr.backup_password_checked
                    {
                        app.service_mgr.pending_backup_export = Some((label, cat, exp_opt));
                        app.service_mgr.backup_password_prompt = Some(String::new());
                        return true;
                    }
                    app.service_mgr.busy_msg = Some(format!("Running: {label}..."));
                    spawn_backup_category_export(
                        app.udid.clone(),
                        cat,
                        exp_opt,
                        app.service_mgr.backup_password.clone(),
                        svc_tx.clone(),
                    );
                } else if label.starts_with("🎯") {
                    app.service_mgr.backup_selective_prompt =
                        Some("sms,contacts,calls,notes".to_string());
                } else if label.starts_with("✅") {
                    app.service_mgr.busy_msg = Some("Verifying backup integrity (blobs + SHA-1 + orphans)...".into());
                    spawn_backup_verify_action(
                        app.udid.clone(),
                        app.service_mgr.backup_password.clone(),
                        svc_tx.clone(),
                    );
                } else if label.starts_with("📊") {
                    app.service_mgr.text_prompt =
                        Some((ServiceTextPromptKind::BackupFilesLike, String::new()));
                } else if label.starts_with("✏️") {
                    app.service_mgr.text_prompt =
                        Some((ServiceTextPromptKind::BackupReplaceOrDelete, String::new()));
                } else if label.starts_with("🔍") {
                    app.service_mgr.text_prompt =
                        Some((ServiceTextPromptKind::BackupSearch, String::new()));
                } else if label.starts_with("👥") {
                    app.service_mgr.busy_msg = Some("Listing merged People...".into());
                    spawn_backup_people_action(svc_tx.clone());
                } else if label.starts_with("🧑") {
                    app.service_mgr.text_prompt =
                        Some((ServiceTextPromptKind::BackupPerson, String::new()));
                } else if label.starts_with("⚖️") {
                    app.service_mgr.busy_msg = Some("Comparing latest snapshot vs live backup...".into());
                    spawn_backup_diff_action(
                        app.udid.clone(),
                        app.service_mgr.backup_password.clone(),
                        svc_tx.clone(),
                    );
                } else if label.starts_with("📸") {
                    app.service_mgr.busy_msg = Some("Creating hardlink-safe backup snapshot...".into());
                    spawn_backup_snapshot_action(app.udid.clone(), svc_tx.clone());
                } else if label.starts_with("⏰") {
                    app.service_mgr.busy_msg = Some("Installing systemd --user daily backup timer...".into());
                    spawn_backup_schedule_action(svc_tx.clone());
                } else {
                    app.service_mgr.busy_msg = Some(format!("Running: {label}..."));
                    spawn_backup_action(app.udid.clone(), svc_tx.clone());
                }
            }
            true
        }
        KeyCode::Char('p') if app.sidebar_idx == 6 => {
            if !app.service_mgr.airplay_running {
                app.service_mgr.airplay_player = match app.service_mgr.airplay_player {
                    litunes_service::AirPlayPlayer::Gstreamer => litunes_service::AirPlayPlayer::Ffplay,
                    litunes_service::AirPlayPlayer::Ffplay => litunes_service::AirPlayPlayer::Gstreamer,
                };
            } else {
                app.status = "Stop AirPlay first before switching player.".into();
            }
            true
        }
        KeyCode::Enter | KeyCode::Char('s') if app.sidebar_idx == 6 => {
            if app.service_mgr.airplay_running || app.service_mgr.airplay_handle.is_some() {
                if let Some(mut handle) = app.service_mgr.airplay_handle.take() {
                    handle.signal_stop();
                }
                app.service_mgr.airplay_running = false;
                app.status = "Stopping AirPlay receiver...".into();
            } else {
                app.service_mgr.busy_msg = Some("Starting AirPlay receiver...".into());
                spawn_airplay_start(app.service_mgr.airplay_player, svc_tx.clone());
            }
            true
        }
        KeyCode::Char('f') | KeyCode::Char('/') if app.sidebar_idx == 5 => {
            app.service_mgr.firmware_model_prompt = Some(app.service_mgr.firmware_model.clone());
            true
        }
        KeyCode::Enter | KeyCode::Char('d') if app.sidebar_idx == 5 => {
            if app.service_mgr.firmware_dl_cancel.is_none()
                && let Some(rel) = app
                    .service_mgr
                    .firmware_releases
                    .get(app.service_mgr.firmware_idx)
                    .cloned()
            {
                let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                app.service_mgr.firmware_dl_cancel = Some(cancel.clone());
                app.service_mgr.firmware_dl_status = Some(format!(
                    "Starting download: iOS {} ({})...",
                    rel.version, rel.buildid
                ));
                spawn_ipsw_download(rel.url, cancel, svc_tx.clone());
            }
            true
        }
        KeyCode::Char('y') if app.sidebar_idx == 5 => {
            if let Some(rel) = app
                .service_mgr
                .firmware_releases
                .get(app.service_mgr.firmware_idx)
            {
                match copy_text_to_clipboard(&rel.url) {
                    Ok(backend) => {
                        let msg = format!(
                            "Copied iOS {} IPSW URL to clipboard ({backend}): {}",
                            rel.version, rel.url
                        );
                        log::info("firmware", &msg);
                        app.status = msg;
                    }
                    Err(e) => {
                        let msg = format!("Copy URL failed ({e}) — URL: {}", rel.url);
                        log::warn("firmware", &msg);
                        app.status = msg;
                    }
                }
            } else {
                app.status = "No IPSW release selected.".into();
            }
            true
        }
        KeyCode::Char('A') if app.sidebar_idx == 5 => {
            if let Some(rel) = app
                .service_mgr
                .firmware_releases
                .get(app.service_mgr.firmware_idx)
                .cloned()
            {
                if let Some(local_ipsw) = local_ipsw_path_for_url(&rel.url) {
                    app.service_mgr.danger_modal = Some(ServiceDangerModal {
                        kind: ServiceDangerKind::MultiIpswFlash {
                            ipsw_path: local_ipsw,
                            erase: false,
                            version: rel.version.clone(),
                        },
                        required_word: "MULTI",
                        typed: String::new(),
                        warning: format!(
                            "Parallel multi-device iOS {} update across ALL connected USB devices! Type MULTI to confirm.",
                            rel.version
                        ),
                    });
                } else {
                    app.status = "Download the selected IPSW file first (Enter / d)!".into();
                }
            }
            true
        }
        KeyCode::Char('u') | KeyCode::Char('e') if app.sidebar_idx == 5 => {
            let erase = code == KeyCode::Char('e');
            if let Some(rel) = app
                .service_mgr
                .firmware_releases
                .get(app.service_mgr.firmware_idx)
                .cloned()
            {
                if let Some(local_ipsw) = local_ipsw_path_for_url(&rel.url) {
                    app.service_mgr.danger_modal = Some(ServiceDangerModal {
                        kind: ServiceDangerKind::IpswFlash {
                            ipsw_path: local_ipsw,
                            erase,
                            version: rel.version.clone(),
                        },
                        required_word: if erase { "ERASE" } else { "UPDATE" },
                        typed: String::new(),
                        warning: if erase {
                            format!(
                                "WARNING! Clean reinstall (native idevice restore --erase) with iOS {} — ALL data on the iPhone will be erased!",
                                rel.version
                            )
                        } else {
                            format!(
                                "iOS {} update (native idevice restore, preserving data). Make sure you have a recent backup!",
                                rel.version
                            )
                        },
                    });
                } else {
                    app.status =
                        "Download the selected IPSW file first (Enter / d)!".into();
                }
            }
            true
        }
        KeyCode::Char('r') => {
            if app.sidebar_idx == 5 {
                let model = app.service_mgr.firmware_model.clone();
                app.service_mgr.busy_msg = Some(format!("Refreshing IPSW ({model})..."));
                spawn_ipsw_search(model, svc_tx.clone());
            } else if app.sidebar_idx != 6 {
                app.service_mgr.busy_msg = Some("Refreshing service info...".into());
                spawn_service_load(app.udid.clone(), app.sidebar_idx, svc_tx.clone());
            }
            true
        }
        KeyCode::Char('p') if app.sidebar_idx == 0 => {
            app.service_mgr.busy_msg =
                Some("Pairing device (tap Trust on iPhone if asked)...".into());
            spawn_pair_action(app.udid.clone(), false, svc_tx.clone());
            true
        }
        KeyCode::Char('u') if app.sidebar_idx == 0 => {
            app.service_mgr.danger_modal = Some(ServiceDangerModal {
                kind: ServiceDangerKind::UnpairDevice,
                warning: "Remove this computer's trust pairing record from the iPhone? (You can re-pair via USB anytime.)"
                    .into(),
                required_word: "",
                typed: String::new(),
            });
            true
        }
        KeyCode::Char('w') if app.sidebar_idx == 0 => {
            let next = !app.service_mgr.wifi_sync_enabled.unwrap_or(false);
            app.service_mgr.busy_msg = Some(format!(
                "Setting Wi-Fi Sync {}...",
                if next { "ON" } else { "OFF" }
            ));
            spawn_wifi_sync_toggle(app.udid.clone(), next, svc_tx.clone());
            true
        }
        KeyCode::Char('f') if app.sidebar_idx == 0 => {
            app.service_mgr.busy_msg = Some("Loading full lockdown info, date & profiles...".into());
            spawn_full_info_date_profiles_action(app.udid.clone(), svc_tx.clone());
            true
        }
        KeyCode::Char('x') if app.sidebar_idx == 0 => {
            app.service_mgr.busy_msg = Some("Exporting pairing file (RPPairing / Lockdown)...".into());
            spawn_pairing_export_action(app.udid.clone(), true, svc_tx.clone());
            true
        }
        KeyCode::Char('P') if app.sidebar_idx == 0 => {
            app.service_mgr.text_prompt =
                Some((ServiceTextPromptKind::PairingPushBundle, String::new()));
            true
        }
        KeyCode::Char('R') if app.sidebar_idx == 0 => {
            app.service_mgr.danger_modal = Some(ServiceDangerModal {
                kind: ServiceDangerKind::Power(litunes_service::PowerAction::Restart),
                required_word: "",
                typed: String::new(),
                warning: "Restart the connected iPhone now?".into(),
            });
            true
        }
        KeyCode::Char('S') if app.sidebar_idx == 0 => {
            app.service_mgr.danger_modal = Some(ServiceDangerModal {
                kind: ServiceDangerKind::Power(litunes_service::PowerAction::Shutdown),
                required_word: "SHUTDOWN",
                typed: String::new(),
                warning: "Shut down (power off) the connected iPhone?".into(),
            });
            true
        }
        KeyCode::Char('B') if app.sidebar_idx == 0 => {
            app.service_mgr.danger_modal = Some(ServiceDangerModal {
                kind: ServiceDangerKind::Power(litunes_service::PowerAction::EnterRecovery),
                required_word: "RECOVERY",
                typed: String::new(),
                warning: "Put the connected iPhone into Recovery Mode?".into(),
            });
            true
        }
        KeyCode::Char('D') => {
            app.service_mgr.busy_msg = Some("Running environment doctor...".into());
            spawn_doctor_and_report_action(false, svc_tx.clone());
            true
        }
        KeyCode::Char('G') => {
            app.service_mgr.busy_msg = Some("Saving redacted diagnostic report...".into());
            spawn_doctor_and_report_action(true, svc_tx.clone());
            true
        }
        KeyCode::Char('d') if app.sidebar_idx == 0 => {
            app.service_mgr.busy_msg = Some("Revealing Developer Mode menu...".into());
            spawn_reveal_devmode(app.udid.clone(), svc_tx.clone());
            true
        }
        KeyCode::Char('s') => {
            app.service_mgr.busy_msg = Some("Running AFC Speed Test (8 MB)...".into());
            spawn_speedtest_action(app.udid.clone(), svc_tx.clone());
            true
        }
        KeyCode::Char('m') if app.sidebar_idx == 4 => {
            app.service_mgr.busy_msg = Some("Starting backup...".into());
            spawn_backup_action(app.udid.clone(), svc_tx.clone());
            true
        }
        _ => false,
    }
}

fn handle_icloud_pane_key(
    code: KeyCode,
    app: &mut AppState,
    ic_tx: &mpsc::UnboundedSender<IcloudAsyncMsg>,
) -> bool {
    if let Some(ref mut modal) = app.icloud_mgr.login_modal {
        match code {
            KeyCode::Esc => {
                app.icloud_mgr.login_modal = None;
                app.icloud_mgr.pending_2fa = None;
            }
            KeyCode::Enter => match modal.step.clone() {
                IcloudLoginStep::Email => {
                    if !modal.email.trim().is_empty() {
                        modal.step = IcloudLoginStep::Password;
                    }
                }
                IcloudLoginStep::Password => {
                    if !modal.password.is_empty() {
                        let email = modal.email.trim().to_string();
                        let password = modal.password.clone();
                        app.icloud_mgr.busy_msg = Some(format!("Signing in to iCloud ({email})..."));
                        spawn_icloud_login_start(email, password, ic_tx.clone());
                    }
                }
                IcloudLoginStep::TwoFactorCode { .. } => {
                    let entered = modal.code.trim().to_string();
                    if entered.is_empty() {
                        return true;
                    }
                    if let Some(pending) = app.icloud_mgr.pending_2fa.take() {
                        let lower = entered.to_ascii_lowercase();
                        if lower == "sms" || lower.starts_with("sms ") {
                            let idx = lower
                                .strip_prefix("sms")
                                .and_then(|s| s.trim().parse::<usize>().ok())
                                .unwrap_or(1);
                            app.icloud_mgr.busy_msg = Some("Requesting SMS 2FA code...".into());
                            spawn_icloud_login_sms(pending, idx, ic_tx.clone());
                        } else {
                            app.icloud_mgr.busy_msg = Some("Verifying iCloud 2FA code...".into());
                            spawn_icloud_login_verify(pending, entered, ic_tx.clone());
                        }
                    }
                }
            },
            KeyCode::Backspace => match modal.step {
                IcloudLoginStep::Email => {
                    modal.email.pop();
                }
                IcloudLoginStep::Password => {
                    modal.password.pop();
                }
                IcloudLoginStep::TwoFactorCode { .. } => {
                    modal.code.pop();
                }
            },
            KeyCode::Char(c) => match modal.step {
                IcloudLoginStep::Email => modal.email.push(c),
                IcloudLoginStep::Password => modal.password.push(c),
                IcloudLoginStep::TwoFactorCode { .. } => modal.code.push(c),
            },
            _ => {}
        }
        return true;
    }

    if app.icloud_mgr.focus_sidebar {
        match code {
            KeyCode::Down | KeyCode::Char('j') => {
                app.move_sidebar(1);
                app.icloud_mgr.scroll = 0;
                return true;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                app.move_sidebar(-1);
                app.icloud_mgr.scroll = 0;
                return true;
            }
            KeyCode::Enter => {
                app.icloud_mgr.focus_sidebar = false;
                app.icloud_mgr.busy_msg = Some("Fetching iCloud data...".into());
                spawn_icloud_load(app.sidebar_idx, false, ic_tx.clone());
                return true;
            }
            KeyCode::Char('l') | KeyCode::Char('L') => {
                let prefill = litunes_icloud::status().apple_id.unwrap_or_default();
                app.icloud_mgr.login_modal = Some(IcloudLoginModal {
                    step: IcloudLoginStep::Email,
                    email: prefill,
                    password: String::new(),
                    code: String::new(),
                });
                return true;
            }
            KeyCode::Char('o') | KeyCode::Char('O') => {
                app.icloud_mgr.busy_msg = Some("Signing out of iCloud...".into());
                spawn_icloud_logout(ic_tx.clone());
                return true;
            }
            _ => return false,
        }
    }

    if let Some(mut modal) = app.icloud_mgr.upload_target_modal.take() {
        if let Some(ref mut buf) = modal.custom_input {
            match code {
                KeyCode::Esc => {
                    modal.custom_input = None;
                    app.icloud_mgr.upload_target_modal = Some(modal);
                }
                KeyCode::Enter => {
                    let remote = if buf.trim().is_empty() {
                        app.icloud_mgr.drive_path.clone()
                    } else if buf.trim().starts_with('/') {
                        buf.trim().to_string()
                    } else if app.icloud_mgr.drive_path == "/" {
                        format!("/{}", buf.trim())
                    } else {
                        format!("{}/{}", app.icloud_mgr.drive_path, buf.trim())
                    };
                    app.icloud_mgr.busy_msg = Some(format!(
                        "Uploading to iCloud Drive ({remote}): {} items...",
                        modal.paths.len()
                    ));
                    spawn_drive_upload(modal.paths, remote, ic_tx.clone());
                }
                KeyCode::Backspace => {
                    buf.pop();
                    app.icloud_mgr.upload_target_modal = Some(modal);
                }
                KeyCode::Char(c) => {
                    buf.push(c);
                    app.icloud_mgr.upload_target_modal = Some(modal);
                }
                _ => {
                    app.icloud_mgr.upload_target_modal = Some(modal);
                }
            }
            return true;
        }

        match code {
            KeyCode::Esc => {}
            KeyCode::Down | KeyCode::Char('j') if !modal.options.is_empty() => {
                modal.selected_idx = (modal.selected_idx + 1) % modal.options.len();
                app.icloud_mgr.upload_target_modal = Some(modal);
            }
            KeyCode::Up | KeyCode::Char('k') if !modal.options.is_empty() => {
                modal.selected_idx = if modal.selected_idx == 0 {
                    modal.options.len() - 1
                } else {
                    modal.selected_idx - 1
                };
                app.icloud_mgr.upload_target_modal = Some(modal);
            }
            KeyCode::Char('n') => {
                let prefix = if app.icloud_mgr.drive_path == "/" {
                    "/".to_string()
                } else {
                    format!("{}/", app.icloud_mgr.drive_path)
                };
                modal.custom_input = Some(prefix);
                app.icloud_mgr.upload_target_modal = Some(modal);
            }
            KeyCode::Enter => {
                let remote = modal
                    .options
                    .get(modal.selected_idx)
                    .cloned()
                    .unwrap_or_else(|| app.icloud_mgr.drive_path.clone());
                app.icloud_mgr.busy_msg = Some(format!(
                    "Uploading to iCloud Drive ({remote}): {} items...",
                    modal.paths.len()
                ));
                spawn_drive_upload(modal.paths, remote, ic_tx.clone());
            }
            _ => {
                app.icloud_mgr.upload_target_modal = Some(modal);
            }
        }
        return true;
    }

    if let Some(target) = app.icloud_mgr.confirm_delete.clone() {
        return match code {
            KeyCode::Enter | KeyCode::Char('y') | KeyCode::Char('Y') => {
                app.icloud_mgr.confirm_delete = None;
                match target {
                    IcloudDeleteTarget::Drive {
                        remote_path,
                        reload_dir,
                        label,
                    } => {
                        app.icloud_mgr.busy_msg = Some(format!("Deleting (iCloud Drive): {label}..."));
                        spawn_drive_delete(remote_path, reload_dir, ic_tx.clone());
                    }
                    IcloudDeleteTarget::Photo { id, filename } => {
                        app.icloud_mgr.busy_msg = Some(format!("Deleting (Photos): {filename}..."));
                        spawn_photo_delete(id, ic_tx.clone());
                    }
                }
                true
            }
            KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('N') => {
                app.icloud_mgr.confirm_delete = None;
                true
            }
            _ => true,
        };
    }

    if (app.sidebar_idx == 2 || app.sidebar_idx == 3) && code == KeyCode::Char('v') {
        app.icloud_mgr.pane = match app.icloud_mgr.pane {
            IcloudViewPane::Cloud => {
                app.icloud_mgr.reload_local_dir();
                IcloudViewPane::Local
            }
            IcloudViewPane::Local => IcloudViewPane::Cloud,
        };
        return true;
    }

    if (app.sidebar_idx == 2 || app.sidebar_idx == 3)
        && app.icloud_mgr.pane == IcloudViewPane::Local
    {
        return match code {
            KeyCode::Char('b') => {
                app.icloud_mgr.focus_sidebar = true;
                true
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::PageDown => {
                let n = app.icloud_mgr.local_entries.len();
                if n > 0 {
                    app.icloud_mgr.local_idx = (app.icloud_mgr.local_idx + 1) % n;
                }
                true
            }
            KeyCode::Up | KeyCode::Char('k') | KeyCode::PageUp => {
                let n = app.icloud_mgr.local_entries.len();
                if n > 0 {
                    app.icloud_mgr.local_idx = if app.icloud_mgr.local_idx == 0 {
                        n - 1
                    } else {
                        app.icloud_mgr.local_idx - 1
                    };
                }
                true
            }
            KeyCode::Char(' ') => {
                app.icloud_mgr.toggle_local_select();
                true
            }
            KeyCode::Char('a') => {
                app.icloud_mgr.toggle_local_select_all();
                true
            }
            KeyCode::Enter => {
                if let Some(ent) = app
                    .icloud_mgr
                    .local_entries
                    .get(app.icloud_mgr.local_idx)
                    .cloned()
                {
                    if ent.is_dir {
                        app.icloud_mgr.local_dir = ent.path;
                        app.icloud_mgr.local_idx = 0;
                        app.icloud_mgr.reload_local_dir();
                    } else {
                        app.icloud_mgr.toggle_local_select();
                    }
                }
                true
            }
            KeyCode::Backspace | KeyCode::Left => {
                if let Some(parent) = app.icloud_mgr.local_dir.parent() {
                    app.icloud_mgr.local_dir = parent.to_path_buf();
                    app.icloud_mgr.local_idx = 0;
                    app.icloud_mgr.reload_local_dir();
                } else if code == KeyCode::Backspace {
                    app.icloud_mgr.focus_sidebar = true;
                }
                true
            }
            KeyCode::Char('r') => {
                app.icloud_mgr.reload_local_dir();
                true
            }
            KeyCode::Char('u') | KeyCode::Char('s') => {
                let paths = app.icloud_mgr.selected_or_current_local_paths();
                if paths.is_empty() {
                    app.status = "Select at least one file or folder!".into();
                } else if app.sidebar_idx == 2 {
                    let mut options = vec![app.icloud_mgr.drive_path.clone()];
                    if app.icloud_mgr.drive_path != "/" {
                        options.push("/".into());
                    }
                    for ent in &app.icloud_mgr.drive_entries {
                        if ent.kind == "folder" || ent.kind == "app_library" {
                            let full = if app.icloud_mgr.drive_path == "/" {
                                format!("/{}", ent.name)
                            } else {
                                format!("{}/{}", app.icloud_mgr.drive_path, ent.name)
                            };
                            if !options.contains(&full) {
                                options.push(full);
                            }
                        }
                    }
                    app.icloud_mgr.upload_target_modal = Some(DriveUploadTargetModal {
                        paths,
                        options,
                        selected_idx: 0,
                        custom_input: None,
                    });
                } else {
                    app.icloud_mgr.busy_msg =
                        Some(format!("Uploading to iCloud Photos: {} items...", paths.len()));
                    spawn_photos_upload(paths, ic_tx.clone());
                }
                true
            }
            _ => false,
        };
    }

    let parent_drive_path = |cur: &str| -> String {
        let trimmed = cur.trim_end_matches('/');
        match trimmed.rfind('/') {
            Some(0) | None => "/".into(),
            Some(pos) => trimmed[..pos].to_string(),
        }
    };

    match code {
        KeyCode::Char('b') => {
            app.icloud_mgr.focus_sidebar = true;
            true
        }
        KeyCode::Backspace | KeyCode::Left if app.sidebar_idx == 2 => {
            if app.icloud_mgr.drive_path != "/" {
                let p = parent_drive_path(&app.icloud_mgr.drive_path);
                app.icloud_mgr.busy_msg = Some(format!("Loading folder: {p}..."));
                spawn_drive_ls(p, ic_tx.clone());
            } else if code == KeyCode::Backspace {
                app.icloud_mgr.focus_sidebar = true;
            }
            true
        }
        KeyCode::Backspace => {
            app.icloud_mgr.focus_sidebar = true;
            true
        }
        KeyCode::Down | KeyCode::Char('j') | KeyCode::PageDown => {
            if app.sidebar_idx == 1 {
                let n = app
                    .icloud_mgr
                    .fetch_report
                    .as_ref()
                    .map_or(0, |r| r.devices.len());
                if n > 0 {
                    app.icloud_mgr.device_idx = (app.icloud_mgr.device_idx + 1) % n;
                }
            } else if app.sidebar_idx == 2 {
                let has_parent = usize::from(app.icloud_mgr.drive_path != "/");
                let total = has_parent + app.icloud_mgr.drive_entries.len();
                if total > 0 {
                    app.icloud_mgr.drive_idx = (app.icloud_mgr.drive_idx + 1) % total;
                }
            } else if app.sidebar_idx == 3 {
                let n = app.icloud_mgr.photos.len();
                if n > 0 {
                    app.icloud_mgr.photo_idx = (app.icloud_mgr.photo_idx + 1) % n;
                }
            } else {
                app.icloud_mgr.scroll = app.icloud_mgr.scroll.saturating_add(1);
            }
            true
        }
        KeyCode::Up | KeyCode::Char('k') | KeyCode::PageUp => {
            if app.sidebar_idx == 1 {
                let n = app
                    .icloud_mgr
                    .fetch_report
                    .as_ref()
                    .map_or(0, |r| r.devices.len());
                if n > 0 {
                    app.icloud_mgr.device_idx = if app.icloud_mgr.device_idx == 0 {
                        n - 1
                    } else {
                        app.icloud_mgr.device_idx - 1
                    };
                }
            } else if app.sidebar_idx == 2 {
                let has_parent = usize::from(app.icloud_mgr.drive_path != "/");
                let total = has_parent + app.icloud_mgr.drive_entries.len();
                if total > 0 {
                    app.icloud_mgr.drive_idx = if app.icloud_mgr.drive_idx == 0 {
                        total - 1
                    } else {
                        app.icloud_mgr.drive_idx - 1
                    };
                }
            } else if app.sidebar_idx == 3 {
                let n = app.icloud_mgr.photos.len();
                if n > 0 {
                    app.icloud_mgr.photo_idx = if app.icloud_mgr.photo_idx == 0 {
                        n - 1
                    } else {
                        app.icloud_mgr.photo_idx - 1
                    };
                }
            } else {
                app.icloud_mgr.scroll = app.icloud_mgr.scroll.saturating_sub(1);
            }
            true
        }
        KeyCode::Enter if app.sidebar_idx == 2 => {
            let has_parent = app.icloud_mgr.drive_path != "/";
            if has_parent && app.icloud_mgr.drive_idx == 0 {
                let p = parent_drive_path(&app.icloud_mgr.drive_path);
                app.icloud_mgr.busy_msg = Some(format!("Loading folder: {p}..."));
                spawn_drive_ls(p, ic_tx.clone());
            } else {
                let entry_idx = app
                    .icloud_mgr
                    .drive_idx
                    .saturating_sub(usize::from(has_parent));
                if let Some(entry) = app.icloud_mgr.drive_entries.get(entry_idx).cloned() {
                    let next_path = if app.icloud_mgr.drive_path == "/" {
                        format!("/{}", entry.name)
                    } else {
                        format!("{}/{}", app.icloud_mgr.drive_path, entry.name)
                    };
                    if entry.kind == "folder" || entry.kind == "app_library" {
                        app.icloud_mgr.busy_msg = Some(format!("Loading folder: {next_path}..."));
                        spawn_drive_ls(next_path, ic_tx.clone());
                    } else {
                        app.icloud_mgr.busy_msg =
                            Some(format!("Downloading & opening: {}...", entry.name));
                        spawn_drive_open(next_path, entry.name, ic_tx.clone());
                    }
                }
            }
            true
        }
        KeyCode::Enter if app.sidebar_idx == 3 => {
            if let Some(p) = app.icloud_mgr.photos.get(app.icloud_mgr.photo_idx).cloned() {
                app.icloud_mgr.busy_msg =
                    Some(format!("Downloading & opening: {}...", p.filename));
                spawn_photo_open(p.id, p.filename, ic_tx.clone());
            }
            true
        }
        KeyCode::Char('l') | KeyCode::Char('L') => {
            let prefill = litunes_icloud::status().apple_id.unwrap_or_default();
            app.icloud_mgr.login_modal = Some(IcloudLoginModal {
                step: IcloudLoginStep::Email,
                email: prefill,
                password: String::new(),
                code: String::new(),
            });
            true
        }
        KeyCode::Char('o') | KeyCode::Char('O') => {
            app.icloud_mgr.busy_msg = Some("Signing out of iCloud...".into());
            spawn_icloud_logout(ic_tx.clone());
            true
        }
        KeyCode::Char('d') if app.sidebar_idx == 2 => {
            let has_parent = app.icloud_mgr.drive_path != "/";
            if !(has_parent && app.icloud_mgr.drive_idx == 0) {
                let entry_idx = app
                    .icloud_mgr
                    .drive_idx
                    .saturating_sub(usize::from(has_parent));
                if let Some(entry) = app.icloud_mgr.drive_entries.get(entry_idx).cloned() {
                    if entry.kind == "folder" || entry.kind == "app_library" {
                        app.status = "Select a file to download from iCloud Drive".into();
                    } else {
                        let remote_path = if app.icloud_mgr.drive_path == "/" {
                            format!("/{}", entry.name)
                        } else {
                            format!("{}/{}", app.icloud_mgr.drive_path, entry.name)
                        };
                        app.icloud_mgr.busy_msg =
                            Some(format!("Downloading from iCloud Drive: {}...", entry.name));
                        spawn_drive_download(remote_path, entry.name, ic_tx.clone());
                    }
                }
            }
            true
        }
        KeyCode::Char('d') if app.sidebar_idx == 3 => {
            if let Some(p) = app.icloud_mgr.photos.get(app.icloud_mgr.photo_idx).cloned() {
                app.icloud_mgr.busy_msg =
                    Some(format!("Downloading from iCloud Photos: {}...", p.filename));
                spawn_photo_download(p.id, p.filename, ic_tx.clone());
            }
            true
        }
        KeyCode::Char('x') | KeyCode::Delete if app.sidebar_idx == 2 => {
            let has_parent = app.icloud_mgr.drive_path != "/";
            if !(has_parent && app.icloud_mgr.drive_idx == 0) {
                let entry_idx = app
                    .icloud_mgr
                    .drive_idx
                    .saturating_sub(usize::from(has_parent));
                if let Some(entry) = app.icloud_mgr.drive_entries.get(entry_idx).cloned() {
                    let remote_path = if app.icloud_mgr.drive_path == "/" {
                        format!("/{}", entry.name)
                    } else {
                        format!("{}/{}", app.icloud_mgr.drive_path, entry.name)
                    };
                    app.icloud_mgr.confirm_delete = Some(IcloudDeleteTarget::Drive {
                        remote_path,
                        reload_dir: app.icloud_mgr.drive_path.clone(),
                        label: entry.name,
                    });
                }
            }
            true
        }
        KeyCode::Char('x') | KeyCode::Delete if app.sidebar_idx == 3 => {
            if let Some(p) = app.icloud_mgr.photos.get(app.icloud_mgr.photo_idx).cloned() {
                app.icloud_mgr.confirm_delete = Some(IcloudDeleteTarget::Photo {
                    id: p.id,
                    filename: p.filename,
                });
            }
            true
        }
        KeyCode::Char('r') => {
            if app.sidebar_idx == 2 {
                let p = app.icloud_mgr.drive_path.clone();
                app.icloud_mgr.busy_msg = Some(format!("Refreshing iCloud Drive ({p})..."));
                spawn_drive_ls(p, ic_tx.clone());
            } else {
                app.icloud_mgr.busy_msg = Some("Refreshing iCloud...".into());
                spawn_icloud_load(app.sidebar_idx, app.sidebar_idx == 1, ic_tx.clone());
            }
            true
        }
        KeyCode::Char('p') if app.sidebar_idx == 1 => {
            app.icloud_mgr.busy_msg = Some("Sending Find My sound...".into());
            spawn_icloud_sound(app.icloud_mgr.device_idx, ic_tx.clone());
            true
        }
        _ => false,
    }
}

fn ensure_apps_submenu_loaded(app: &mut AppState, apps_tx: &mpsc::UnboundedSender<AppsAsyncMsg>) {
    match app.sidebar_idx {
        0 if app.apps_mgr.installed.is_empty() => {
            app.apps_mgr.busy_msg = Some("Loading installed apps...".into());
            spawn_load_installed(app.udid.clone(), app.apps_mgr.filter, apps_tx.clone());
        }
        1 => {
            app.apps_mgr.reload_ipa_dir();
        }
        3 if app.apps_mgr.purchased.is_empty() => {
            app.apps_mgr.busy_msg = Some("Loading purchased apps...".into());
            spawn_load_purchases(apps_tx.clone());
        }
        _ => {}
    }
}

fn handle_apps_modal_key(
    code: KeyCode,
    app: &mut AppState,
    apps_tx: &mpsc::UnboundedSender<AppsAsyncMsg>,
) -> bool {
    match &mut app.apps_mgr.modal {
        AppsModal::None => false,
        AppsModal::ConfirmUninstall { app: target_app } => {
            match code {
                KeyCode::Char('n') | KeyCode::Esc => app.apps_mgr.modal = AppsModal::None,
                KeyCode::Char('y') | KeyCode::Enter => {
                    let bid = target_app.bundle_id.clone();
                    app.apps_mgr.modal = AppsModal::None;
                    app.apps_mgr.busy_msg = Some(format!("Deleting: {bid}..."));
                    spawn_uninstall(app.udid.clone(), bid, apps_tx.clone());
                }
                _ => {}
            }
            true
        }
        AppsModal::ConfirmDocDelete { bundle_id, item } => {
            match code {
                KeyCode::Char('n') | KeyCode::Esc => app.apps_mgr.modal = AppsModal::None,
                KeyCode::Char('y') | KeyCode::Enter => {
                    let bid = bundle_id.clone();
                    let it = item.clone();
                    let dir = app.apps_mgr.active_dir.clone();
                    app.apps_mgr.modal = AppsModal::None;
                    app.apps_mgr.busy_msg = Some(format!("Deleting: {}...", it.title));
                    spawn_doc_delete(app.udid.clone(), bid, dir, it, apps_tx.clone());
                }
                _ => {}
            }
            true
        }
        AppsModal::InputPrompt { value, kind, .. } => {
            match code {
                KeyCode::Esc => app.apps_mgr.modal = AppsModal::None,
                KeyCode::Backspace => {
                    value.pop();
                }
                KeyCode::Char(c) => {
                    value.push(c);
                }
                KeyCode::Enter => {
                    let val = value.trim().to_string();
                    let k = kind.clone();
                    app.apps_mgr.modal = AppsModal::None;
                    if val.is_empty() {
                        return true;
                    }
                    match k {
                        InputPromptKind::StoreSearch => {
                            app.apps_mgr.store_query = val.clone();
                            app.apps_mgr.busy_msg = Some(format!("Searching: {val}..."));
                            spawn_store_search(val, apps_tx.clone());
                        }
                        InputPromptKind::UploadAppDoc { bundle_id } => {
                            let path = std::path::PathBuf::from(&val);
                            if !path.is_file() {
                                app.status = format!("File not found: {}", path.display());
                            } else {
                                let dir = app.apps_mgr.active_dir.clone();
                                app.apps_mgr.busy_msg = Some(format!("Uploading: {}...", path.display()));
                                spawn_doc_upload(app.udid.clone(), bundle_id, dir, path, apps_tx.clone());
                            }
                        }
                    }
                }
                _ => {}
            }
            true
        }
        AppsModal::StoreLogin {
            step,
            email,
            password,
            code: auth_code,
        } => {
            match code {
                KeyCode::Esc => app.apps_mgr.modal = AppsModal::None,
                KeyCode::Enter => match step {
                    StoreLoginStep::Email => {
                        if !email.trim().is_empty() {
                            *step = StoreLoginStep::Password;
                        }
                    }
                    StoreLoginStep::Password => {
                        if !password.is_empty() {
                            let e = email.trim().to_string();
                            let p = password.clone();
                            app.apps_mgr.busy_msg = Some(format!("Signing in to App Store ({e})..."));
                            spawn_store_login(e, p, None, apps_tx.clone());
                        }
                    }
                    StoreLoginStep::TwoFactorCode => {
                        let c = auth_code.trim().to_string();
                        if !c.is_empty() {
                            let e = email.trim().to_string();
                            let p = password.clone();
                            app.apps_mgr.busy_msg = Some("Verifying App Store 2FA code...".into());
                            spawn_store_login(e, p, Some(c), apps_tx.clone());
                        }
                    }
                },
                KeyCode::Backspace => match step {
                    StoreLoginStep::Email => {
                        email.pop();
                    }
                    StoreLoginStep::Password => {
                        password.pop();
                    }
                    StoreLoginStep::TwoFactorCode => {
                        auth_code.pop();
                    }
                },
                KeyCode::Char(c) => match step {
                    StoreLoginStep::Email => email.push(c),
                    StoreLoginStep::Password => password.push(c),
                    StoreLoginStep::TwoFactorCode => auth_code.push(c),
                },
                _ => {}
            }
            true
        }
    }
}

fn handle_apps_pane_key(
    code: KeyCode,
    app: &mut AppState,
    apps_tx: &mpsc::UnboundedSender<AppsAsyncMsg>,
) -> bool {
    if app.apps_mgr.focus_sidebar {
        match code {
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Char(']') => {
                app.move_sidebar(1);
                ensure_apps_submenu_loaded(app, apps_tx);
                return true;
            }
            KeyCode::Up | KeyCode::Char('k') | KeyCode::Char('[') => {
                app.move_sidebar(-1);
                ensure_apps_submenu_loaded(app, apps_tx);
                return true;
            }
            KeyCode::Enter => {
                app.apps_mgr.focus_sidebar = false;
                ensure_apps_submenu_loaded(app, apps_tx);
                return true;
            }
            KeyCode::Char('l') | KeyCode::Char('L') => {
                let prefill = litunes_icloud::status().apple_id.unwrap_or_default();
                app.apps_mgr.modal = AppsModal::StoreLogin {
                    step: StoreLoginStep::Email,
                    email: prefill,
                    password: String::new(),
                    code: String::new(),
                };
                return true;
            }
            KeyCode::Char('o') | KeyCode::Char('O') => {
                app.apps_mgr.busy_msg = Some("Signing out of App Store...".into());
                spawn_store_logout(apps_tx.clone());
                return true;
            }
            _ => return false,
        }
    }

    match code {
        KeyCode::Char('b') => {
            app.apps_mgr.focus_sidebar = true;
            true
        }
        KeyCode::Backspace if matches!(app.sidebar_idx, 0 | 2 | 3) => {
            app.apps_mgr.focus_sidebar = true;
            true
        }
        KeyCode::Char('[') => {
            app.move_sidebar(-1);
            ensure_apps_submenu_loaded(app, apps_tx);
            true
        }
        KeyCode::Char(']') => {
            app.move_sidebar(1);
            ensure_apps_submenu_loaded(app, apps_tx);
            true
        }
        KeyCode::Down | KeyCode::Char('j') | KeyCode::PageDown => {
            app.apps_mgr.move_list(app.sidebar_idx, 1);
            true
        }
        KeyCode::Up | KeyCode::Char('k') | KeyCode::PageUp => {
            app.apps_mgr.move_list(app.sidebar_idx, -1);
            true
        }
        KeyCode::Char('r') => {
            match app.sidebar_idx {
                0 => {
                    app.apps_mgr.busy_msg = Some("Refreshing apps...".into());
                    spawn_load_installed(app.udid.clone(), app.apps_mgr.filter, apps_tx.clone());
                }
                1 => {
                    app.apps_mgr.reload_ipa_dir();
                    app.status = "IPA folder refreshed".into();
                }
                3 => {
                    app.apps_mgr.busy_msg = Some("Refreshing purchased apps...".into());
                    spawn_load_purchases(apps_tx.clone());
                }
                _ => {}
            }
            true
        }
        KeyCode::Char('f') if app.sidebar_idx == 0 => {
            app.apps_mgr.cycle_filter();
            app.apps_mgr.busy_msg = Some(format!("Filter: {:?}...", app.apps_mgr.filter));
            spawn_load_installed(app.udid.clone(), app.apps_mgr.filter, apps_tx.clone());
            true
        }
        KeyCode::Char('x') | KeyCode::Delete if app.sidebar_idx == 0 => {
            if let Some(target) = app.apps_mgr.installed.get(app.apps_mgr.installed_idx).cloned() {
                app.apps_mgr.modal = AppsModal::ConfirmUninstall { app: target };
            }
            true
        }
        KeyCode::Enter | KeyCode::Char('i') if app.sidebar_idx == 1 => {
            if let Some(entry) = app.apps_mgr.ipa_entries.get(app.apps_mgr.ipa_idx).cloned() {
                if entry.is_dir {
                    if code == KeyCode::Enter {
                        app.apps_mgr.ipa_dir = entry.path;
                        app.apps_mgr.ipa_idx = 0;
                        app.apps_mgr.reload_ipa_dir();
                    }
                } else {
                    app.apps_mgr.busy_msg = Some(format!("Installing: {}...", entry.name));
                    spawn_install_ipa(app.udid.clone(), entry.path, apps_tx.clone());
                }
            }
            true
        }
        KeyCode::Backspace if app.sidebar_idx == 1 => {
            if let Some(parent) = app.apps_mgr.ipa_dir.parent() {
                app.apps_mgr.ipa_dir = parent.to_path_buf();
                app.apps_mgr.ipa_idx = 0;
                app.apps_mgr.reload_ipa_dir();
            }
            true
        }
        KeyCode::Char('/') | KeyCode::Char('s') if app.sidebar_idx == 2 => {
            app.apps_mgr.modal = AppsModal::InputPrompt {
                title: "App Store Search".into(),
                hint: "Enter app name (e.g. VLC, Spotify):".into(),
                value: app.apps_mgr.store_query.clone(),
                kind: InputPromptKind::StoreSearch,
            };
            true
        }
        KeyCode::Char('a') if app.sidebar_idx == 2 => {
            app.apps_mgr.busy_msg = Some("Checking App Store auth...".into());
            spawn_store_auth_info(apps_tx.clone());
            true
        }
        KeyCode::Char('l') | KeyCode::Char('L') if app.sidebar_idx == 2 || app.sidebar_idx == 3 => {
            let prefill = litunes_icloud::status().apple_id.unwrap_or_default();
            app.apps_mgr.modal = AppsModal::StoreLogin {
                step: StoreLoginStep::Email,
                email: prefill,
                password: String::new(),
                code: String::new(),
            };
            true
        }
        KeyCode::Char('o') | KeyCode::Char('O') if app.sidebar_idx == 2 || app.sidebar_idx == 3 => {
            app.apps_mgr.busy_msg = Some("Signing out of App Store...".into());
            spawn_store_logout(apps_tx.clone());
            true
        }
        KeyCode::Char('d') | KeyCode::Char('i') if app.sidebar_idx == 2 => {
            if let Some(res) = app.apps_mgr.store_results.get(app.apps_mgr.store_idx).cloned() {
                let install_after = code == KeyCode::Char('i');
                app.apps_mgr.busy_msg = Some(format!(
                    "{}: {}...",
                    if install_after { "Download + install" } else { "IPA download" },
                    res.bundle_id
                ));
                spawn_store_download(app.udid.clone(), res.bundle_id, install_after, apps_tx.clone());
            }
            true
        }
        KeyCode::Char('d') | KeyCode::Char('i') if app.sidebar_idx == 3 => {
            if let Some(p) = app.apps_mgr.purchased.get(app.apps_mgr.purchased_idx).cloned() {
                let install_after = code == KeyCode::Char('i');
                app.apps_mgr.busy_msg = Some(format!(
                    "{}: {}...",
                    if install_after { "Download + install" } else { "IPA download" },
                    p.bundle_id
                ));
                spawn_store_download(app.udid.clone(), p.bundle_id, install_after, apps_tx.clone());
            }
            true
        }
        _ => false,
    }
}
