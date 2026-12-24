//! Interactive 2. Service & 4. iCloud panels for `litunes-tui` with sidebar focus switching (`Enter` / `b` / `Backspace`),
//! live async diagnostics (`test-all`, `speedtest`, `cable`, `gallery`, `syslog`, `crashlogs`, `firmware-status`),
//! and live iCloud + Find My (OSM street-level address & map PNG) actions.

use litunes_core::Section;
use litunes_icloud::{
    DriveEntry, DriveListing, IcloudFetchReport, IcloudPhotoEntry, IcloudStorageInfo,
    PendingIcloud2fa, TuiIcloudLoginOutcome, drive_delete, drive_download, drive_list,
    drive_push_paths, fetch_icloud, photo_delete, photo_download, photos_list, photos_push_paths,
    play_findmy_sound, run_subcommand, status as icloud_status, storage_info,
    tui_login_request_sms, tui_login_start, tui_login_verify_2fa, tui_logout,
};
use litunes_service::{
    AirPlayConfig, AirPlayEvent, AirPlayHandle, AirPlayPlayer, CableInfo, GallerySummary,
    IpswRelease, JailbreakStatus, PairCheckReport, PowerAction, SpeedtestReport, TestAllReport,
    afc_speedtest, backup_encryption, capture_syslog, check_jailbreak, crashlogs,
    create_backup_snapshot, delete_backup_manifest_file, diff_backup_snapshots,
    download_ipsw_url_cancellable, erase_device_factory_reset, export_backup_data,
    export_backup_person, export_pairing_file, extract_backup, firmware_apply_multi,
    firmware_status, generate_backup_systemd_units, get_wifi_connections, inspect_backup_dir,
    list_backup_people, list_ipsw_firmwares, list_pairing_target_apps, list_profiles, pair_check,
    pair_device, parse_backup_categories, power_action, preview_wallpaper,
    push_pairing_file_to_app, read_cable_info, read_device_date, read_full_lockdown_info,
    read_gallery_summary, read_icon_layout, replace_backup_manifest_file,
    reveal_developer_mode_menu, run_backup_restore_streaming, run_backup_streaming,
    run_backup_streaming_filtered, run_idevicerestore_streaming, run_test_all,
    search_backup_export, search_backup_manifest_files, search_ipsw_device_catalog,
    set_wifi_connections, start_airplay_receiver, udev_rule, verify_backup_dir,
};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap},
};
use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
};
use tokio::sync::mpsc;

#[derive(Debug)]
pub enum ServiceAsyncMsg {
    PairCheck(Result<PairCheckReport, String>),
    Cable(Result<CableInfo, String>),
    Gallery(Result<GallerySummary, String>),
    TestAll(Result<TestAllReport, String>),
    Speedtest(Result<SpeedtestReport, String>),
    Syslog(Result<Vec<String>, String>),
    Crashlogs(Result<String, String>),
    Springboard(Result<String, String>),
    Firmware {
        model: String,
        status: Result<String, String>,
        releases: Result<Vec<IpswRelease>, String>,
    },
    FirmwareDlProgress {
        downloaded: u64,
        total: u64,
    },
    FirmwareDlDone(Result<String, String>),
    BackupProgress(String),
    ActionText(Result<String, String>),
    AirplayStarted(Result<AirPlayHandle, String>),
    AirplayEvent(AirPlayEvent),
    Jailbreak(Result<JailbreakStatus, String>),
    WifiSync(Result<bool, String>),
}

pub const BACKUP_MENU_ITEMS: [(&str, Option<&str>, Option<&str>); 30] = [
    ("💾 Start Incremental Backup (XDG_DOCUMENTS_DIR/iPhone_Backup)", None, None),
    ("🎯 Selective Streaming Backup (--only sms,contacts,calls,notes...)", None, None),
    ("👤 Contacts (Contacts → VCF + CSV) — Extract + Export", Some("contacts"), Some("contacts")),
    ("💬 Messages (Messages + Recovered → JSON + TXT/CSV/HTML) — Extract + Export", Some("messages"), Some("messages")),
    ("📞 Call History (Calls → CSV/JSON) — Extract + Export", Some("calls"), Some("calls")),
    ("📝 Notes (Notes → TXT/JSON) — Extract + Export", Some("notes"), Some("notes")),
    ("🎙️ Voice Memos (Voice Memos → M4A + CSV/JSON/HTML) — Extract + Export", Some("voicememos"), Some("voicememos")),
    ("💚 WhatsApp (ChatStorage → CSV/JSON) — Extract + Export", Some("whatsapp"), Some("whatsapp")),
    ("🧭 Safari Bookmarks + Reading List — Extract + Export", Some("safari-bookmarks"), Some("safari")),
    ("🕘 Safari History — Extract + Export", Some("safari-history"), Some("safari-history")),
    ("🗂️ Safari Open Tabs — Extract + Export", Some("safari-tabs"), Some("safari-tabs")),
    ("📅 Calendar (Calendar → ICS + CSV) — Extract + Export", Some("calendar"), Some("calendar")),
    ("❤️ Health (Samples → CSV + Apple Health XML) — Extract + Export", Some("health"), Some("health")),
    ("📔 Journal (Moments → MD + JSON) — Extract + Export", Some("journal"), Some("journal")),
    ("🎧 Podcasts (Subscriptions → OPML + CSV + JSON) — Extract + Export", Some("podcasts"), Some("podcasts")),
    ("📚 Books Highlights & Notes — Extract + Export", Some("books-annotations"), Some("books-annotations")),
    ("📄 Preview Documents (PDF/PNG/Files) — Extract + Export", Some("preview-documents"), Some("preview-documents")),
    ("📑 iWork (Pages/Numbers/Keynote → Previews + Text + HTML) — Extract + Export", Some("iwork"), Some("iwork")),
    ("📦 All Categories — Full Extract + Export", Some("all"), Some("all")),
    ("✅ Verify Backup Integrity (Blobs + SHA-1 + Orphans)", None, None),
    ("📊 Largest Backup Files & LIKE Search (Manifest.db)", None, None),
    ("✏️ Replace / Delete File in Backup (Plain & Encrypted)", None, None),
    ("🔍 Search Exported Backup (SMS, WhatsApp, Notes, Contacts, Calls, Safari, Podcasts)", None, None),
    ("👥 People List (Merged SMS + WhatsApp + Calls)", None, None),
    ("🧑 Export Person Timeline (HTML / CSV / JSON)", None, None),
    ("⚖️ Backup Diff (Latest Snapshot vs Live Backup)", None, None),
    ("📸 Create Hardlink-Safe Snapshot (~/Documents/iPhone_Backup_History)", None, None),
    ("⏰ Install systemd --user Daily Backup Timer", None, None),
    ("♻️ Restore Backup (Restore → iPhone)", None, None),
    ("⚠️ Factory Reset (Erase All Content & Settings)", None, None),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceTextPromptKind {
    BackupSearch,
    BackupPerson,
    BackupFilesLike,
    BackupReplaceOrDelete,
    PairingPushBundle,
}

#[derive(Clone, Debug)]
pub enum ServiceDangerKind {
    RestoreBackup,
    EraseDevice,
    UnpairDevice,
    Power(PowerAction),
    IpswFlash {
        ipsw_path: PathBuf,
        erase: bool,
        version: String,
    },
    MultiIpswFlash {
        ipsw_path: PathBuf,
        erase: bool,
        version: String,
    },
}

#[derive(Clone, Debug)]
pub struct ServiceDangerModal {
    pub kind: ServiceDangerKind,
    pub required_word: &'static str,
    pub typed: String,
    pub warning: String,
}

pub struct ServiceUiState {
    pub focus_sidebar: bool,
    pub busy_msg: Option<String>,
    pub scroll: u16,
    pub pair_info: Option<PairCheckReport>,
    pub cable: Option<CableInfo>,
    pub gallery: Option<GallerySummary>,
    pub test_all: Option<TestAllReport>,
    pub speedtest: Option<SpeedtestReport>,
    pub syslog_lines: Vec<String>,
    pub crashlogs_text: Option<String>,
    pub springboard_text: Option<String>,
    pub backup_text: Option<String>,
    pub backup_ready: bool,
    pub backup_idx: usize,
    pub backup_password: Option<String>,
    pub backup_password_checked: bool,
    pub backup_password_prompt: Option<String>,
    pub backup_selective_prompt: Option<String>,
    pub text_prompt: Option<(ServiceTextPromptKind, String)>,
    pub pending_backup_export: Option<(&'static str, &'static str, Option<&'static str>)>,
    pub firmware_model: String,
    pub firmware_status_text: Option<String>,
    pub firmware_releases: Vec<IpswRelease>,
    pub firmware_idx: usize,
    pub firmware_model_prompt: Option<String>,
    pub firmware_dl_cancel: Option<Arc<AtomicBool>>,
    pub firmware_dl_status: Option<String>,
    pub danger_modal: Option<ServiceDangerModal>,
    pub last_action_note: Option<String>,
    pub airplay_handle: Option<AirPlayHandle>,
    pub airplay_running: bool,
    pub airplay_player: AirPlayPlayer,
    pub airplay_logs: Vec<String>,
    pub jailbreak: Option<JailbreakStatus>,
    pub wifi_sync_enabled: Option<bool>,
}

impl ServiceUiState {
    pub fn new() -> Self {
        Self {
            focus_sidebar: true,
            busy_msg: None,
            scroll: 0,
            pair_info: None,
            cable: None,
            gallery: None,
            test_all: None,
            speedtest: None,
            syslog_lines: Vec::new(),
            crashlogs_text: None,
            springboard_text: None,
            backup_text: None,
            backup_ready: find_backup_source_dir(&documents_dir().join("iPhone_Backup"), None)
                .is_some(),
            backup_idx: 0,
            backup_password: None,
            backup_password_checked: false,
            backup_password_prompt: None,
            backup_selective_prompt: None,
            text_prompt: None,
            pending_backup_export: None,
            firmware_model: "iPhone16,2".into(),
            firmware_status_text: None,
            firmware_releases: Vec::new(),
            firmware_idx: 0,
            firmware_model_prompt: None,
            firmware_dl_cancel: None,
            firmware_dl_status: None,
            danger_modal: None,
            last_action_note: None,
            airplay_handle: None,
            airplay_running: false,
            airplay_player: AirPlayPlayer::Gstreamer,
            airplay_logs: Vec::new(),
            jailbreak: None,
            wifi_sync_enabled: None,
        }
    }

    pub fn handle_async(&mut self, msg: ServiceAsyncMsg) -> Option<String> {
        if !matches!(
            msg,
            ServiceAsyncMsg::FirmwareDlProgress { .. }
                | ServiceAsyncMsg::BackupProgress(_)
                | ServiceAsyncMsg::AirplayEvent(_)
        ) {
            self.busy_msg = None;
        }
        match msg {
            ServiceAsyncMsg::PairCheck(Ok(r)) => {
                self.pair_info = Some(r);
                Some("Pairing verified".into())
            }
            ServiceAsyncMsg::PairCheck(Err(e)) => Some(format!("Pair error: {e}")),
            ServiceAsyncMsg::Cable(Ok(c)) => {
                self.cable = Some(c);
                Some("Cable diagnostics complete".into())
            }
            ServiceAsyncMsg::Cable(Err(e)) => Some(format!("Cable error: {e}")),
            ServiceAsyncMsg::Gallery(Ok(g)) => {
                self.gallery = Some(g);
                Some("Gallery summary loaded".into())
            }
            ServiceAsyncMsg::Gallery(Err(e)) => Some(format!("Gallery error: {e}")),
            ServiceAsyncMsg::TestAll(Ok(t)) => {
                let s = format!("test-all: {}/{} OK", t.passed, t.total);
                self.test_all = Some(t);
                Some(s)
            }
            ServiceAsyncMsg::TestAll(Err(e)) => Some(format!("test-all error: {e}")),
            ServiceAsyncMsg::Speedtest(Ok(sp)) => {
                let s = format!("Speedtest: write {:.1} / read {:.1} MiB/s", sp.write_mib_s, sp.read_mib_s);
                self.speedtest = Some(sp);
                Some(s)
            }
            ServiceAsyncMsg::Speedtest(Err(e)) => Some(format!("Speedtest error: {e}")),
            ServiceAsyncMsg::Syslog(Ok(lines)) => {
                let n = lines.len();
                self.syslog_lines = lines;
                Some(format!("Syslog: {n} lines"))
            }
            ServiceAsyncMsg::Syslog(Err(e)) => Some(format!("Syslog error: {e}")),
            ServiceAsyncMsg::Crashlogs(Ok(s)) => {
                self.crashlogs_text = Some(s);
                Some("Crashlogs loaded".into())
            }
            ServiceAsyncMsg::Crashlogs(Err(e)) => Some(format!("Crashlogs error: {e}")),
            ServiceAsyncMsg::Springboard(Ok(s)) => {
                self.springboard_text = Some(s);
                Some("SpringBoard data loaded".into())
            }
            ServiceAsyncMsg::Springboard(Err(e)) => Some(format!("SpringBoard error: {e}")),
            ServiceAsyncMsg::Firmware {
                model,
                status,
                releases,
            } => {
                self.firmware_model = model.clone();
                self.firmware_status_text = Some(status.unwrap_or_else(|e| format!("Error: {e}")));
                match releases {
                    Ok(list) => {
                        let n = list.len();
                        self.firmware_releases = list;
                        self.firmware_idx = 0;
                        Some(format!("IPSW ({model}): {n} signed releases"))
                    }
                    Err(e) => {
                        self.firmware_releases.clear();
                        Some(format!("IPSW search error ({model}): {e}"))
                    }
                }
            }
            ServiceAsyncMsg::FirmwareDlProgress { downloaded, total } => {
                let dl_mb = downloaded as f64 / 1_048_576.0;
                let msg = if total > 0 {
                    let tot_gb = total as f64 / 1_073_741_824.0;
                    let pct = (downloaded as f64 / total as f64) * 100.0;
                    format!("Downloading: {dl_mb:.1} MB / {tot_gb:.2} GB ({pct:.1}%) — [c/Esc: Cancel]")
                } else {
                    format!("Downloading: {dl_mb:.1} MB — [c/Esc: Cancel]")
                };
                self.firmware_dl_status = Some(msg);
                None
            }
            ServiceAsyncMsg::FirmwareDlDone(res) => {
                self.firmware_dl_cancel = None;
                match res {
                    Ok(msg) => {
                        self.firmware_dl_status = Some(msg.clone());
                        Some(msg)
                    }
                    Err(e) => {
                        self.firmware_dl_status = Some(e.clone());
                        Some(e)
                    }
                }
            }
            ServiceAsyncMsg::BackupProgress(line) => {
                self.busy_msg = Some(format!("Backup: {line}"));
                self.backup_text = Some(format!("In progress:\n  {line}"));
                None
            }
            ServiceAsyncMsg::ActionText(Ok(s)) => {
                self.last_action_note = Some(s.clone());
                self.backup_text = Some(s.clone());
                self.backup_ready =
                    find_backup_source_dir(&documents_dir().join("iPhone_Backup"), None).is_some();
                Some(s)
            }
            ServiceAsyncMsg::ActionText(Err(e)) => {
                let s = format!("Error: {e}");
                self.last_action_note = Some(s.clone());
                self.backup_text = Some(s.clone());
                if (s.contains("titkosított") || s.to_lowercase().contains("encrypted"))
                    && self.backup_password.is_none()
                {
                    self.backup_password_prompt = Some(String::new());
                }
                Some(s)
            }
            ServiceAsyncMsg::AirplayStarted(Ok(handle)) => {
                self.airplay_handle = Some(handle);
                self.airplay_running = true;
                Some("AirPlay Mirroring receiver started".into())
            }
            ServiceAsyncMsg::AirplayStarted(Err(e)) => {
                self.airplay_running = false;
                self.airplay_logs.push(format!("Start error: {e}"));
                Some(format!("AirPlay error: {e}"))
            }
            ServiceAsyncMsg::AirplayEvent(ev) => {
                let line = match &ev {
                    AirPlayEvent::Started {
                        port,
                        name,
                        player,
                        mdns_backend,
                    } => {
                        self.airplay_running = true;
                        format!("Listening on 0.0.0.0:{port} ({name}, player={player}, mDNS={mdns_backend})")
                    }
                    AirPlayEvent::ClientConnected { address } => {
                        format!("Client connected: {address}")
                    }
                    AirPlayEvent::ClientInfo {
                        name,
                        model,
                        device_id,
                    } => {
                        format!("Device: {name} ({model}, {device_id})")
                    }
                    AirPlayEvent::VideoStarted => "Video stream started".into(),
                    AirPlayEvent::AudioStarted { codec } => {
                        format!("Audio stream: {codec}")
                    }
                    AirPlayEvent::ResolutionChanged { width, height } => {
                        format!("Resolution: {width}x{height}")
                    }
                    AirPlayEvent::VideoEnded => "Video stream ended".into(),
                    AirPlayEvent::ClientDisconnected { address } => {
                        format!("Client disconnected: {address}")
                    }
                    AirPlayEvent::Error(e) => format!("Error: {e}"),
                    AirPlayEvent::Stopped => {
                        self.airplay_running = false;
                        self.airplay_handle = None;
                        "AirPlay stopped".into()
                    }
                };
                self.airplay_logs.push(line.clone());
                if self.airplay_logs.len() > 200 {
                    self.airplay_logs.remove(0);
                }
                Some(line)
            }
            ServiceAsyncMsg::Jailbreak(Ok(jb)) => {
                let detail = jb.detail.clone();
                self.jailbreak = Some(jb);
                Some(detail)
            }
            ServiceAsyncMsg::Jailbreak(Err(e)) => Some(format!("Jailbreak check error: {e}")),
            ServiceAsyncMsg::WifiSync(Ok(enabled)) => {
                self.wifi_sync_enabled = Some(enabled);
                Some(format!("Wi-Fi Sync: {}", if enabled { "ON" } else { "OFF" }))
            }
            ServiceAsyncMsg::WifiSync(Err(e)) => Some(format!("Wi-Fi Sync error: {e}")),
        }
    }
}

fn documents_dir() -> PathBuf {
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
        .unwrap_or_else(|| home.join(".config"));
    if let Ok(raw) = std::fs::read_to_string(cfg.join("user-dirs.dirs")) {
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
    let en = home.join("Documents");
    if en.is_dir() {
        return en;
    }
    home
}

pub fn spawn_airplay_start(player: AirPlayPlayer, tx: mpsc::UnboundedSender<ServiceAsyncMsg>) {
    tokio::spawn(async move {
        let ev_tx = tx.clone();
        let res = start_airplay_receiver(
            AirPlayConfig {
                name: "LiTunes-AirPlay".to_string(),
                port: 7000,
                player,
            },
            move |ev| {
                let _ = ev_tx.send(ServiceAsyncMsg::AirplayEvent(ev));
            },
        )
        .await
        .map_err(|e| format!("{e:#}"));
        let _ = tx.send(ServiceAsyncMsg::AirplayStarted(res));
    });
}

pub fn spawn_service_load(
    udid: Option<String>,
    sidebar_idx: usize,
    tx: mpsc::UnboundedSender<ServiceAsyncMsg>,
) {
    match sidebar_idx {
        0 => {
            let u1 = udid.clone();
            let tx1 = tx.clone();
            tokio::spawn(async move {
                let res = pair_check(u1.as_deref()).await.map_err(|e| format!("{e:#}"));
                let _ = tx1.send(ServiceAsyncMsg::PairCheck(res));
            });
            let u2 = udid.clone();
            let tx2 = tx.clone();
            tokio::spawn(async move {
                let res = check_jailbreak(u2.as_deref()).await.map_err(|e| format!("{e:#}"));
                let _ = tx2.send(ServiceAsyncMsg::Jailbreak(res));
            });
            let u3 = udid.clone();
            let tx3 = tx.clone();
            tokio::spawn(async move {
                let res = get_wifi_connections(u3.as_deref()).await.map_err(|e| format!("{e:#}"));
                let _ = tx3.send(ServiceAsyncMsg::WifiSync(res));
            });
            tokio::spawn(async move {
                let res = read_cable_info(udid.as_deref()).await.map_err(|e| format!("{e:#}"));
                let _ = tx.send(ServiceAsyncMsg::Cable(res));
            });
        }
        1 => {
            let u1 = udid.clone();
            let tx1 = tx.clone();
            tokio::spawn(async move {
                let res = read_gallery_summary(u1.as_deref()).await.map_err(|e| format!("{e:#}"));
                let _ = tx1.send(ServiceAsyncMsg::Gallery(res));
            });
            tokio::spawn(async move {
                let res = Ok(run_test_all(udid.as_deref()).await);
                let _ = tx.send(ServiceAsyncMsg::TestAll(res));
            });
        }
        2 => {
            tokio::spawn(async move {
                let out_png = std::env::temp_dir().join("litunes_tui_wallpaper.png");
                let prev = preview_wallpaper(udid.as_deref(), litunes_service::PreviewMode::Auto, &out_png).await;
                let lay = read_icon_layout(udid.as_deref()).await;
                let res = match (prev, lay) {
                    (Ok(p), Ok(l)) => Ok(format!(
                        "Wallpaper preview saved: {} ({} B)\nSpringBoard pages: {}",
                        p.output, p.bytes, l.page_count
                    )),
                    (Err(e), _) => Err(format!("{e:#}")),
                    (_, Err(e)) => Err(format!("{e:#}")),
                };
                let _ = tx.send(ServiceAsyncMsg::Springboard(res));
            });
        }
        3 => {
            let u1 = udid.clone();
            let tx1 = tx.clone();
            tokio::spawn(async move {
                let res = capture_syslog(u1.as_deref(), 40, None)
                    .await
                    .map(|s| s.lines)
                    .map_err(|e| format!("{e:#}"));
                let _ = tx1.send(ServiceAsyncMsg::Syslog(res));
            });
            tokio::spawn(async move {
                let res = crashlogs(udid.as_deref(), None)
                    .await
                    .map(|c| format!("Crash reports ({} files):\n{}", c.count, c.files.join("\n")))
                    .map_err(|e| format!("{e:#}"));
                let _ = tx.send(ServiceAsyncMsg::Crashlogs(res));
            });
        }
        4 => {
            let backup_base = documents_dir().join("iPhone_Backup");
            let status_line = match find_backup_source_dir(&backup_base, udid.as_deref()) {
                Some(dir) => {
                    let info = inspect_backup_dir(&dir);
                    format!(
                        "Existing backup: {}\nManifest.db: {} | Info.plist: {} | Status.plist: {}",
                        info.path,
                        if info.has_manifest_db { "OK" } else { "-" },
                        if info.has_info_plist { "OK" } else { "-" },
                        if info.has_status_plist { "OK" } else { "-" }
                    )
                }
                None => format!(
                    "No backup found yet at: {}\nSelect item 1 (Start Incremental Backup) first.",
                    backup_base.display()
                ),
            };
            let udef = udev_rule();
            let _ = tx.send(ServiceAsyncMsg::ActionText(Ok(format!(
                "{status_line}\n\nLinux udev rule path: {}",
                udef.target_file
            ))));
        }
        _ => {
            spawn_ipsw_search("iPhone16,2".into(), tx);
        }
    }
}

pub fn spawn_ipsw_search(query: String, tx: mpsc::UnboundedSender<ServiceAsyncMsg>) {
    tokio::spawn(async move {
        let q = query.trim().to_string();
        let st = firmware_status()
            .await
            .map(|r| r.output)
            .map_err(|e| format!("{e:#}"));
        let resolved_model = if q.contains(',') && !q.contains(' ') {
            q.clone()
        } else {
            match search_ipsw_device_catalog(&q).await {
                Ok(matches) => matches
                    .into_iter()
                    .next()
                    .map(|m| m.identifier)
                    .unwrap_or_else(|| q.clone()),
                Err(_) => q.clone(),
            }
        };
        let rel = list_ipsw_firmwares(&resolved_model, true)
            .await
            .map(|c| c.firmwares)
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(ServiceAsyncMsg::Firmware {
            model: resolved_model,
            status: st,
            releases: rel,
        });
    });
}

pub fn ipsw_download_dir() -> PathBuf {
    std::env::var_os("XDG_DOWNLOAD_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(|h| PathBuf::from(h).join("Downloads"))
        })
        .unwrap_or_else(std::env::temp_dir)
        .join("litunes_ipsw")
}

pub fn local_ipsw_path_for_url(url: &str) -> Option<PathBuf> {
    let fname = url.split('/').next_back().filter(|s| !s.is_empty())?;
    let p = ipsw_download_dir().join(fname);
    p.is_file().then_some(p)
}

pub fn spawn_ipsw_download(
    url: String,
    cancel: Arc<AtomicBool>,
    tx: mpsc::UnboundedSender<ServiceAsyncMsg>,
) {
    tokio::spawn(async move {
        let dest_dir = ipsw_download_dir();
        let mut last_sent = std::time::Instant::now()
            .checked_sub(std::time::Duration::from_secs(1))
            .unwrap_or_else(std::time::Instant::now);
        let tx_prog = tx.clone();
        let res = download_ipsw_url_cancellable(&url, &dest_dir, cancel, move |dl, tot| {
            if last_sent.elapsed() >= std::time::Duration::from_millis(200) {
                last_sent = std::time::Instant::now();
                let _ = tx_prog.send(ServiceAsyncMsg::FirmwareDlProgress {
                    downloaded: dl,
                    total: tot,
                });
            }
        })
        .await
        .map(|p| format!("IPSW downloaded: {}", p.display()))
        .map_err(|e| format!("{e:#}"));
        let _ = tx.send(ServiceAsyncMsg::FirmwareDlDone(res));
    });
}

pub fn spawn_speedtest_action(udid: Option<String>, tx: mpsc::UnboundedSender<ServiceAsyncMsg>) {
    tokio::spawn(async move {
        let res = afc_speedtest(udid.as_deref(), 8)
            .await
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(ServiceAsyncMsg::Speedtest(res));
    });
}

pub fn spawn_backup_action(udid: Option<String>, tx: mpsc::UnboundedSender<ServiceAsyncMsg>) {
    tokio::spawn(async move {
        let dest = documents_dir().join("iPhone_Backup");
        let tx_prog = tx.clone();
        let res = run_backup_streaming(udid.as_deref(), &dest, false, move |line| {
            let _ = tx_prog.send(ServiceAsyncMsg::BackupProgress(line));
        })
        .await
        .map(|r| format!("Backup complete ({}):\n{}", dest.display(), r.output))
        .map_err(|e| format!("{e:#}"));
        let _ = tx.send(ServiceAsyncMsg::ActionText(res));
    });
}

pub fn spawn_selective_backup_action(
    udid: Option<String>,
    only_spec: String,
    tx: mpsc::UnboundedSender<ServiceAsyncMsg>,
) {
    tokio::spawn(async move {
        let dest = documents_dir().join("iPhone_Backup");
        let cats = match parse_backup_categories(&only_spec) {
            Ok(c) => c,
            Err(e) => {
                let _ = tx.send(ServiceAsyncMsg::ActionText(Err(format!("{e:#}"))));
                return;
            }
        };
        let tx_prog = tx.clone();
        let res = run_backup_streaming_filtered(
            udid.as_deref(),
            &dest,
            false,
            Some(&cats),
            move |line| {
                let _ = tx_prog.send(ServiceAsyncMsg::BackupProgress(line));
            },
        )
        .await
        .map(|r| {
            format!(
                "Selective backup complete ({}):\n{}",
                dest.display(),
                r.output
            )
        })
        .map_err(|e| format!("{e:#}"));
        let _ = tx.send(ServiceAsyncMsg::ActionText(res));
    });
}

fn find_backup_source_dir(base: &std::path::Path, udid: Option<&str>) -> Option<PathBuf> {
    if inspect_backup_dir(base).has_manifest_db {
        return Some(base.to_path_buf());
    }
    if let Some(u) = udid {
        let candidate = base.join(u);
        if inspect_backup_dir(&candidate).has_manifest_db {
            return Some(candidate);
        }
    }
    if let Ok(rd) = std::fs::read_dir(base) {
        for ent in rd.flatten() {
            let p = ent.path();
            if p.is_dir() && inspect_backup_dir(&p).has_manifest_db {
                return Some(p);
            }
        }
    }
    None
}

pub fn spawn_backup_category_export(
    udid: Option<String>,
    category: &'static str,
    export_kind: Option<&'static str>,
    password: Option<String>,
    tx: mpsc::UnboundedSender<ServiceAsyncMsg>,
) {
    tokio::spawn(async move {
        let docs = documents_dir();
        let backup_base = docs.join("iPhone_Backup");
        let backup_dir = match find_backup_source_dir(&backup_base, udid.as_deref()) {
            Some(dir) => dir,
            None => {
                let tx_prog = tx.clone();
                if let Err(e) = run_backup_streaming(udid.as_deref(), &backup_base, false, move |line| {
                    let _ = tx_prog.send(ServiceAsyncMsg::BackupProgress(line));
                })
                .await
                {
                    let _ = tx.send(ServiceAsyncMsg::ActionText(Err(format!(
                        "Auto-backup failed ({}): {e:#}",
                        backup_base.display()
                    ))));
                    return;
                }
                let Some(dir) = find_backup_source_dir(&backup_base, udid.as_deref()) else {
                    let _ = tx.send(ServiceAsyncMsg::ActionText(Err(format!(
                        "Backup finished, but Manifest.db not found at: {}",
                        backup_base.display()
                    ))));
                    return;
                };
                dir
            }
        };

        let export_dir = docs.join("iPhone_Backup_Export");
        let extracted_dir = if export_kind.is_some() {
            std::env::temp_dir().join("litunes_backup_extracted")
        } else {
            export_dir.clone()
        };
        let res = match extract_backup(
            &backup_dir,
            &extracted_dir,
            Some(category),
            password.as_deref(),
        )
        .await
        {
            Ok(ext_res) => {
                if let Some(kind) = export_kind {
                    match export_backup_data(kind, &extracted_dir, &export_dir).await {
                        Ok(exp_res) => Ok(format!(
                            "Exported to: {}\n{}\n\n{}",
                            export_dir.display(),
                            ext_res.output,
                            exp_res.output
                        )),
                        Err(e) => Err(format!("Export error ({kind}): {e:#}")),
                    }
                } else {
                    Ok(format!(
                        "Category ({category}) saved to: {}\n{}",
                        export_dir.display(),
                        ext_res.output
                    ))
                }
            }
            Err(e) => Err(format!("Extraction error ({category}): {e:#}")),
        };
        let _ = tx.send(ServiceAsyncMsg::ActionText(res));
    });
}

pub fn spawn_backup_restore_action(
    udid: Option<String>,
    password: Option<String>,
    tx: mpsc::UnboundedSender<ServiceAsyncMsg>,
) {
    tokio::spawn(async move {
        let backup_base = documents_dir().join("iPhone_Backup");
        let Some(backup_dir) = find_backup_source_dir(&backup_base, udid.as_deref()) else {
            let _ = tx.send(ServiceAsyncMsg::ActionText(Err(format!(
                "No valid backup found at: {}",
                backup_base.display()
            ))));
            return;
        };
        let tx_prog = tx.clone();
        let res = run_backup_restore_streaming(
            udid.as_deref(),
            &backup_dir,
            password.as_deref(),
            true,
            true,
            move |line| {
                let _ = tx_prog.send(ServiceAsyncMsg::BackupProgress(line));
            },
        )
        .await
        .map(|r| format!("Backup restore complete:\n{}", r.output))
        .map_err(|e| format!("{e:#}"));
        let _ = tx.send(ServiceAsyncMsg::ActionText(res));
    });
}

pub fn spawn_erase_device_action(udid: Option<String>, tx: mpsc::UnboundedSender<ServiceAsyncMsg>) {
    tokio::spawn(async move {
        let res = erase_device_factory_reset(udid.as_deref(), true)
            .await
            .map(|r| r.output)
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(ServiceAsyncMsg::ActionText(res));
    });
}

pub fn spawn_wifi_sync_toggle(
    udid: Option<String>,
    enable: bool,
    tx: mpsc::UnboundedSender<ServiceAsyncMsg>,
) {
    tokio::spawn(async move {
        let res = match set_wifi_connections(udid.as_deref(), enable).await {
            Ok(_) => Ok(enable),
            Err(e) => Err(format!("{e:#}")),
        };
        let _ = tx.send(ServiceAsyncMsg::WifiSync(res));
    });
}

pub fn spawn_backup_encryption(
    udid: Option<String>,
    enable: bool,
    password: String,
    tx: mpsc::UnboundedSender<ServiceAsyncMsg>,
) {
    tokio::spawn(async move {
        let backup_dir = documents_dir().join("iPhone_Backup");
        let res = backup_encryption(udid.as_deref(), enable, &password, Some(&backup_dir), true)
            .await
            .map(|r| r.output)
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(ServiceAsyncMsg::ActionText(res));
    });
}

pub fn spawn_reveal_devmode(udid: Option<String>, tx: mpsc::UnboundedSender<ServiceAsyncMsg>) {
    tokio::spawn(async move {
        let res = reveal_developer_mode_menu(udid.as_deref())
            .await
            .map(|r| r.output)
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(ServiceAsyncMsg::ActionText(res));
    });
}

pub fn spawn_pair_action(
    udid: Option<String>,
    unpair: bool,
    tx: mpsc::UnboundedSender<ServiceAsyncMsg>,
) {
    tokio::spawn(async move {
        let res = pair_device(udid.as_deref(), unpair, unpair)
            .await
            .map(|r| {
                if r.output.trim().is_empty() {
                    if unpair {
                        "Device unpaired.".to_string()
                    } else {
                        "Device paired.".to_string()
                    }
                } else {
                    r.output.trim().to_string()
                }
            })
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(ServiceAsyncMsg::ActionText(res));
        let check = pair_check(udid.as_deref()).await.map_err(|e| format!("{e:#}"));
        let _ = tx.send(ServiceAsyncMsg::PairCheck(check));
    });
}

pub fn spawn_ipsw_flash_action(
    udid: Option<String>,
    ipsw_path: PathBuf,
    erase: bool,
    tx: mpsc::UnboundedSender<ServiceAsyncMsg>,
) {
    tokio::spawn(async move {
        let tx_prog = tx.clone();
        let res = run_idevicerestore_streaming(udid.as_deref(), &ipsw_path, erase, move |line| {
            let _ = tx_prog.send(ServiceAsyncMsg::BackupProgress(line));
        })
        .await
        .map(|r| format!("iOS restore/update complete:\n{}", r.output))
        .map_err(|e| format!("{e:#}"));
        let _ = tx.send(ServiceAsyncMsg::ActionText(res));
    });
}

pub fn spawn_multi_ipsw_flash_action(
    ipsw_path: PathBuf,
    erase: bool,
    tx: mpsc::UnboundedSender<ServiceAsyncMsg>,
) {
    tokio::spawn(async move {
        let res = firmware_apply_multi(&ipsw_path, erase, true)
            .await
            .map(|rep| {
                let mut out = format!(
                    "Multi-device IPSW flash complete: {}/{} succeeded ({})",
                    rep.succeeded, rep.total, rep.ipsw
                );
                for d in &rep.devices {
                    out.push_str(&format!(
                        "\n  - {} [{}]: {}",
                        d.udid,
                        if d.ok { "OK" } else { "ERR" },
                        d.detail.lines().next().unwrap_or("")
                    ));
                }
                out
            })
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(ServiceAsyncMsg::ActionText(res));
    });
}

pub fn spawn_backup_verify_action(
    udid: Option<String>,
    password: Option<String>,
    tx: mpsc::UnboundedSender<ServiceAsyncMsg>,
) {
    tokio::spawn(async move {
        let base = documents_dir().join("iPhone_Backup");
        let res = match find_backup_source_dir(&base, udid.as_deref()) {
            None => Err(format!("No backup found in {}", base.display())),
            Some(dir) => verify_backup_dir(&dir, password.as_deref(), true, 30)
                .await
                .map(|r| {
                    format!(
                        "Backup Integrity ({}) — {}:\n  Files: {} | Missing: {} | Orphans: {} | SHA-1 checked: {} (mismatches: {}) | State: {}",
                        r.backup_dir,
                        if r.ok { "OK" } else { "ISSUES FOUND" },
                        r.total_manifest_files,
                        r.missing_blobs_count,
                        r.orphan_blobs_count,
                        r.digest_checked_count,
                        r.digest_mismatch_count,
                        r.snapshot_state.as_deref().unwrap_or("-")
                    )
                })
                .map_err(|e| format!("{e:#}")),
        };
        let _ = tx.send(ServiceAsyncMsg::ActionText(res));
    });
}

pub fn spawn_backup_files_search_action(
    udid: Option<String>,
    password: Option<String>,
    spec: String,
    tx: mpsc::UnboundedSender<ServiceAsyncMsg>,
) {
    tokio::spawn(async move {
        let base = documents_dir().join("iPhone_Backup");
        let res = match find_backup_source_dir(&base, udid.as_deref()) {
            None => Err(format!("No backup found in {}", base.display())),
            Some(dir) => {
                let trimmed = spec.trim();
                let (dom, pat) = if trimmed.is_empty() {
                    (None, None)
                } else if let Some((d, p)) = trimmed.split_once(':') {
                    (
                        Some(d.trim()).filter(|s| !s.is_empty()),
                        Some(p.trim()).filter(|s| !s.is_empty()),
                    )
                } else {
                    (None, Some(trimmed))
                };
                search_backup_manifest_files(&dir, password.as_deref(), dom, pat, true, 30)
                    .await
                    .map(|rep| {
                        let mut out = format!(
                            "Backup Files (domain='{}', path='{}') — {} matched ({:.1} MiB total, largest first):",
                            rep.domain_pattern,
                            rep.path_pattern,
                            rep.total_matched,
                            (rep.total_matched_bytes as f64) / 1_048_576.0
                        );
                        for f in &rep.files {
                            out.push_str(&format!(
                                "\n  {:>8.2} MiB  [{}]  {}:{}",
                                (f.size as f64) / 1_048_576.0,
                                &f.file_id[..f.file_id.len().min(10)],
                                f.domain,
                                f.relative_path
                            ));
                        }
                        out
                    })
                    .map_err(|e| format!("{e:#}"))
            }
        };
        let _ = tx.send(ServiceAsyncMsg::ActionText(res));
    });
}

pub fn spawn_backup_replace_or_delete_action(
    udid: Option<String>,
    password: Option<String>,
    spec: String,
    tx: mpsc::UnboundedSender<ServiceAsyncMsg>,
) {
    tokio::spawn(async move {
        let base = documents_dir().join("iPhone_Backup");
        let res = match find_backup_source_dir(&base, udid.as_deref()) {
            None => Err(format!("No backup found in {}", base.display())),
            Some(dir) => {
                let trimmed = spec.trim();
                if let Some(target) = trimmed.strip_prefix("delete:") {
                    delete_backup_manifest_file(&dir, password.as_deref(), target.trim(), true)
                        .await
                        .map(|r| {
                            format!(
                                "Deleted {}:{} (fileID {}, reencrypted={})",
                                r.domain, r.relative_path, r.file_id, r.manifest_reencrypted
                            )
                        })
                        .map_err(|e| format!("{e:#}"))
                } else if let Some((target, new_file)) = trimmed.split_once('=') {
                    replace_backup_manifest_file(
                        &dir,
                        password.as_deref(),
                        target.trim(),
                        std::path::Path::new(new_file.trim()),
                        true,
                    )
                    .await
                    .map(|r| {
                        format!(
                            "Replaced {}:{} ({} B -> {} B, digest_updated={}, reencrypted={})",
                            r.domain,
                            r.relative_path,
                            r.old_size,
                            r.new_size,
                            r.digest_updated,
                            r.manifest_reencrypted
                        )
                    })
                    .map_err(|e| format!("{e:#}"))
                } else {
                    Err("Use '<fileID|domain:path>=/path/to/new_file' to replace, or 'delete:<fileID|domain:path>' to delete.".into())
                }
            }
        };
        let _ = tx.send(ServiceAsyncMsg::ActionText(res));
    });
}

pub fn spawn_backup_search_action(query: String, tx: mpsc::UnboundedSender<ServiceAsyncMsg>) {
    tokio::spawn(async move {
        let export_dir = documents_dir().join("iPhone_Backup_Export");
        let res = search_backup_export(&export_dir, &query, 50)
            .await
            .map(|rep| {
                let mut out = format!(
                    "Backup Search '{}' in {} — {} hit(s):",
                    rep.query, rep.export_dir, rep.total_hits
                );
                for h in rep.hits.iter().take(25) {
                    out.push_str(&format!(
                        "\n  [{}] {} — {}",
                        h.category, h.source_file, h.snippet
                    ));
                }
                out
            })
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(ServiceAsyncMsg::ActionText(res));
    });
}

pub fn spawn_backup_people_action(tx: mpsc::UnboundedSender<ServiceAsyncMsg>) {
    tokio::spawn(async move {
        let export_dir = documents_dir().join("iPhone_Backup_Export");
        let res = list_backup_people(&export_dir)
            .await
            .map(|rep| {
                let mut out = format!(
                    "Merged People in {} — {} person(s):",
                    rep.export_dir, rep.count
                );
                for p in rep.people.iter().take(30) {
                    out.push_str(&format!(
                        "\n  • {} [{}] — SMS: {}, WA: {}, Calls: {} (total: {})",
                        p.display_name,
                        p.key,
                        p.messages_count,
                        p.whatsapp_count,
                        p.calls_count,
                        p.total_events
                    ));
                }
                out
            })
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(ServiceAsyncMsg::ActionText(res));
    });
}

pub fn spawn_backup_person_export_action(
    person: String,
    tx: mpsc::UnboundedSender<ServiceAsyncMsg>,
) {
    tokio::spawn(async move {
        let docs = documents_dir();
        let export_dir = docs.join("iPhone_Backup_Export");
        let safe: String = person
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        let out_dir = docs.join("iPhone_Backup_People").join(if safe.is_empty() {
            "person".to_string()
        } else {
            safe
        });
        let res = export_backup_person(&export_dir, &person, &out_dir)
            .await
            .map(|rep| {
                let names: Vec<&str> = rep.files.iter().map(|f| f.path.as_str()).collect();
                format!(
                    "Person timeline exported for '{}' ({} events) → {}\n  Files: {}",
                    rep.display_name,
                    rep.event_count,
                    rep.output_dir,
                    names.join(", ")
                )
            })
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(ServiceAsyncMsg::ActionText(res));
    });
}

pub fn spawn_backup_snapshot_action(
    udid: Option<String>,
    tx: mpsc::UnboundedSender<ServiceAsyncMsg>,
) {
    tokio::spawn(async move {
        let docs = documents_dir();
        let live_base = docs.join("iPhone_Backup");
        let history_dir = docs.join("iPhone_Backup_History");
        let res = match find_backup_source_dir(&live_base, udid.as_deref()) {
            None => Err(format!("No backup found in {}", live_base.display())),
            Some(src) => tokio::task::spawn_blocking(move || {
                create_backup_snapshot(&src, &history_dir, None)
            })
            .await
            .map_err(|e| format!("snapshot task panicked: {e}"))
            .and_then(|r| r.map_err(|e| format!("{e:#}")))
            .map(|rep| {
                format!(
                    "Hardlink-safe snapshot created: {}\n  Hardlinked blobs: {} ({:.1} MiB saved) | Copied blobs: {} | Copied metadata: {}",
                    rep.snapshot_dir,
                    rep.hardlinked_blobs,
                    (rep.saved_bytes_via_hardlink as f64) / 1_048_576.0,
                    rep.copied_blobs,
                    rep.copied_metadata_files
                )
            }),
        };
        let _ = tx.send(ServiceAsyncMsg::ActionText(res));
    });
}

pub fn spawn_backup_diff_action(
    udid: Option<String>,
    password: Option<String>,
    tx: mpsc::UnboundedSender<ServiceAsyncMsg>,
) {
    tokio::spawn(async move {
        let docs = documents_dir();
        let live_base = docs.join("iPhone_Backup");
        let history_dir = docs.join("iPhone_Backup_History");
        let res = match find_backup_source_dir(&live_base, udid.as_deref()) {
            None => Err(format!("No live backup found in {}", live_base.display())),
            Some(newer) => {
                let mut snaps: Vec<PathBuf> = std::fs::read_dir(&history_dir)
                    .ok()
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.is_dir() && p.join("Manifest.plist").is_file())
                    .collect();
                snaps.sort();
                match snaps.pop() {
                    None => Err(format!(
                        "No historical snapshot found in {} — create one first with '📸 Create Hardlink-Safe Snapshot'",
                        history_dir.display()
                    )),
                    Some(older) => diff_backup_snapshots(&older, &newer, password.as_deref(), 40)
                        .await
                        .map(|rep| {
                            format!(
                                "Backup Diff ({} → {}):\n  Added: {} (+{:.1} MiB) | Modified: {} | Removed: {} (-{:.1} MiB) | Unchanged: {}",
                                rep.older_dir,
                                rep.newer_dir,
                                rep.added_count,
                                (rep.added_bytes as f64) / 1_048_576.0,
                                rep.modified_count,
                                rep.removed_count,
                                (rep.removed_bytes as f64) / 1_048_576.0,
                                rep.unchanged_count
                            )
                        })
                        .map_err(|e| format!("{e:#}")),
                }
            }
        };
        let _ = tx.send(ServiceAsyncMsg::ActionText(res));
    });
}

pub fn spawn_backup_schedule_action(tx: mpsc::UnboundedSender<ServiceAsyncMsg>) {
    tokio::spawn(async move {
        let docs = documents_dir();
        let backup_dir = docs.join("iPhone_Backup");
        let history_dir = docs.join("iPhone_Backup_History");
        let res = generate_backup_systemd_units(
            &backup_dir,
            Some(&history_dir),
            "daily",
            None,
            true,
        )
        .map(|rep| {
            format!(
                "Installed systemd --user backup units:\n  {}\nEnable with:\n  {}",
                rep.written_paths.join("\n  "),
                rep.enable_command
            )
        })
        .map_err(|e| format!("{e:#}"));
        let _ = tx.send(ServiceAsyncMsg::ActionText(res));
    });
}

pub fn spawn_pairing_export_action(
    udid: Option<String>,
    remote: bool,
    tx: mpsc::UnboundedSender<ServiceAsyncMsg>,
) {
    tokio::spawn(async move {
        let dir = documents_dir().join("iPhone_Pairing");
        let fname = if remote {
            "pairingFile_RPPairing.plist"
        } else {
            "pairingFile_Lockdown.plist"
        };
        let out = dir.join(fname);
        let res = match export_pairing_file(udid.as_deref(), &out, remote).await {
            Ok(rep) => Ok(format!(
                "Exported {} pairing file (0600, {} B): {}",
                rep.kind, rep.bytes, rep.output
            )),
            Err(e) if remote => {
                // Fallback to Lockdown pairing if RemotePairing is unavailable on this transport
                let fallback = dir.join("pairingFile_Lockdown.plist");
                export_pairing_file(udid.as_deref(), &fallback, false)
                    .await
                    .map(|rep| {
                        format!(
                            "RemotePairing unavailable ({e}); exported {} pairing file (0600, {} B): {}",
                            rep.kind, rep.bytes, rep.output
                        )
                    })
                    .map_err(|e2| format!("{e2:#}"))
            }
            Err(e) => Err(format!("{e:#}")),
        };
        let _ = tx.send(ServiceAsyncMsg::ActionText(res));
    });
}

pub fn spawn_pairing_push_or_list_action(
    udid: Option<String>,
    bundle_id: String,
    tx: mpsc::UnboundedSender<ServiceAsyncMsg>,
) {
    tokio::spawn(async move {
        let bid = bundle_id.trim().to_string();
        let res = if bid.is_empty() {
            list_pairing_target_apps(udid.as_deref())
                .await
                .map(|apps| {
                    if apps.is_empty() {
                        "No known sideload/debug pairing target apps installed (SideStore, LiveContainer, StikDebug, Feather, etc.).".to_string()
                    } else {
                        let mut out = format!("Installed pairing target apps ({}):", apps.len());
                        for a in apps {
                            out.push_str(&format!(
                                "\n  • {} ({}) → {}",
                                a.display_name, a.bundle_id, a.target_path
                            ));
                        }
                        out
                    }
                })
                .map_err(|e| format!("{e:#}"))
        } else {
            push_pairing_file_to_app(udid.as_deref(), &bid, None, true)
                .await
                .or_else(|_| {
                    // We'll fall back to Lockdown in a separate branch below if needed
                    Err(anyhow::anyhow!("remote_fallback"))
                })
                .map(|rep| {
                    format!(
                        "Pushed {} pairing file ({} B) to {}:{}",
                        rep.kind, rep.bytes, rep.bundle_id, rep.remote_path
                    )
                })
                .map_err(|e| format!("{e:#}"))
        };
        let res = match res {
            Err(ref s) if s == "remote_fallback" => {
                push_pairing_file_to_app(udid.as_deref(), &bid, None, false)
                    .await
                    .map(|rep| {
                        format!(
                            "Pushed {} pairing file ({} B) to {}:{}",
                            rep.kind, rep.bytes, rep.bundle_id, rep.remote_path
                        )
                    })
                    .map_err(|e| format!("{e:#}"))
            }
            other => other,
        };
        let _ = tx.send(ServiceAsyncMsg::ActionText(res));
    });
}

pub fn spawn_full_info_date_profiles_action(
    udid: Option<String>,
    tx: mpsc::UnboundedSender<ServiceAsyncMsg>,
) {
    tokio::spawn(async move {
        let mut lines = Vec::new();
        match read_device_date(udid.as_deref()).await {
            Ok(d) => lines.push(format!(
                "Device Date: unix {:.0} ({})",
                d.timestamp_secs,
                d.time_zone.as_deref().unwrap_or("-")
            )),
            Err(e) => lines.push(format!("Device Date error: {e}")),
        }
        match list_profiles(udid.as_deref()).await {
            Ok(p) => lines.push(format!("Provisioning Profiles: {}", p.output.lines().next().unwrap_or("none"))),
            Err(e) => lines.push(format!("Provisioning Profiles error: {e}")),
        }
        match read_full_lockdown_info(udid.as_deref()).await {
            Ok(info) => {
                if let Some(map) = info.as_object() {
                    lines.push(format!("Lockdown Properties ({} keys):", map.len()));
                    let mut keys: Vec<_> = map.keys().collect();
                    keys.sort();
                    for k in keys.into_iter().take(25) {
                        if let Some(v) = map.get(k) {
                            lines.push(format!("  {k}: {v}"));
                        }
                    }
                }
            }
            Err(e) => lines.push(format!("Lockdown Info error: {e}")),
        }
        let _ = tx.send(ServiceAsyncMsg::ActionText(Ok(lines.join("\n"))));
    });
}

pub fn spawn_power_action(
    udid: Option<String>,
    action: PowerAction,
    tx: mpsc::UnboundedSender<ServiceAsyncMsg>,
) {
    tokio::spawn(async move {
        let res = power_action(udid.as_deref(), action)
            .await
            .map(|r| format!("Power action '{:?}' sent (executed={})", r.action, r.executed))
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(ServiceAsyncMsg::ActionText(res));
    });
}

pub fn spawn_doctor_and_report_action(
    save_report_file: bool,
    tx: mpsc::UnboundedSender<ServiceAsyncMsg>,
) {
    tokio::spawn(async move {
        let lockdown = litunes_core::wifi::inspect_lockdown_dir();
        let wifi_cnt = litunes_core::wifi::browse_wifi_endpoints()
            .await
            .map(|v| v.len())
            .unwrap_or(0);
        let dev_cnt = litunes_core::list_devices().await.map(|v| v.len()).unwrap_or(0);
        let logs = litunes_core::report::list_log_files();
        let mut summary = format!(
            "LiTunes Doctor (v{}):\n  OS: {} / {}\n  Connected devices: {} | Wi-Fi mDNS endpoints: {}\n  Lockdown dir readable: {} ({} pairing records)\n  iCloud backend: built-in (icloud-rs)\n  Persistent log files: {} ({})",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH,
            dev_cnt,
            wifi_cnt,
            lockdown.readable,
            lockdown.pairing_records,
            logs.len(),
            litunes_core::report::logs_dir().display()
        );
        if save_report_file {
            let redacted = litunes_core::report::redact_text(&summary);
            match litunes_core::report::save_report(&redacted, None) {
                Ok(path) => {
                    summary.push_str(&format!("\n\nSaved redacted diagnostic report:\n  {}", path.display()));
                }
                Err(e) => {
                    summary.push_str(&format!("\n\nFailed to save report: {e}"));
                }
            }
        }
        let _ = tx.send(ServiceAsyncMsg::ActionText(Ok(summary)));
    });
}

pub fn render_service_pane(
    f: &mut Frame,
    area: Rect,
    sidebar_idx: usize,
    battery: Option<&litunes_service::BatteryInfo>,
    storage: Option<&litunes_service::StorageInfo>,
    state: &ServiceUiState,
) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(6), Constraint::Length(3)])
        .split(area);

    let title = Section::Service
        .sidebar_items()
        .get(sidebar_idx)
        .map_or("Szerviz", |s| s.label);

    let mut lines: Vec<String> = Vec::new();
    match sidebar_idx {
        0 => {
            if let Some(p) = &state.pair_info {
                lines.push(format!("Pairing ({}): {} ({})", p.udid, p.paired, p.message));
            }
            if let Some(b) = battery {
                lines.push(format!(
                    "Battery: {}% | cycles: {} | health: {:.1}% | temp: {:.1}°C | {} mA | {} mV",
                    b.current_capacity.unwrap_or(0),
                    b.cycle_count.unwrap_or(0),
                    b.health_percent.unwrap_or(0.0),
                    b.temperature_c.unwrap_or(0.0),
                    b.instant_amperage_ma.unwrap_or(0),
                    b.voltage_mv.unwrap_or(0),
                ));
            }
            if let Some(c) = &state.cable {
                let fast = if c.fast_charge_mfi == Some(true) { " [MFi FastCharge]" } else { "" };
                let usb = c.usb_speed_hint.as_deref().unwrap_or("-");
                lines.push(format!(
                    "Cable/Charger: {} ({} W, {} mV, {} mA){fast} | USB: {usb}",
                    c.description.as_deref().unwrap_or("-"),
                    c.watts.unwrap_or(0),
                    c.voltage_mv.unwrap_or(0),
                    c.current_ma.unwrap_or(0)
                ));
            }
            if let Some(jb) = &state.jailbreak {
                lines.push(format!("Jailbreak: {}", jb.detail));
            }
            if let Some(ws) = state.wifi_sync_enabled {
                lines.push(format!("Wi-Fi Sync (EnableWifiConnections): {}", if ws { "ON" } else { "OFF" }));
            }
            if let Some(note) = &state.last_action_note {
                lines.push(format!("Note: {note}"));
            }
            if lines.is_empty() {
                lines.push("Press 'r' or Enter to load diagnostics.".into());
            }
        }
        1 => {
            if let Some(st) = storage {
                let total = st.total_disk_capacity.unwrap_or(0) as f64 / 1e9;
                let avail = st.total_data_available.unwrap_or(0) as f64 / 1e9;
                lines.push(format!("Storage: {:.1} GB free / {:.1} GB", avail, total));
            }
            if let Some(g) = &state.gallery {
                lines.push(format!("Gallery: {} assets ({} albums)", g.total_assets, g.album_count));
            }
            if let Some(sp) = &state.speedtest {
                lines.push(format!(
                    "AFC Speedtest ({} MB): write {:.2} MiB/s | read {:.2} MiB/s",
                    sp.size_mb, sp.write_mib_s, sp.read_mib_s
                ));
            }
            if let Some(ta) = &state.test_all {
                lines.push(format!("\nService self-check ({}/{} OK):", ta.passed, ta.total));
                for chk in &ta.checks {
                    lines.push(format!("  [{}] {}: {}", if chk.ok { "OK" } else { "ERR" }, chk.name, chk.detail));
                }
            }
            if lines.is_empty() {
                lines.push("Press 'r' or 's' (AFC Speedtest) to run.".into());
            }
        }
        2 => {
            lines.push(
                state
                    .springboard_text
                    .clone()
                    .unwrap_or_else(|| "Press 'r' to read SpringBoard wallpaper & icon layout.".into()),
            );
        }
        3 => {
            if let Some(c) = &state.crashlogs_text {
                lines.push(c.clone());
                lines.push(String::new());
            }
            if !state.syslog_lines.is_empty() {
                lines.push("=== Recent Syslog Lines ===".into());
                for l in &state.syslog_lines {
                    lines.push(l.clone());
                }
            } else {
                lines.push("Press 'r' to load syslog + crashlogs.".into());
            }
        }
        4 => {
            let sub_chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Min(10), Constraint::Length(8)])
                .split(chunks[0]);

            let items: Vec<ListItem> = BACKUP_MENU_ITEMS
                .iter()
                .map(|(label, cat_opt, _)| {
                    // Only category extract/export actions (cat_opt.is_some()) require
                    // an existing backup first; backup creation, selective backup,
                    // restore, erase, and standalone tools do not.
                    let needs_backup = cat_opt.is_some();
                    if needs_backup && !state.backup_ready {
                        ListItem::new(Line::from(Span::styled(
                            format!("🔒 {label}  [Backup required first]"),
                            Style::default().fg(Color::DarkGray),
                        )))
                    } else {
                        ListItem::new(*label)
                    }
                })
                .collect();
            let mut ls = ListState::default();
            ls.select(Some(state.backup_idx.min(items.len() - 1)));
            let pw_badge = if state.backup_password.is_some() {
                "Password: set"
            } else {
                "Password: none (press 'p' for encrypted)"
            };
            let list = List::new(items)
                .block(Block::default().borders(Borders::ALL).title(format!(
                    " Backup & Category Export ({pw_badge}) "
                )))
                .highlight_style(
                    Style::default()
                        .fg(Color::Black)
                        .bg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                );
            f.render_stateful_widget(list, sub_chunks[0], &mut ls);

            let info_text = state.backup_text.clone().unwrap_or_else(|| {
                "Select an action (Enter: Run) — Contacts (.vcf), Messages, Calls, Notes, Voice Memos, WhatsApp".into()
            });
            f.render_widget(
                Paragraph::new(info_text)
                    .scroll((state.scroll, 0))
                    .wrap(Wrap { trim: false })
                    .block(Block::default().borders(Borders::ALL).title(" Status / Output ")),
                sub_chunks[1],
            );

            if let Some(sel) = &state.backup_selective_prompt {
                let popup_w = area.width.min(68).max(38);
                let popup = Rect {
                    x: area.x + area.width.saturating_sub(popup_w) / 2,
                    y: area.y + area.height.saturating_sub(9) / 2,
                    width: popup_w,
                    height: 9,
                };
                f.render_widget(Clear, popup);
                f.render_widget(
                    Paragraph::new(format!(
                        "Selective streaming backup categories (comma-separated):\n\
                         Options: sms, contacts, calls, notes, calendar, safari, voicemail, whatsapp\n\n\
                         > {sel}_\n\n\
                         [Enter: Start]   [Esc: Cancel]"
                    ))
                    .wrap(Wrap { trim: false })
                    .block(
                        Block::default()
                            .borders(Borders::ALL)
                            .border_style(Style::default().fg(Color::Cyan))
                            .title(" Selective Streaming Backup (--only) "),
                    ),
                    popup,
                );
            }

            if let Some(pw) = &state.backup_password_prompt {
                let popup_w = area.width.min(54).max(32);
                let popup = Rect {
                    x: area.x + area.width.saturating_sub(popup_w) / 2,
                    y: area.y + area.height.saturating_sub(7) / 2,
                    width: popup_w,
                    height: 7,
                };
                let masked: String = "*".repeat(pw.chars().count());
                f.render_widget(Clear, popup);
                f.render_widget(
                    Paragraph::new(format!(
                        "Encrypted iTunes backup password (empty = clear):\n\n> {masked}_\n\n[Enter: Save]   [Esc: Cancel]"
                    ))
                    .wrap(Wrap { trim: false })
                    .block(
                        Block::default()
                            .borders(Borders::ALL)
                            .border_style(Style::default().fg(Color::Yellow))
                            .title(" Backup Password "),
                    ),
                    popup,
                );
            }
        }
        6 => {
            let status_str = if state.airplay_running {
                "RUNNING (select 'LiTunes-AirPlay' on iPhone Screen Mirroring)"
            } else {
                "STOPPED"
            };
            let mut body_lines = vec![
                format!("Status: {status_str}"),
                format!("Player: {}  |  Name: LiTunes-AirPlay  |  Port: 7000", state.airplay_player.as_str()),
                String::new(),
                "Event log:".to_string(),
            ];
            if state.airplay_logs.is_empty() {
                body_lines.push("  Press Enter or 's' to start the AirPlay receiver.".into());
            } else {
                body_lines.extend(state.airplay_logs.iter().map(|l| format!("  {l}")));
            }
            f.render_widget(
                Paragraph::new(body_lines.join("\n"))
                    .scroll((state.scroll, 0))
                    .wrap(Wrap { trim: false })
                    .block(Block::default().borders(Borders::ALL).title(" AirPlay Screen Mirroring ")),
                chunks[0],
            );
        }
        _ => {
            let sub_chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Length(5), Constraint::Min(5)])
                .split(chunks[0]);
            let mut hdr_lines = vec![format!("Target model: {}", state.firmware_model)];
            if let Some(fs) = &state.firmware_status_text {
                hdr_lines.push(fs.lines().next().unwrap_or(fs).to_string());
            }
            if let Some(dl) = &state.firmware_dl_status {
                hdr_lines.push(dl.clone());
            }
            f.render_widget(
                Paragraph::new(hdr_lines.join("\n"))
                    .wrap(Wrap { trim: false })
                    .block(
                        Block::default()
                            .borders(Borders::ALL)
                            .title(format!(" ipsw.me Search ({}) ", state.firmware_model)),
                    ),
                sub_chunks[0],
            );

            let items: Vec<ListItem> = if state.firmware_releases.is_empty() {
                vec![ListItem::new(
                    "Press 'f' to search a model (e.g. iPhone16,2 or iPhone 15 Pro) or 'r'!",
                )]
            } else {
                state
                    .firmware_releases
                    .iter()
                    .map(|r| {
                        let gb = r.filesize as f64 / 1_073_741_824.0;
                        let local_tag = if local_ipsw_path_for_url(&r.url).is_some() {
                            "[LOCAL] "
                        } else {
                            ""
                        };
                        ListItem::new(format!(
                            "✅ {local_tag}iOS {:<8}  [{:<8}]  {:>5.2} GB   {}",
                            r.version, r.buildid, gb, r.url
                        ))
                    })
                    .collect()
            };
            let mut ls = ListState::default();
            if !state.firmware_releases.is_empty() {
                ls.select(Some(
                    state.firmware_idx.min(state.firmware_releases.len() - 1),
                ));
            }
            let list = List::new(items)
                .block(Block::default().borders(Borders::ALL).title(format!(
                    " Signed IPSW Releases ({}) ",
                    state.firmware_releases.len()
                )))
                .highlight_style(
                    Style::default()
                        .fg(Color::Black)
                        .bg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                );
            f.render_stateful_widget(list, sub_chunks[1], &mut ls);

            if let Some(prompt) = &state.firmware_model_prompt {
                let popup_w = area.width.min(60).max(36);
                let popup = Rect {
                    x: area.x + area.width.saturating_sub(popup_w) / 2,
                    y: area.y + area.height.saturating_sub(7) / 2,
                    width: popup_w,
                    height: 7,
                };
                f.render_widget(Clear, popup);
                f.render_widget(
                    Paragraph::new(format!(
                        "Model identifier or name (e.g. iPhone16,2 / iPhone 15 Pro):\n\n> {prompt}_\n\n[Enter: Search]   [Esc: Cancel]"
                    ))
                    .wrap(Wrap { trim: false })
                    .block(
                        Block::default()
                            .borders(Borders::ALL)
                            .border_style(Style::default().fg(Color::Cyan))
                            .title(" ipsw.me Model Search "),
                    ),
                    popup,
                );
            }
        }
    }

    if sidebar_idx < 4 {
        let p = Paragraph::new(lines.join("\n"))
            .scroll((state.scroll, 0))
            .wrap(Wrap { trim: false })
            .block(Block::default().borders(Borders::ALL).title(format!(" {title} ")));
        f.render_widget(p, chunks[0]);
    }

    let bar = if state.firmware_dl_cancel.is_some() {
        Line::from(Span::styled(
            " ⏳ IPSW download in progress...  [c / Esc: Cancel immediately] ",
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        ))
    } else if let Some(b) = &state.busy_msg {
        Line::from(Span::styled(format!(" ⏳ {b} "), Style::default().fg(Color::Yellow)))
    } else if state.focus_sidebar {
        Line::from(vec![
            Span::styled(" ↑↓/jk: Left sidebar  ", Style::default().fg(Color::Cyan)),
            Span::styled("Enter: Enter / Load", Style::default().fg(Color::Green)),
        ])
    } else if sidebar_idx == 4 {
        Line::from(vec![
            Span::styled(" b: Sidebar  ", Style::default().fg(Color::Yellow)),
            Span::styled("↑↓: Category  ", Style::default().fg(Color::Cyan)),
            Span::styled("Enter: Run / Export  ", Style::default().fg(Color::Magenta)),
            Span::styled("p: Password  ", Style::default().fg(Color::Yellow)),
            Span::styled("e/E: Encrypt ON/OFF  ", Style::default().fg(Color::Red)),
            Span::styled("r: Status", Style::default().fg(Color::Green)),
        ])
    } else if sidebar_idx == 6 {
        Line::from(vec![
            Span::styled(" b: Sidebar  ", Style::default().fg(Color::Yellow)),
            Span::styled("Enter/s: Start/Stop AirPlay  ", Style::default().fg(Color::Green)),
            Span::styled("p: Toggle gstreamer/ffplay  ", Style::default().fg(Color::Cyan)),
            Span::styled("↑↓: Scroll", Style::default().fg(Color::Magenta)),
        ])
    } else if sidebar_idx == 5 {
        Line::from(vec![
            Span::styled(" b: Sidebar  ", Style::default().fg(Color::Yellow)),
            Span::styled("↑↓: Release  ", Style::default().fg(Color::Cyan)),
            Span::styled("f / /: Model  ", Style::default().fg(Color::Green)),
            Span::styled("Enter/d: Download  ", Style::default().fg(Color::Magenta)),
            Span::styled("y: Copy URL  ", Style::default().fg(Color::Cyan)),
            Span::styled("u: Update  ", Style::default().fg(Color::Yellow)),
            Span::styled("e: Erase  ", Style::default().fg(Color::Red)),
            Span::styled("A: Multi-Flash  ", Style::default().fg(Color::Red)),
            Span::styled("r: Refresh", Style::default().fg(Color::Green)),
        ])
    } else {
        Line::from(vec![
            Span::styled(" b: Sidebar  ", Style::default().fg(Color::Yellow)),
            Span::styled("p/u: Pair/Unpair  ", Style::default().fg(Color::Green)),
            Span::styled("x/P: PairFile/Push  ", Style::default().fg(Color::Cyan)),
            Span::styled("w: Wi-Fi  ", Style::default().fg(Color::Cyan)),
            Span::styled("f: FullInfo/Date/Prof  ", Style::default().fg(Color::Magenta)),
            Span::styled("R/S/B: Rst/Off/Rec  ", Style::default().fg(Color::Red)),
            Span::styled("D/G: Doc/Rpt  ", Style::default().fg(Color::Yellow)),
            Span::styled("s: Speed", Style::default().fg(Color::Magenta)),
        ])
    };
    f.render_widget(
        Paragraph::new(bar).block(Block::default().borders(Borders::ALL).title(" Actions ")),
        chunks[1],
    );

    if let Some((kind, val)) = &state.text_prompt {
        let (title, hint) = match kind {
            ServiceTextPromptKind::BackupSearch => (
                " Search Exported Backup ",
                "Query substring across exported SMS, WhatsApp, Notes, Contacts, Calls, Safari, Podcasts:",
            ),
            ServiceTextPromptKind::BackupPerson => (
                " Export Person Timeline ",
                "Person name, phone number, or identifier substring:",
            ),
            ServiceTextPromptKind::BackupFilesLike => (
                " Largest Backup Files & SQLite LIKE Search ",
                "Leave empty for top 30 largest files, or enter LIKE pattern (e.g. %.sqlite or CameraRollDomain:%.mov):",
            ),
            ServiceTextPromptKind::BackupReplaceOrDelete => (
                " Replace or Delete File in Backup ",
                "Replace: <fileID|domain:path>=/local/file  |  Delete: delete:<fileID|domain:path>",
            ),
            ServiceTextPromptKind::PairingPushBundle => (
                " Push Pairing File to App (/Documents) ",
                "App bundle ID (e.g. com.SideStore.SideStore) — leave empty to list target apps:",
            ),
        };
        let popup_w = area.width.min(68).max(38);
        let popup = Rect {
            x: area.x + area.width.saturating_sub(popup_w) / 2,
            y: area.y + area.height.saturating_sub(8) / 2,
            width: popup_w,
            height: 8,
        };
        f.render_widget(Clear, popup);
        f.render_widget(
            Paragraph::new(format!("{hint}\n\n> {val}_\n\n[Enter: Run]   [Esc: Cancel]"))
                .wrap(Wrap { trim: false })
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_style(Style::default().fg(Color::Cyan))
                        .title(title),
                ),
            popup,
        );
    }

    if let Some(modal) = &state.danger_modal {
        let popup_w = area.width.min(64).max(38);
        let popup = Rect {
            x: area.x + area.width.saturating_sub(popup_w) / 2,
            y: area.y + area.height.saturating_sub(9) / 2,
            width: popup_w,
            height: 9,
        };
        f.render_widget(Clear, popup);
        let body = if modal.required_word.is_empty() {
            format!(
                "{}\n\n[y / Enter]: Yes   |   [n / Esc]: Cancel",
                modal.warning
            )
        } else {
            format!(
                "{}\n\nType exactly: {}   →   > {}_\n\n[Enter: Execute]    [Esc: Cancel]",
                modal.warning, modal.required_word, modal.typed
            )
        };
        f.render_widget(
            Paragraph::new(body)
            .wrap(Wrap { trim: false })
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(Color::Red).add_modifier(Modifier::BOLD))
                    .title(" ⚠️ Confirm Dangerous Action "),
            ),
            popup,
        );
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IcloudViewPane {
    Cloud,
    Local,
}

#[derive(Clone, Debug)]
pub struct IcloudLocalEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_parent: bool,
    pub size: u64,
}

#[derive(Clone, Debug)]
pub struct DriveUploadTargetModal {
    pub paths: Vec<PathBuf>,
    pub options: Vec<String>,
    pub selected_idx: usize,
    pub custom_input: Option<String>,
}

#[derive(Clone, Debug)]
pub enum IcloudDeleteTarget {
    Drive {
        remote_path: String,
        reload_dir: String,
        label: String,
    },
    Photo {
        id: String,
        filename: String,
    },
}

#[derive(Clone, Debug)]
pub enum IcloudLoginStep {
    Email,
    Password,
    TwoFactorCode {
        delivery: String,
        trusted_phones: Vec<String>,
        sms_sent_to: Option<String>,
    },
}

#[derive(Clone, Debug)]
pub struct IcloudLoginModal {
    pub step: IcloudLoginStep,
    pub email: String,
    pub password: String,
    pub code: String,
}

#[derive(Debug)]
pub enum IcloudAsyncMsg {
    StorageLoaded(Result<IcloudStorageInfo, String>),
    FetchLoaded(Result<IcloudFetchReport, String>),
    DriveLoaded(Result<DriveListing, String>),
    DriveOpened(Result<String, String>),
    DriveDeleted {
        #[allow(dead_code)]
        reload_dir: String,
        res: Result<String, String>,
    },
    PhotosLoaded(Result<Vec<IcloudPhotoEntry>, String>),
    PhotoDeleted(Result<String, String>),
    UploadDone(Result<String, String>),
    TextOutput {
        #[allow(dead_code)]
        kind: usize,
        res: Result<String, String>,
    },
    LoginStarted(Result<TuiIcloudLoginOutcome, String>),
    LoginSmsSent(Result<(String, PendingIcloud2fa), String>),
    LoginFinished(Result<String, String>),
    LogoutFinished(Result<String, String>),
    ActionNote(Result<String, String>),
}

pub struct IcloudUiState {
    pub focus_sidebar: bool,
    pub busy_msg: Option<String>,
    pub scroll: u16,
    pub storage: Option<IcloudStorageInfo>,
    pub fetch_report: Option<IcloudFetchReport>,
    pub device_idx: usize,
    pub drive_path: String,
    pub drive_entries: Vec<DriveEntry>,
    pub drive_idx: usize,
    pub photos: Vec<IcloudPhotoEntry>,
    pub photo_idx: usize,
    pub confirm_delete: Option<IcloudDeleteTarget>,
    pub upload_target_modal: Option<DriveUploadTargetModal>,
    pub login_modal: Option<IcloudLoginModal>,
    pub pending_2fa: Option<PendingIcloud2fa>,
    pub pane: IcloudViewPane,
    pub local_dir: PathBuf,
    pub local_entries: Vec<IcloudLocalEntry>,
    pub local_idx: usize,
    pub local_selected: BTreeSet<PathBuf>,
    local_stamp: Option<(std::time::SystemTime, usize)>,
    local_settle_until: Option<std::time::Instant>,
    pub text_panels: std::collections::BTreeMap<usize, String>,
}

impl IcloudUiState {
    pub fn new() -> Self {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
            .unwrap_or_else(|| PathBuf::from("."));
        let mut st = Self {
            focus_sidebar: true,
            busy_msg: None,
            scroll: 0,
            storage: None,
            fetch_report: None,
            device_idx: 0,
            drive_path: "/".into(),
            drive_entries: Vec::new(),
            drive_idx: 0,
            photos: Vec::new(),
            photo_idx: 0,
            confirm_delete: None,
            upload_target_modal: None,
            login_modal: None,
            pending_2fa: None,
            pane: IcloudViewPane::Cloud,
            local_dir: home,
            local_entries: Vec::new(),
            local_idx: 0,
            local_selected: BTreeSet::new(),
            local_stamp: None,
            local_settle_until: None,
            text_panels: std::collections::BTreeMap::new(),
        };
        st.reload_local_dir();
        st
    }

    fn compute_dir_stamp(dir: &std::path::Path) -> Option<(std::time::SystemTime, usize)> {
        let md = std::fs::metadata(dir).ok()?;
        let mtime = md.modified().ok()?;
        let count = std::fs::read_dir(dir).ok()?.flatten().count();
        Some((mtime, count))
    }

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

    pub fn reload_local_dir_preserving_cursor(&mut self) {
        let anchor = self.local_entries.get(self.local_idx).map(|e| e.path.clone());
        self.reload_local_dir();
        if let Some(anchor) = anchor
            && let Some(pos) = self.local_entries.iter().position(|e| e.path == anchor)
        {
            self.local_idx = pos;
        }
        let existing: BTreeSet<PathBuf> =
            self.local_entries.iter().map(|e| e.path.clone()).collect();
        self.local_selected.retain(|p| existing.contains(p));
    }

    pub fn reload_local_dir(&mut self) {
        self.local_stamp = Self::compute_dir_stamp(&self.local_dir);
        let mut entries = Vec::new();
        if let Some(parent) = self.local_dir.parent() {
            entries.push(IcloudLocalEntry {
                name: "..".into(),
                path: parent.to_path_buf(),
                is_dir: true,
                is_parent: true,
                size: 0,
            });
        }
        let mut dirs = Vec::new();
        let mut files = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&self.local_dir) {
            for ent in rd.flatten() {
                let path = ent.path();
                let name = ent.file_name().to_string_lossy().to_string();
                if name.starts_with('.') {
                    continue;
                }
                let Ok(meta) = ent.metadata() else {
                    continue;
                };
                if meta.is_dir() {
                    dirs.push(IcloudLocalEntry {
                        name,
                        path,
                        is_dir: true,
                        is_parent: false,
                        size: 0,
                    });
                } else if meta.is_file() {
                    files.push(IcloudLocalEntry {
                        name,
                        path,
                        is_dir: false,
                        is_parent: false,
                        size: meta.len(),
                    });
                }
            }
        }
        dirs.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        files.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        entries.extend(dirs);
        entries.extend(files);
        self.local_entries = entries;
        if self.local_idx >= self.local_entries.len() {
            self.local_idx = 0;
        }
    }

    pub fn toggle_local_select(&mut self) {
        if let Some(ent) = self.local_entries.get(self.local_idx)
            && !ent.is_parent
        {
            if !self.local_selected.remove(&ent.path) {
                self.local_selected.insert(ent.path.clone());
            }
        }
    }

    pub fn toggle_local_select_all(&mut self) {
        let selectable: Vec<PathBuf> = self
            .local_entries
            .iter()
            .filter(|e| !e.is_parent)
            .map(|e| e.path.clone())
            .collect();
        if selectable.is_empty() {
            return;
        }
        let all_selected = selectable.iter().all(|p| self.local_selected.contains(p));
        if all_selected {
            for p in selectable {
                self.local_selected.remove(&p);
            }
        } else {
            for p in selectable {
                self.local_selected.insert(p);
            }
        }
    }

    pub fn selected_or_current_local_paths(&self) -> Vec<PathBuf> {
        if !self.local_selected.is_empty() {
            return self.local_selected.iter().cloned().collect();
        }
        if let Some(ent) = self.local_entries.get(self.local_idx)
            && !ent.is_parent
        {
            return vec![ent.path.clone()];
        }
        Vec::new()
    }

    pub fn handle_async(&mut self, msg: IcloudAsyncMsg) -> Option<String> {
        self.busy_msg = None;
        match msg {
            IcloudAsyncMsg::StorageLoaded(Ok(st)) => {
                self.storage = Some(st);
                Some("iCloud storage loaded".into())
            }
            IcloudAsyncMsg::StorageLoaded(Err(e)) => Some(format!("iCloud storage error: {e}")),
            IcloudAsyncMsg::FetchLoaded(Ok(rep)) => {
                let n = rep.devices.len();
                self.fetch_report = Some(rep);
                self.device_idx = 0;
                Some(format!("Find My + Address + Map updated ({n} devices)"))
            }
            IcloudAsyncMsg::FetchLoaded(Err(e)) => Some(format!("Find My error: {e}")),
            IcloudAsyncMsg::DriveLoaded(Ok(listing)) => {
                let n = listing.entries.len();
                self.drive_path = listing.path;
                self.drive_entries = listing.entries;
                self.drive_idx = 0;
                Some(format!("iCloud Drive: {} ({n} items)", self.drive_path))
            }
            IcloudAsyncMsg::DriveLoaded(Err(e)) => Some(format!("iCloud Drive error: {e}")),
            IcloudAsyncMsg::DriveOpened(Ok(msg)) => Some(msg),
            IcloudAsyncMsg::DriveOpened(Err(e)) => Some(format!("Open error: {e}")),
            IcloudAsyncMsg::DriveDeleted { reload_dir: _, res } => match res {
                Ok(s) => Some(s),
                Err(e) => Some(format!("Delete error: {e}")),
            },
            IcloudAsyncMsg::PhotosLoaded(Ok(items)) => {
                let n = items.len();
                self.photos = items;
                self.photo_idx = 0;
                Some(format!("iCloud Photos loaded ({n} items)"))
            }
            IcloudAsyncMsg::PhotosLoaded(Err(e)) => Some(format!("Photos error: {e}")),
            IcloudAsyncMsg::PhotoDeleted(Ok(s)) => Some(s),
            IcloudAsyncMsg::PhotoDeleted(Err(e)) => Some(format!("Photo delete error: {e}")),
            IcloudAsyncMsg::UploadDone(Ok(s)) => {
                self.local_selected.clear();
                Some(s)
            }
            IcloudAsyncMsg::UploadDone(Err(e)) => Some(format!("Upload error: {e}")),
            IcloudAsyncMsg::TextOutput { kind, res } => match res {
                Ok(txt) => {
                    self.text_panels.insert(kind, txt);
                    self.scroll = 0;
                    Some("iCloud data loaded".into())
                }
                Err(e) => Some(format!("iCloud error: {e}")),
            },
            IcloudAsyncMsg::LoginStarted(Ok(TuiIcloudLoginOutcome::Authenticated(st))) => {
                self.login_modal = None;
                self.pending_2fa = None;
                Some(format!(
                    "Signed in to iCloud as {}",
                    st.apple_id.as_deref().unwrap_or("-")
                ))
            }
            IcloudAsyncMsg::LoginStarted(Ok(TuiIcloudLoginOutcome::TwoFactorRequired {
                delivery,
                trusted_phones,
                pending,
            })) => {
                self.pending_2fa = Some(pending);
                let (email, password) = self
                    .login_modal
                    .as_ref()
                    .map(|m| (m.email.clone(), m.password.clone()))
                    .unwrap_or_default();
                self.login_modal = Some(IcloudLoginModal {
                    step: IcloudLoginStep::TwoFactorCode {
                        delivery: delivery.clone(),
                        trusted_phones,
                        sms_sent_to: None,
                    },
                    email,
                    password,
                    code: String::new(),
                });
                Some(format!("iCloud 2FA required ({delivery})"))
            }
            IcloudAsyncMsg::LoginStarted(Err(e)) => {
                self.login_modal = None;
                self.pending_2fa = None;
                Some(format!("iCloud login failed: {e}"))
            }
            IcloudAsyncMsg::LoginSmsSent(Ok((phone, pending))) => {
                self.pending_2fa = Some(pending);
                if let Some(ref mut m) = self.login_modal
                    && let IcloudLoginStep::TwoFactorCode {
                        ref mut sms_sent_to,
                        ..
                    } = m.step
                {
                    *sms_sent_to = Some(phone.clone());
                    m.code.clear();
                }
                Some(format!("SMS 2FA code requested for {phone}"))
            }
            IcloudAsyncMsg::LoginSmsSent(Err(e)) => Some(format!("SMS 2FA request failed: {e}")),
            IcloudAsyncMsg::LoginFinished(Ok(s)) => {
                self.login_modal = None;
                self.pending_2fa = None;
                Some(s)
            }
            IcloudAsyncMsg::LoginFinished(Err(e)) => {
                self.login_modal = None;
                self.pending_2fa = None;
                Some(format!("iCloud 2FA failed: {e}"))
            }
            IcloudAsyncMsg::LogoutFinished(Ok(s)) => {
                self.storage = None;
                self.fetch_report = None;
                self.drive_entries.clear();
                self.photos.clear();
                self.text_panels.clear();
                Some(s)
            }
            IcloudAsyncMsg::LogoutFinished(Err(e)) => Some(format!("iCloud logout failed: {e}")),
            IcloudAsyncMsg::ActionNote(Ok(s)) => Some(s),
            IcloudAsyncMsg::ActionNote(Err(e)) => Some(format!("iCloud error: {e}")),
        }
    }
}

pub fn spawn_icloud_login_start(
    email: String,
    password: String,
    tx: mpsc::UnboundedSender<IcloudAsyncMsg>,
) {
    tokio::spawn(async move {
        let res = tui_login_start(&email, &password)
            .await
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(IcloudAsyncMsg::LoginStarted(res));
    });
}

pub fn spawn_icloud_login_sms(
    pending: PendingIcloud2fa,
    one_based_index: usize,
    tx: mpsc::UnboundedSender<IcloudAsyncMsg>,
) {
    tokio::spawn(async move {
        let res = tui_login_request_sms(pending, one_based_index)
            .await
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(IcloudAsyncMsg::LoginSmsSent(res));
    });
}

pub fn spawn_icloud_login_verify(
    pending: PendingIcloud2fa,
    code: String,
    tx: mpsc::UnboundedSender<IcloudAsyncMsg>,
) {
    tokio::spawn(async move {
        let res = tui_login_verify_2fa(pending, &code)
            .await
            .map(|st| {
                format!(
                    "iCloud 2FA verified — signed in as {}",
                    st.apple_id.as_deref().unwrap_or("-")
                )
            })
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(IcloudAsyncMsg::LoginFinished(res));
    });
}

pub fn spawn_icloud_logout(tx: mpsc::UnboundedSender<IcloudAsyncMsg>) {
    tokio::spawn(async move {
        let res = tui_logout().await.map_err(|e| format!("{e:#}"));
        let _ = tx.send(IcloudAsyncMsg::LogoutFinished(res));
    });
}

pub fn spawn_drive_ls(path: String, tx: mpsc::UnboundedSender<IcloudAsyncMsg>) {
    let tx_sto = tx.clone();
    tokio::spawn(async move {
        if let Ok(sto) = storage_info(None).await {
            let _ = tx_sto.send(IcloudAsyncMsg::StorageLoaded(Ok(sto)));
        }
    });
    tokio::spawn(async move {
        let res = drive_list(None, &path).await.map_err(|e| format!("{e:#}"));
        let _ = tx.send(IcloudAsyncMsg::DriveLoaded(res));
    });
}

fn open_with_xdg(path: &std::path::Path) -> String {
    #[cfg(windows)]
    let res = std::process::Command::new("explorer.exe")
        .arg(path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    #[cfg(target_os = "macos")]
    let res = std::process::Command::new("open")
        .arg(path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let res = std::process::Command::new("xdg-open")
        .arg(path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    match res {
        Ok(_) => format!("Downloaded and opened: {}", path.display()),
        Err(e) => format!("Downloaded to: {} (open error: {e})", path.display()),
    }
}

pub fn spawn_drive_open(
    remote_path: String,
    file_name: String,
    tx: mpsc::UnboundedSender<IcloudAsyncMsg>,
) {
    tokio::spawn(async move {
        let safe_name = file_name.replace(['/', '\\'], "_");
        let dest = litunes_core::openroot::session_open_dir()
            .join("icloud_drive")
            .join(safe_name);
        let res = drive_download(None, &remote_path, &dest)
            .await
            .map(|p| open_with_xdg(&p))
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(IcloudAsyncMsg::DriveOpened(res));
    });
}

pub fn spawn_drive_download(
    remote_path: String,
    file_name: String,
    tx: mpsc::UnboundedSender<IcloudAsyncMsg>,
) {
    tokio::spawn(async move {
        let safe_name = file_name.replace(['/', '\\'], "_");
        let dest_dir = documents_dir().join("iCloud_Drive");
        let _ = std::fs::create_dir_all(&dest_dir);
        let dest = dest_dir.join(safe_name);
        let res = drive_download(None, &remote_path, &dest)
            .await
            .map(|p| format!("Downloaded -> {}", p.display()))
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(IcloudAsyncMsg::DriveOpened(res));
    });
}

pub fn spawn_drive_delete(
    remote_path: String,
    reload_dir: String,
    tx: mpsc::UnboundedSender<IcloudAsyncMsg>,
) {
    tokio::spawn(async move {
        let res = drive_delete(None, &remote_path, true)
            .await
            .map_err(|e| format!("{e:#}"));
        let ok = res.is_ok();
        let _ = tx.send(IcloudAsyncMsg::DriveDeleted {
            reload_dir: reload_dir.clone(),
            res,
        });
        if ok {
            let ls_res = drive_list(None, &reload_dir)
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(IcloudAsyncMsg::DriveLoaded(ls_res));
        }
    });
}

pub fn spawn_photo_open(
    photo_id: String,
    filename: String,
    tx: mpsc::UnboundedSender<IcloudAsyncMsg>,
) {
    tokio::spawn(async move {
        let safe_name = filename.replace(['/', '\\'], "_");
        let dest = litunes_core::openroot::session_open_dir()
            .join("icloud_photos")
            .join(safe_name);
        let res = photo_download(None, &photo_id, &dest)
            .await
            .map(|p| open_with_xdg(&p))
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(IcloudAsyncMsg::DriveOpened(res));
    });
}

pub fn spawn_photo_download(
    photo_id: String,
    filename: String,
    tx: mpsc::UnboundedSender<IcloudAsyncMsg>,
) {
    tokio::spawn(async move {
        let safe_name = filename.replace(['/', '\\'], "_");
        let dest_dir = documents_dir().join("iCloud_Photos");
        let _ = std::fs::create_dir_all(&dest_dir);
        let dest = dest_dir.join(safe_name);
        let res = photo_download(None, &photo_id, &dest)
            .await
            .map(|p| format!("Downloaded -> {}", p.display()))
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(IcloudAsyncMsg::DriveOpened(res));
    });
}

pub fn spawn_photo_delete(photo_id: String, tx: mpsc::UnboundedSender<IcloudAsyncMsg>) {
    tokio::spawn(async move {
        let res = photo_delete(None, &photo_id, true)
            .await
            .map_err(|e| format!("{e:#}"));
        let ok = res.is_ok();
        let _ = tx.send(IcloudAsyncMsg::PhotoDeleted(res));
        if ok {
            let list_res = photos_list(None, 30).await.map_err(|e| format!("{e:#}"));
            let _ = tx.send(IcloudAsyncMsg::PhotosLoaded(list_res));
        }
    });
}

pub fn spawn_drive_upload(
    paths: Vec<PathBuf>,
    remote_dir: String,
    tx: mpsc::UnboundedSender<IcloudAsyncMsg>,
) {
    tokio::spawn(async move {
        let res = drive_push_paths(None, &paths, &remote_dir)
            .await
            .map_err(|e| format!("{e:#}"));
        let ok = res.is_ok();
        let _ = tx.send(IcloudAsyncMsg::UploadDone(res));
        if ok {
            let ls_res = drive_list(None, &remote_dir)
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(IcloudAsyncMsg::DriveLoaded(ls_res));
        }
    });
}

pub fn spawn_photos_upload(paths: Vec<PathBuf>, tx: mpsc::UnboundedSender<IcloudAsyncMsg>) {
    tokio::spawn(async move {
        let res = photos_push_paths(None, &paths)
            .await
            .map_err(|e| format!("{e:#}"));
        let ok = res.is_ok();
        let _ = tx.send(IcloudAsyncMsg::UploadDone(res));
        if ok {
            let list_res = photos_list(None, 30).await.map_err(|e| format!("{e:#}"));
            let _ = tx.send(IcloudAsyncMsg::PhotosLoaded(list_res));
        }
    });
}

pub fn spawn_icloud_load(sidebar_idx: usize, force_map: bool, tx: mpsc::UnboundedSender<IcloudAsyncMsg>) {
    match sidebar_idx {
        0 => {
            tokio::spawn(async move {
                let res = storage_info(None).await.map_err(|e| format!("{e:#}"));
                let _ = tx.send(IcloudAsyncMsg::StorageLoaded(res));
            });
        }
        1 => {
            tokio::spawn(async move {
                let map_out = std::env::temp_dir().join("litunes_iphone_map.png");
                let res = fetch_icloud(None, force_map, Some(&map_out), 16, None)
                    .await
                    .map_err(|e| format!("{e:#}"));
                let _ = tx.send(IcloudAsyncMsg::FetchLoaded(res));
            });
        }
        2 => {
            spawn_drive_ls("/".into(), tx);
        }
        3 => {
            tokio::spawn(async move {
                let res = photos_list(None, 30)
                    .await
                    .map_err(|e| format!("{e:#}"));
                let _ = tx.send(IcloudAsyncMsg::PhotosLoaded(res));
            });
        }
        4 => {
            tokio::spawn(async move {
                let res = run_subcommand(None, "mail", &["--folder".into(), "INBOX".into()])
                    .await
                    .map(|o| format!("=== iCloud Mail (INBOX) ===\n\n{}", o.output))
                    .map_err(|e| format!("{e:#}"));
                let _ = tx.send(IcloudAsyncMsg::TextOutput { kind: 4, res });
            });
        }
        5 => {
            tokio::spawn(async move {
                let res = run_subcommand(None, "notes", &[])
                    .await
                    .map(|o| format!("=== iCloud Notes ===\n\n{}", o.output))
                    .map_err(|e| format!("{e:#}"));
                let _ = tx.send(IcloudAsyncMsg::TextOutput { kind: 5, res });
            });
        }
        6 => {
            tokio::spawn(async move {
                let res = run_subcommand(None, "contacts", &[])
                    .await
                    .map(|o| format!("=== iCloud Contacts ===\n\n{}", o.output))
                    .map_err(|e| format!("{e:#}"));
                let _ = tx.send(IcloudAsyncMsg::TextOutput { kind: 6, res });
            });
        }
        7 => {
            tokio::spawn(async move {
                let res = run_subcommand(None, "calendar", &["--days".into(), "30".into()])
                    .await
                    .map(|o| format!("=== iCloud Calendar (next 30 days) ===\n\n{}", o.output))
                    .map_err(|e| format!("{e:#}"));
                let _ = tx.send(IcloudAsyncMsg::TextOutput { kind: 7, res });
            });
        }
        8 => {
            tokio::spawn(async move {
                let res = run_subcommand(None, "reminders", &[])
                    .await
                    .map(|o| format!("=== iCloud Reminders ===\n\n{}", o.output))
                    .map_err(|e| format!("{e:#}"));
                let _ = tx.send(IcloudAsyncMsg::TextOutput { kind: 8, res });
            });
        }
        9 => {
            tokio::spawn(async move {
                let res = run_subcommand(None, "hidemyemail", &[])
                    .await
                    .map(|o| format!("=== Hide My Email Aliases ===\n\n{}", o.output))
                    .map_err(|e| format!("{e:#}"));
                let _ = tx.send(IcloudAsyncMsg::TextOutput { kind: 9, res });
            });
        }
        10 => {
            tokio::spawn(async move {
                let res = run_subcommand(None, "invites", &[])
                    .await
                    .map(|o| format!("=== Apple Invites ===\n\n{}", o.output))
                    .map_err(|e| format!("{e:#}"));
                let _ = tx.send(IcloudAsyncMsg::TextOutput { kind: 10, res });
            });
        }
        _ => {
            tokio::spawn(async move {
                let res = run_subcommand(None, "doctor", &[])
                    .await
                    .map(|o| format!("=== iCloud Doctor & Session ===\n\n{}", o.output))
                    .map_err(|e| format!("{e:#}"));
                let _ = tx.send(IcloudAsyncMsg::TextOutput { kind: 11, res });
            });
        }
    }
}

pub fn spawn_icloud_sound(device_idx: usize, tx: mpsc::UnboundedSender<IcloudAsyncMsg>) {
    tokio::spawn(async move {
        let res = play_findmy_sound(None, device_idx, true)
            .await
            .map(|o| o.output)
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(IcloudAsyncMsg::ActionNote(res));
    });
}

pub fn render_icloud_pane(f: &mut Frame, area: Rect, sidebar_idx: usize, state: &IcloudUiState) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(6), Constraint::Length(3)])
        .split(area);

    let title = Section::Icloud
        .sidebar_items()
        .get(sidebar_idx)
        .map_or("iCloud", |s| s.label);

    if sidebar_idx == 1 {
        if let Some(rep) = &state.fetch_report {
            let items: Vec<ListItem> = rep
                .devices
                .iter()
                .map(|d| {
                    let bat = d
                        .battery_percent
                        .map_or("?".into(), |b| format!("{b}%"));
                    let full_addr = d
                        .address
                        .as_ref()
                        .map(|a| {
                            let mut parts = Vec::new();
                            if let Some(s) = &a.street_full {
                                parts.push(s.clone());
                            } else if let Some(s) = &a.short {
                                parts.push(s.clone());
                            }
                            let city_part = match (&a.postcode, &a.city) {
                                (Some(pc), Some(c)) => Some(format!("{pc} {c}")),
                                (None, Some(c)) => Some(c.clone()),
                                _ => None,
                            };
                            if let Some(cp) = city_part {
                                parts.push(cp);
                            }
                            if let Some(country) = &a.country {
                                parts.push(country.clone());
                            }
                            if parts.is_empty() {
                                a.display_name
                                    .clone()
                                    .unwrap_or_else(|| "No address data".into())
                            } else {
                                parts.join(", ")
                            }
                        })
                        .unwrap_or_else(|| "No GPS data".into());
                    let gps_line = match (d.latitude, d.longitude) {
                        (Some(lat), Some(lon)) => {
                            let acc = d
                                .accuracy
                                .map_or(String::new(), |m| format!("  (±{m:.0} m)"));
                            let ptype = d
                                .position_type
                                .as_deref()
                                .map(|t| format!("  [{t}]"))
                                .unwrap_or_default();
                            format!("   GPS: {lat:.5}, {lon:.5}{acc}{ptype}")
                        }
                        _ => "   GPS: -".into(),
                    };
                    ListItem::new(vec![
                        Line::from(Span::styled(
                            format!("{} ({})  •  Battery: {}", d.name, d.model, bat),
                            Style::default().add_modifier(Modifier::BOLD),
                        )),
                        Line::from(format!("   Address: {full_addr}")),
                        Line::from(Span::styled(
                            gps_line,
                            Style::default().fg(Color::DarkGray),
                        )),
                        Line::from(""),
                    ])
                })
                .collect();
            let mut ls = ListState::default();
            if !items.is_empty() {
                ls.select(Some(state.device_idx.min(items.len() - 1)));
            }
            let list = List::new(items)
                .block(Block::default().borders(Borders::ALL).title(" Find My Devices + Street Address "))
                .highlight_style(
                    Style::default().fg(Color::Black).bg(Color::Green).add_modifier(Modifier::BOLD),
                );
            f.render_stateful_widget(list, chunks[0], &mut ls);
        } else {
            f.render_widget(
                Paragraph::new("Press 'r' or Enter to fetch Find My + Nominatim address + OSM map.")
                    .block(Block::default().borders(Borders::ALL).title(format!(" {title} "))),
                chunks[0],
            );
        }
    } else if (sidebar_idx == 2 || sidebar_idx == 3) && state.pane == IcloudViewPane::Local {
        let items: Vec<ListItem> = state
            .local_entries
            .iter()
            .map(|e| {
                if e.is_parent {
                    ListItem::new("    📁 .. (Parent folder)")
                } else {
                    let mark = if state.local_selected.contains(&e.path) {
                        "[✓]"
                    } else {
                        "[ ]"
                    };
                    if e.is_dir {
                        ListItem::new(format!("{mark} 📁 {}/", e.name))
                    } else {
                        let sz = if e.size >= 1_048_576 {
                            format!("{:.2} MB", e.size as f64 / 1_048_576.0)
                        } else if e.size >= 1024 {
                            format!("{:.1} KB", e.size as f64 / 1024.0)
                        } else {
                            format!("{} B", e.size)
                        };
                        ListItem::new(format!("{mark} 📄 {} ({sz})", e.name))
                    }
                }
            })
            .collect();
        let mut ls = ListState::default();
        if !items.is_empty() {
            ls.select(Some(state.local_idx.min(items.len() - 1)));
        }
        let target_label = if sidebar_idx == 2 {
            format!("iCloud Drive: {}", state.drive_path)
        } else {
            "iCloud Photos".into()
        };
        let list = List::new(items)
            .block(Block::default().borders(Borders::ALL).title(format!(
                " Local Files: {}  →  {}  ({} selected) ",
                state.local_dir.display(),
                target_label,
                state.local_selected.len()
            )))
            .highlight_style(
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            );
        f.render_stateful_widget(list, chunks[0], &mut ls);
    } else if sidebar_idx == 2 {
        let mut items: Vec<ListItem> = Vec::new();
        if state.drive_path != "/" {
            items.push(ListItem::new("📁 .. (Parent folder)"));
        }
        for e in &state.drive_entries {
            if e.kind == "folder" || e.kind == "app_library" {
                items.push(ListItem::new(format!("📁 {}/", e.name)));
            } else {
                let sz = e.size.map_or_else(String::new, |b| {
                    if b >= 1_048_576 {
                        format!(" ({:.2} MB)", b as f64 / 1_048_576.0)
                    } else if b >= 1024 {
                        format!(" ({:.1} KB)", b as f64 / 1024.0)
                    } else {
                        format!(" ({b} B)")
                    }
                });
                items.push(ListItem::new(format!("📄 {}{}", e.name, sz)));
            }
        }
        if items.is_empty() {
            items.push(ListItem::new("(Empty folder or press 'r' to refresh)"));
        }
        let mut ls = ListState::default();
        ls.select(Some(state.drive_idx.min(items.len() - 1)));
        let storage_suffix = state.storage.as_ref().map_or_else(String::new, |sto| {
            const GIB: f64 = 1_073_741_824.0;
            format!(
                " | {:.2} / {:.2} GB ({:.2} GB free)",
                sto.used_bytes as f64 / GIB,
                sto.total_bytes as f64 / GIB,
                sto.available_bytes as f64 / GIB,
            )
        });
        let list = List::new(items)
            .block(Block::default().borders(Borders::ALL).title(format!(
                " iCloud Drive: {} ({} items){} ",
                state.drive_path,
                state.drive_entries.len(),
                storage_suffix
            )))
            .highlight_style(
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            );
        f.render_stateful_widget(list, chunks[0], &mut ls);
    } else if sidebar_idx == 3 {
        let items: Vec<ListItem> = if state.photos.is_empty() {
            vec![ListItem::new("Press 'r' to list recent iCloud Photos.")]
        } else {
            state
                .photos
                .iter()
                .map(|p| {
                    let sz = if p.size >= 1_048_576 {
                        format!("{:.2} MB", p.size as f64 / 1_048_576.0)
                    } else if p.size >= 1024 {
                        format!("{:.1} KB", p.size as f64 / 1024.0)
                    } else {
                        format!("{} B", p.size)
                    };
                    let date_short = p.created.get(..19).unwrap_or(&p.created);
                    let icon = if p.item_type == "movie" { "🎬" } else { "🖼" };
                    ListItem::new(format!("{icon} {:<28}  {:>9}  {}", p.filename, sz, date_short))
                })
                .collect()
        };
        let mut ls = ListState::default();
        if !state.photos.is_empty() {
            ls.select(Some(state.photo_idx.min(state.photos.len() - 1)));
        }
        let list = List::new(items)
            .block(Block::default().borders(Borders::ALL).title(format!(
                " iCloud Photos ({} items) ",
                state.photos.len()
            )))
            .highlight_style(
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            );
        f.render_stateful_widget(list, chunks[0], &mut ls);
    } else {
        let text = match sidebar_idx {
            0 => {
                let st = icloud_status();
                let mut s = format!(
                    "Account status: {}\nApple ID: {}\nCookie directory: {}",
                    if st.signed_in { "Signed in" } else { "Not signed in" },
                    st.apple_id.as_deref().unwrap_or("-"),
                    st.session_dir
                );
                if !st.signed_in {
                    s.push_str("\n\nPress 'L' to sign in to iCloud right here in TUI (or 'O' to sign out).");
                } else {
                    s.push_str("\n\nPress 'L' to switch account / re-login, or 'O' to sign out.");
                }
                if let Some(sto) = &state.storage {
                    const GIB: f64 = 1_073_741_824.0;
                    s.push_str(&format!(
                        "\n\nStorage: {:.2} GB used / {:.2} GB ({:.2} GB free)",
                        sto.used_bytes as f64 / GIB,
                        sto.total_bytes as f64 / GIB,
                        sto.available_bytes as f64 / GIB
                    ));
                }
                s
            }
            idx => state
                .text_panels
                .get(&idx)
                .cloned()
                .unwrap_or_else(|| format!("Press 'r' or Enter to load {title}.")),
        };
        f.render_widget(
            Paragraph::new(text)
                .scroll((state.scroll, 0))
                .wrap(Wrap { trim: false })
                .block(Block::default().borders(Borders::ALL).title(format!(" {title} "))),
            chunks[0],
        );
    }

    let bar = if let Some(b) = &state.busy_msg {
        Line::from(Span::styled(format!(" ⏳ {b} "), Style::default().fg(Color::Yellow)))
    } else if state.focus_sidebar {
        Line::from(vec![
            Span::styled(" ↑↓/jk: Left sidebar  ", Style::default().fg(Color::Cyan)),
            Span::styled("Enter: Enter / Load  ", Style::default().fg(Color::Green)),
            Span::styled("L: Login  ", Style::default().fg(Color::Green)),
            Span::styled("O: Logout", Style::default().fg(Color::Red)),
        ])
    } else {
        let mut spans = vec![
            Span::styled(" b: Sidebar  ", Style::default().fg(Color::Yellow)),
            Span::styled("↑↓: List/Scroll  ", Style::default().fg(Color::Cyan)),
            Span::styled("r: Refresh  ", Style::default().fg(Color::Green)),
            Span::styled("L: Login  ", Style::default().fg(Color::Green)),
            Span::styled("O: Logout  ", Style::default().fg(Color::Red)),
        ];
        if sidebar_idx == 1 {
            spans.push(Span::styled("p: Play Sound (Find My)", Style::default().fg(Color::Red)));
        } else if (sidebar_idx == 2 || sidebar_idx == 3) && state.pane == IcloudViewPane::Local {
            spans.clear();
            spans.push(Span::styled(" v: iCloud view  ", Style::default().fg(Color::Cyan)));
            spans.push(Span::styled("Space: Select  a: All  ", Style::default().fg(Color::Green)));
            spans.push(Span::styled("Enter: Folder  ", Style::default().fg(Color::Yellow)));
            spans.push(Span::styled(
                format!("u: Upload ({})  ", state.local_selected.len()),
                Style::default().fg(Color::Magenta),
            ));
            spans.push(Span::styled("b: Sidebar", Style::default().fg(Color::DarkGray)));
        } else if sidebar_idx == 2 {
            spans.push(Span::styled("v: Local files  ", Style::default().fg(Color::Cyan)));
            spans.push(Span::styled("Enter: Open  ", Style::default().fg(Color::Magenta)));
            spans.push(Span::styled("d: Download  ", Style::default().fg(Color::Green)));
            spans.push(Span::styled("x/Del: Delete  ", Style::default().fg(Color::Red)));
            spans.push(Span::styled("Bksp/←: Parent", Style::default().fg(Color::Yellow)));
        } else if sidebar_idx == 3 {
            spans.push(Span::styled("v: Local files  ", Style::default().fg(Color::Cyan)));
            spans.push(Span::styled("Enter: Open (xdg-open)  ", Style::default().fg(Color::Magenta)));
            spans.push(Span::styled("d: Download  ", Style::default().fg(Color::Green)));
            spans.push(Span::styled("x/Del: Delete", Style::default().fg(Color::Red)));
        }
        Line::from(spans)
    };
    f.render_widget(
        Paragraph::new(bar).block(Block::default().borders(Borders::ALL).title(" Actions ")),
        chunks[1],
    );

    if let Some(modal) = &state.login_modal {
        let popup_w = area.width.min(68).max(40);
        let popup_h = 11u16;
        let popup = Rect {
            x: area.x + area.width.saturating_sub(popup_w) / 2,
            y: area.y + area.height.saturating_sub(popup_h) / 2,
            width: popup_w,
            height: popup_h,
        };
        let (title, hint, display_val) = match &modal.step {
            IcloudLoginStep::Email => (
                " iCloud Login (1/2: Apple ID) ",
                "Enter your Apple ID email:".to_string(),
                modal.email.clone(),
            ),
            IcloudLoginStep::Password => (
                " iCloud Login (2/2: Password) ",
                format!("Enter password for {} (masked):", modal.email),
                "*".repeat(modal.password.chars().count()),
            ),
            IcloudLoginStep::TwoFactorCode {
                delivery,
                trusted_phones,
                sms_sent_to,
            } => {
                let mut h = if let Some(phone) = sms_sent_to {
                    format!("SMS 2FA sent to {phone}. Enter 6-digit SMS code:")
                } else {
                    format!("2FA prompt sent ({delivery}). Enter 6-digit code:")
                };
                if !trusted_phones.is_empty() && sms_sent_to.is_none() {
                    h.push_str(&format!(
                        "\n(Or type 'sms' / 'sms 1..{}' for SMS fallback)",
                        trusted_phones.len()
                    ));
                }
                (" iCloud 2FA Verification ", h, modal.code.clone())
            }
        };
        f.render_widget(Clear, popup);
        f.render_widget(
            Paragraph::new(format!(
                "{hint}\n\n> {display_val}_\n\n[Enter: Next / Submit]   [Esc: Cancel]"
            ))
            .wrap(Wrap { trim: false })
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(Color::Green))
                    .title(title),
            ),
            popup,
        );
    }

    if let Some(modal) = &state.upload_target_modal {
        let popup_w = area.width.min(64).max(38);
        let popup_h = if modal.custom_input.is_some() {
            8
        } else {
            (modal.options.len() as u16 + 6).clamp(8, 16)
        };
        let popup = Rect {
            x: area.x + area.width.saturating_sub(popup_w) / 2,
            y: area.y + area.height.saturating_sub(popup_h) / 2,
            width: popup_w,
            height: popup_h,
        };
        f.render_widget(Clear, popup);
        if let Some(input) = &modal.custom_input {
            f.render_widget(
                Paragraph::new(format!(
                    "Target folder path in iCloud Drive:\n(created automatically if missing)\n\n> {input}_\n\n[Enter: Upload]   [Esc: Back]"
                ))
                .wrap(Wrap { trim: false })
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_style(Style::default().fg(Color::Cyan))
                        .title(format!(" New / Custom Folder ({} items) ", modal.paths.len())),
                ),
                popup,
            );
        } else {
            let items: Vec<ListItem> = modal
                .options
                .iter()
                .map(|opt| ListItem::new(format!("📁 {opt}")))
                .collect();
            let mut ls = ListState::default();
            if !items.is_empty() {
                ls.select(Some(modal.selected_idx.min(items.len() - 1)));
            }
            let list = List::new(items)
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_style(Style::default().fg(Color::Cyan))
                        .title(format!(
                            " Select Target Folder ({} items) — Enter: OK | n: New | Esc: Cancel ",
                            modal.paths.len()
                        )),
                )
                .highlight_style(
                    Style::default()
                        .fg(Color::Black)
                        .bg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                );
            f.render_stateful_widget(list, popup, &mut ls);
        }
    }

    if let Some(target) = &state.confirm_delete {
        let label = match target {
            IcloudDeleteTarget::Drive { label, .. } => format!("iCloud Drive item:\n{label}"),
            IcloudDeleteTarget::Photo { filename, .. } => format!("iCloud photo/video:\n{filename}"),
        };
        let popup_w = area.width.min(56).max(34);
        let popup_h = 7;
        let popup = Rect {
            x: area.x + area.width.saturating_sub(popup_w) / 2,
            y: area.y + area.height.saturating_sub(popup_h) / 2,
            width: popup_w,
            height: popup_h,
        };
        f.render_widget(Clear, popup);
        f.render_widget(
            Paragraph::new(format!(
                "Move to Trash (Recently Deleted)?\n\n{label}\n\n[Enter / y: Delete]    [Esc / n: Cancel]"
            ))
            .wrap(Wrap { trim: false })
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(Color::Red))
                    .title(" Confirm Delete "),
            ),
            popup,
        );
    }
}
