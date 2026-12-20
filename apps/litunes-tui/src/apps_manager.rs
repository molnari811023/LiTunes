#![allow(dead_code)]

//! Interactive 3. IPA / Apps & App Store manager for `litunes-tui`:
//! - 0: Installed apps (filter `Removable/User/System/All`, uninstall `x`)
//! - 1: App Documents browser (enter app/subfolder, download `d`, delete `x`, upload `u`)
//! - 2: Local `.ipa` installer browser (navigate folders, install/upgrade `Enter`/`i`)
//! - 3: App Store search (`/` or `s`), auth info (`a`), `.ipa` download (`d`), download+install (`i`)

use litunes_apps::{
    AppFilter, InstalledApp, PurchasedApp, StoreAppResult, StoreLoginOutcome, install_ipa,
    list_installed_apps, store_auth_info, store_auth_login_step, store_auth_revoke,
    store_download, store_list_purchases, store_search, uninstall_app,
};
use litunes_media::{
    PhoneBrowseItem, browse_app_documents, list_app_documents, list_file_sharing_apps,
    pull_app_document, push_app_document, remove_app_document,
};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap},
};
use std::fs;
use std::path::PathBuf;
use tokio::sync::mpsc;

#[derive(Clone, Debug)]
pub struct LocalIpaEntry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub size_bytes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreLoginStep {
    Email,
    Password,
    TwoFactorCode,
}

#[derive(Clone, Debug)]
pub enum AppsModal {
    None,
    ConfirmUninstall {
        app: InstalledApp,
    },
    ConfirmDocDelete {
        bundle_id: String,
        item: PhoneBrowseItem,
    },
    InputPrompt {
        title: String,
        hint: String,
        value: String,
        kind: InputPromptKind,
    },
    StoreLogin {
        step: StoreLoginStep,
        email: String,
        password: String,
        code: String,
    },
}

#[derive(Clone, Debug)]
pub enum InputPromptKind {
    StoreSearch,
    UploadAppDoc { bundle_id: String },
}

#[derive(Debug)]
pub enum AppsAsyncMsg {
    InstalledLoaded(Result<Vec<InstalledApp>, String>),
    SharingAppsLoaded(Result<Vec<InstalledApp>, String>),
    DocsLoaded {
        bundle_id: String,
        dir: Option<String>,
        items: Result<Vec<PhoneBrowseItem>, String>,
    },
    StoreSearchDone(Result<Vec<StoreAppResult>, String>),
    PurchasesLoaded(Result<(usize, Vec<PurchasedApp>), String>),
    AuthInfoDone(Result<String, String>),
    StoreLoginDone {
        email: String,
        password: String,
        res: Result<StoreLoginOutcome, String>,
    },
    Progress(String),
    ActionDone {
        msg: Result<String, String>,
        refresh_installed: bool,
        refresh_docs: Option<(String, Option<String>)>,
    },
}

pub struct AppsManagerState {
    pub filter: AppFilter,
    pub installed: Vec<InstalledApp>,
    pub installed_idx: usize,

    pub sharing_apps: Vec<InstalledApp>,
    pub sharing_idx: usize,
    pub active_bundle: Option<String>,
    pub active_dir: Option<String>,
    pub doc_items: Vec<PhoneBrowseItem>,
    pub doc_idx: usize,

    pub ipa_dir: PathBuf,
    pub ipa_entries: Vec<LocalIpaEntry>,
    pub ipa_idx: usize,

    pub store_query: String,
    pub store_results: Vec<StoreAppResult>,
    pub store_idx: usize,
    pub auth_summary: String,

    pub purchased: Vec<PurchasedApp>,
    pub purchased_total: usize,
    pub purchased_idx: usize,

    pub modal: AppsModal,
    pub busy_msg: Option<String>,
    pub focus_sidebar: bool,
}

impl AppsManagerState {
    pub fn new() -> Self {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        let mut st = Self {
            filter: AppFilter::Removable,
            installed: Vec::new(),
            installed_idx: 0,
            sharing_apps: Vec::new(),
            sharing_idx: 0,
            active_bundle: None,
            active_dir: None,
            doc_items: Vec::new(),
            doc_idx: 0,
            ipa_dir: home,
            ipa_entries: Vec::new(),
            ipa_idx: 0,
            store_query: String::new(),
            store_results: Vec::new(),
            store_idx: 0,
            auth_summary: "Press 'a' to check App Store authentication".into(),
            purchased: Vec::new(),
            purchased_total: 0,
            purchased_idx: 0,
            modal: AppsModal::None,
            busy_msg: None,
            focus_sidebar: true,
        };
        st.reload_ipa_dir();
        st
    }

    pub fn reload_ipa_dir(&mut self) {
        let mut entries = Vec::new();
        if let Some(parent) = self.ipa_dir.parent() {
            entries.push(LocalIpaEntry {
                path: parent.to_path_buf(),
                name: "..".to_string(),
                is_dir: true,
                size_bytes: 0,
            });
        }
        if let Ok(rd) = fs::read_dir(&self.ipa_dir) {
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
                if !is_dir && !name.to_ascii_lowercase().ends_with(".ipa") {
                    continue;
                }
                let size_bytes = if is_dir {
                    0
                } else {
                    meta.as_ref().map_or(0, |m| m.len())
                };
                let entry = LocalIpaEntry {
                    path: p,
                    name,
                    is_dir,
                    size_bytes,
                };
                if is_dir {
                    dirs.push(entry);
                } else {
                    files.push(entry);
                }
            }
            dirs.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
            files.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
            entries.extend(dirs);
            entries.extend(files);
        }
        self.ipa_entries = entries;
        if self.ipa_idx >= self.ipa_entries.len() {
            self.ipa_idx = 0;
        }
    }

    pub fn cycle_filter(&mut self) {
        self.filter = match self.filter {
            AppFilter::Removable => AppFilter::User,
            AppFilter::User => AppFilter::System,
            AppFilter::System => AppFilter::All,
            AppFilter::All => AppFilter::Removable,
        };
    }

    pub fn move_list(&mut self, sidebar_idx: usize, delta: isize) {
        match sidebar_idx {
            0 => {
                if !self.installed.is_empty() {
                    self.installed_idx =
                        (self.installed_idx as isize + delta).rem_euclid(self.installed.len() as isize)
                            as usize;
                }
            }
            1 => {
                if !self.ipa_entries.is_empty() {
                    self.ipa_idx =
                        (self.ipa_idx as isize + delta).rem_euclid(self.ipa_entries.len() as isize)
                            as usize;
                }
            }
            2 => {
                if !self.store_results.is_empty() {
                    self.store_idx =
                        (self.store_idx as isize + delta).rem_euclid(self.store_results.len() as isize)
                            as usize;
                }
            }
            3 => {
                if !self.purchased.is_empty() {
                    self.purchased_idx =
                        (self.purchased_idx as isize + delta).rem_euclid(self.purchased.len() as isize)
                            as usize;
                }
            }
            _ => {}
        }
    }

    pub fn handle_async(
        &mut self,
        msg: AppsAsyncMsg,
        udid: Option<String>,
        tx: mpsc::UnboundedSender<AppsAsyncMsg>,
    ) -> Option<String> {
        self.busy_msg = None;
        match msg {
            AppsAsyncMsg::InstalledLoaded(Ok(list)) => {
                let n = list.len();
                self.installed = list;
                if self.installed_idx >= n {
                    self.installed_idx = 0;
                }
                Some(format!("Loaded apps ({:?}): {n}", self.filter))
            }
            AppsAsyncMsg::InstalledLoaded(Err(e)) => Some(format!("Failed to load apps: {e}")),
            AppsAsyncMsg::SharingAppsLoaded(Ok(apps)) => {
                let n = apps.len();
                self.sharing_apps = apps;
                self.active_bundle = None;
                self.active_dir = None;
                self.sharing_idx = 0;
                Some(format!("App Documents appok: {n}"))
            }
            AppsAsyncMsg::SharingAppsLoaded(Err(e)) => Some(format!("AppDocs hiba: {e}")),
            AppsAsyncMsg::DocsLoaded {
                bundle_id,
                dir,
                items,
            } => match items {
                Ok(list) => {
                    let n = list.len();
                    self.active_bundle = Some(bundle_id.clone());
                    self.active_dir = dir;
                    self.doc_items = list;
                    self.doc_idx = 0;
                    Some(format!("{bundle_id} /Documents: {n} elem"))
                }
                Err(e) => Some(format!("Documents hiba: {e}")),
            },
            AppsAsyncMsg::StoreSearchDone(Ok(res)) => {
                let n = res.len();
                self.store_results = res;
                self.store_idx = 0;
                Some(format!("App Store results: {n}"))
            }
            AppsAsyncMsg::StoreSearchDone(Err(e)) => Some(format!("App Store hiba: {e}")),
            AppsAsyncMsg::PurchasesLoaded(Ok((total, apps))) => {
                let n = apps.len();
                self.purchased = apps;
                self.purchased_total = total;
                self.purchased_idx = 0;
                Some(format!("Purchased apps loaded: {n} / {total}"))
            }
            AppsAsyncMsg::PurchasesLoaded(Err(e)) => Some(format!("Failed to load purchases: {e}")),
            AppsAsyncMsg::AuthInfoDone(Ok(s)) => {
                self.auth_summary = s.clone();
                Some(s)
            }
            AppsAsyncMsg::AuthInfoDone(Err(e)) => {
                self.auth_summary = format!("Hiba: {e}");
                Some(format!("Auth hiba: {e}"))
            }
            AppsAsyncMsg::StoreLoginDone {
                email,
                password,
                res,
            } => match res {
                Ok(StoreLoginOutcome::Authenticated(v)) => {
                    self.modal = AppsModal::None;
                    let signed = v.get("email").and_then(|x| x.as_str()).unwrap_or(&email);
                    self.auth_summary = format!("Signed in: {signed}");
                    Some(format!("App Store signed in as {signed}"))
                }
                Ok(StoreLoginOutcome::TwoFactorRequired) => {
                    self.modal = AppsModal::StoreLogin {
                        step: StoreLoginStep::TwoFactorCode,
                        email,
                        password,
                        code: String::new(),
                    };
                    Some("App Store 2FA required — enter 6-digit code".into())
                }
                Err(e) => {
                    self.modal = AppsModal::None;
                    self.auth_summary = format!("Login failed: {e}");
                    Some(format!("App Store login failed: {e}"))
                }
            },
            AppsAsyncMsg::Progress(text) => {
                self.busy_msg = Some(text.clone());
                Some(text)
            }
            AppsAsyncMsg::ActionDone {
                msg,
                refresh_installed,
                refresh_docs,
            } => {
                self.modal = AppsModal::None;
                if refresh_installed {
                    spawn_load_installed(udid.clone(), self.filter, tx.clone());
                }
                if let Some((bid, dir)) = refresh_docs {
                    spawn_load_docs(udid, bid, dir, tx);
                }
                match msg {
                    Ok(s) => Some(s),
                    Err(e) => Some(format!("Action error: {e}")),
                }
            }
        }
    }
}

pub fn spawn_load_installed(
    udid: Option<String>,
    filter: AppFilter,
    tx: mpsc::UnboundedSender<AppsAsyncMsg>,
) {
    tokio::spawn(async move {
        let res = list_installed_apps(udid.as_deref(), filter)
            .await
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(AppsAsyncMsg::InstalledLoaded(res));
    });
}

pub fn spawn_load_sharing_apps(udid: Option<String>, tx: mpsc::UnboundedSender<AppsAsyncMsg>) {
    tokio::spawn(async move {
        let res = list_file_sharing_apps(udid.as_deref())
            .await
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(AppsAsyncMsg::SharingAppsLoaded(res));
    });
}

pub fn spawn_load_docs(
    udid: Option<String>,
    bundle_id: String,
    dir: Option<String>,
    tx: mpsc::UnboundedSender<AppsAsyncMsg>,
) {
    tokio::spawn(async move {
        let items = browse_app_documents(udid.as_deref(), &bundle_id, dir.as_deref())
            .await
            .map(|l| l.items)
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(AppsAsyncMsg::DocsLoaded {
            bundle_id,
            dir,
            items,
        });
    });
}

pub fn spawn_uninstall(
    udid: Option<String>,
    bundle_id: String,
    tx: mpsc::UnboundedSender<AppsAsyncMsg>,
) {
    tokio::spawn(async move {
        let res = uninstall_app(udid.as_deref(), &bundle_id)
            .await
            .map(|r| format!("Uninstalled: {} (ok={})", r.target, r.ok))
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(AppsAsyncMsg::ActionDone {
            msg: res,
            refresh_installed: true,
            refresh_docs: None,
        });
    });
}

pub fn spawn_install_ipa(
    udid: Option<String>,
    ipa_path: PathBuf,
    tx: mpsc::UnboundedSender<AppsAsyncMsg>,
) {
    tokio::spawn(async move {
        let res = install_ipa(udid.as_deref(), &ipa_path, true)
            .await
            .map(|r| format!("Installed: {}", r.target))
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(AppsAsyncMsg::ActionDone {
            msg: res,
            refresh_installed: true,
            refresh_docs: None,
        });
    });
}

pub fn spawn_doc_download(
    udid: Option<String>,
    bundle_id: String,
    app_name: String,
    item: PhoneBrowseItem,
    tx: mpsc::UnboundedSender<AppsAsyncMsg>,
) {
    tokio::spawn(async move {
        let dest_root = xdg_documents_dir().join(format!("iPhone_{}", safe_fs_name(&app_name)));
        let res: anyhow::Result<String> = async {
            let remote = item.afc_path.as_deref().unwrap_or(&item.id);
            if item.subtitle == "Mappa" {
                let mut count = 0usize;
                let mut stack = vec![(remote.to_string(), PathBuf::from(safe_fs_name(&item.title)))];
                while let Some((cur_dir, cur_rel)) = stack.pop() {
                    let ls = list_app_documents(udid.as_deref(), &bundle_id, Some(&cur_dir)).await?;
                    for child in ls.entries {
                        let next_rel = cur_rel.join(safe_fs_name(&child.name));
                        if child.is_dir {
                            stack.push((child.path, next_rel));
                        } else {
                            let dst = dest_root.join(&next_rel);
                            pull_app_document(udid.as_deref(), &bundle_id, &child.path, &dst).await?;
                            count += 1;
                        }
                    }
                }
                Ok(format!("Folder downloaded ({count} files) -> {}", dest_root.display()))
            } else {
                let dst = dest_root.join(safe_fs_name(&item.title));
                let rep = pull_app_document(udid.as_deref(), &bundle_id, remote, &dst).await?;
                Ok(format!("Downloaded ({} B) -> {}", rep.bytes, dst.display()))
            }
        }
        .await;
        let _ = tx.send(AppsAsyncMsg::ActionDone {
            msg: res.map_err(|e| format!("{e:#}")),
            refresh_installed: false,
            refresh_docs: None,
        });
    });
}

pub fn spawn_doc_delete(
    udid: Option<String>,
    bundle_id: String,
    dir: Option<String>,
    item: PhoneBrowseItem,
    tx: mpsc::UnboundedSender<AppsAsyncMsg>,
) {
    tokio::spawn(async move {
        let remote = item.afc_path.as_deref().unwrap_or(&item.id).to_string();
        let res = remove_app_document(udid.as_deref(), &bundle_id, &remote)
            .await
            .map(|r| format!("Deleted: {r}"))
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(AppsAsyncMsg::ActionDone {
            msg: res,
            refresh_installed: false,
            refresh_docs: Some((bundle_id, dir)),
        });
    });
}

pub fn spawn_doc_upload(
    udid: Option<String>,
    bundle_id: String,
    dir: Option<String>,
    local_file: PathBuf,
    tx: mpsc::UnboundedSender<AppsAsyncMsg>,
) {
    tokio::spawn(async move {
        let fname = local_file
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("file")
            .to_string();
        let remote_name = dir
            .as_deref()
            .map(|d| format!("{}/{}", d.trim_end_matches('/'), fname));
        let res = push_app_document(udid.as_deref(), &bundle_id, &local_file, remote_name.as_deref())
            .await
            .map(|r| format!("Uploaded ({} B) -> {}", r.bytes, r.remote_path))
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(AppsAsyncMsg::ActionDone {
            msg: res,
            refresh_installed: false,
            refresh_docs: Some((bundle_id, dir)),
        });
    });
}

pub fn spawn_store_search(term: String, tx: mpsc::UnboundedSender<AppsAsyncMsg>) {
    tokio::spawn(async move {
        let res = store_search(&term, "hu", 20)
            .await
            .map(|r| r.results)
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(AppsAsyncMsg::StoreSearchDone(res));
    });
}

pub fn spawn_load_purchases(tx: mpsc::UnboundedSender<AppsAsyncMsg>) {
    tokio::spawn(async move {
        let res = store_list_purchases(100, 1)
            .await
            .map(|r| (r.total_count, r.apps))
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(AppsAsyncMsg::PurchasesLoaded(res));
    });
}

pub fn spawn_store_auth_info(tx: mpsc::UnboundedSender<AppsAsyncMsg>) {
    tokio::spawn(async move {
        let res = store_auth_info()
            .await
            .map(|v| {
                let email = v.get("email").and_then(|x| x.as_str()).unwrap_or("-");
                let auth = v
                    .get("authenticated")
                    .and_then(|x| x.as_bool())
                    .unwrap_or(email != "-");
                if auth {
                    format!("Bejelentkezve: {email}")
                } else {
                    format!("Nincs bejelentkezve ({v})")
                }
            })
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(AppsAsyncMsg::AuthInfoDone(res));
    });
}

pub fn spawn_store_login(
    email: String,
    password: String,
    auth_code: Option<String>,
    tx: mpsc::UnboundedSender<AppsAsyncMsg>,
) {
    tokio::spawn(async move {
        let res = store_auth_login_step(&email, &password, auth_code.as_deref())
            .await
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(AppsAsyncMsg::StoreLoginDone {
            email,
            password,
            res,
        });
    });
}

pub fn spawn_store_logout(tx: mpsc::UnboundedSender<AppsAsyncMsg>) {
    tokio::spawn(async move {
        let res = store_auth_revoke()
            .await
            .map(|_| "Signed out of App Store (credentials revoked)".to_string())
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(AppsAsyncMsg::AuthInfoDone(res));
    });
}

pub fn spawn_store_download(
    udid: Option<String>,
    bundle_id: String,
    install_after: bool,
    tx: mpsc::UnboundedSender<AppsAsyncMsg>,
) {
    tokio::spawn(async move {
        let out_dir = xdg_documents_dir().join("iPhone_IPA");
        let _ = fs::create_dir_all(&out_dir);
        let out_file = out_dir.join(format!("{bundle_id}.ipa"));

        let ticker_tx = tx.clone();
        let ticker_dir = out_dir.clone();
        let ticker_bid = bundle_id.clone();
        let ticker = tokio::spawn(async move {
            let mut secs = 0u64;
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                secs += 1;
                let cur_bytes: u64 = fs::read_dir(&ticker_dir)
                    .ok()
                    .into_iter()
                    .flatten()
                    .flatten()
                    .filter(|e| {
                        e.file_name()
                            .to_string_lossy()
                            .contains(&ticker_bid)
                    })
                    .filter_map(|e| e.metadata().ok())
                    .map(|m| m.len())
                    .sum();
                let msg = if cur_bytes > 0 {
                    format!("Downloading: {ticker_bid} ({secs}s, {})...", fmt_size(cur_bytes))
                } else {
                    format!("Downloading: {ticker_bid} ({secs}s)...")
                };
                let _ = ticker_tx.send(AppsAsyncMsg::Progress(msg));
            }
        });

        let dl_res = store_download(&bundle_id, &out_file, true, false, None).await;
        ticker.abort();

        let final_res: anyhow::Result<String> = match dl_res {
            Ok(_) => {
                if install_after {
                    let _ = tx.send(AppsAsyncMsg::Progress(format!(
                        "Installing on iPhone: {bundle_id}..."
                    )));
                    match install_ipa(udid.as_deref(), &out_file, true).await {
                        Ok(_) => Ok(format!("Downloaded and installed: {}", out_file.display())),
                        Err(e) => Err(e),
                    }
                } else {
                    Ok(format!("IPA downloaded: {}", out_file.display()))
                }
            }
            Err(e) => Err(e),
        };

        let _ = tx.send(AppsAsyncMsg::ActionDone {
            msg: final_res.map_err(|e| format!("{e:#}")),
            refresh_installed: install_after,
            refresh_docs: None,
        });
    });
}

fn safe_fs_name(s: &str) -> String {
    litunes_core::sanitize_filename(s, "App")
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
            if let Some(val) = line.trim().strip_prefix("XDG_DOCUMENTS_DIR=") {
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

pub fn render_apps_pane(f: &mut Frame, area: Rect, sidebar_idx: usize, state: &AppsManagerState) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(6), Constraint::Length(3)])
        .split(area);

    match sidebar_idx {
        0 => {
            let items: Vec<ListItem> = state
                .installed
                .iter()
                .map(|a| {
                    let docs = if a.file_sharing_enabled { "Docs" } else { "    " };
                    ListItem::new(format!(
                        "{:<9} {:<24} {:<11} [{}] {}",
                        a.app_type, a.name, a.version, docs, a.bundle_id
                    ))
                })
                .collect();
            let mut ls = ListState::default();
            if !items.is_empty() {
                ls.select(Some(state.installed_idx.min(items.len() - 1)));
            }
            let list = List::new(items)
                .block(Block::default().borders(Borders::ALL).title(format!(
                    " Installed Apps — Filter: {:?} ({} items) ",
                    state.filter,
                    state.installed.len()
                )))
                .highlight_style(
                    Style::default().fg(Color::Black).bg(Color::Yellow).add_modifier(Modifier::BOLD),
                );
            f.render_stateful_widget(list, chunks[0], &mut ls);
        }
        1 => {
            let items: Vec<ListItem> = state
                .ipa_entries
                .iter()
                .map(|e| {
                    let icon = if e.is_dir { "📁" } else { "📦" };
                    let sz = if e.is_dir {
                        "<DIR>".to_string()
                    } else {
                        fmt_size(e.size_bytes)
                    };
                    ListItem::new(format!("{icon} {:<50} {:>10}", e.name, sz))
                })
                .collect();
            let mut ls = ListState::default();
            if !items.is_empty() {
                ls.select(Some(state.ipa_idx.min(items.len() - 1)));
            }
            let list = List::new(items)
                .block(Block::default().borders(Borders::ALL).title(format!(
                    " Local IPA Installer — {} ",
                    state.ipa_dir.display()
                )))
                .highlight_style(
                    Style::default().fg(Color::Black).bg(Color::Cyan).add_modifier(Modifier::BOLD),
                );
            f.render_stateful_widget(list, chunks[0], &mut ls);
        }
        2 => {
            let split = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Length(3), Constraint::Min(4)])
                .split(chunks[0]);
            let info = Paragraph::new(format!(
                " Search: '{}'   |   Auth: {}",
                if state.store_query.is_empty() { "-" } else { &state.store_query },
                state.auth_summary
            ))
            .block(Block::default().borders(Borders::ALL).title(" App Store (ipatool + iTunes Search) "));
            f.render_widget(info, split[0]);

            let items: Vec<ListItem> = state
                .store_results
                .iter()
                .map(|r| {
                    let price = if r.formatted_price.is_empty() { "Free" } else { &r.formatted_price };
                    let ver = if r.version.is_empty() { "?" } else { &r.version };
                    ListItem::new(format!(
                        "{:<28} {:<10} {:<8} {}",
                        r.track_name, ver, price, r.bundle_id
                    ))
                })
                .collect();
            let mut ls = ListState::default();
            if !items.is_empty() {
                ls.select(Some(state.store_idx.min(items.len() - 1)));
            }
            let list = List::new(items)
                .block(Block::default().borders(Borders::ALL).title(format!(
                    " Results ({} items) ",
                    state.store_results.len()
                )))
                .highlight_style(
                    Style::default().fg(Color::Black).bg(Color::Yellow).add_modifier(Modifier::BOLD),
                );
            f.render_stateful_widget(list, split[1], &mut ls);
        }
        _ => {
            let items: Vec<ListItem> = state
                .purchased
                .iter()
                .map(|p| {
                    let dt = p.purchase_date.get(..10).unwrap_or(&p.purchase_date);
                    ListItem::new(format!(
                        "{:<30} {:<10} {:<10} {}",
                        p.name, p.version, dt, p.bundle_id
                    ))
                })
                .collect();
            let mut ls = ListState::default();
            if !items.is_empty() {
                ls.select(Some(state.purchased_idx.min(items.len() - 1)));
            }
            let list = List::new(items)
                .block(Block::default().borders(Borders::ALL).title(format!(
                    " Purchased App Store Apps ({} / {}) ",
                    state.purchased.len(),
                    state.purchased_total
                )))
                .highlight_style(
                    Style::default().fg(Color::Black).bg(Color::Green).add_modifier(Modifier::BOLD),
                );
            f.render_stateful_widget(list, chunks[0], &mut ls);
        }
    }

    let bar_spans = if let Some(busy) = &state.busy_msg {
        vec![Span::styled(
            format!(" ⏳ {busy} "),
            Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
        )]
    } else if state.focus_sidebar {
        vec![
            Span::styled(" ↑↓/jk", Style::default().fg(Color::Cyan)),
            Span::raw(": Left sidebar  "),
            Span::styled("Enter", Style::default().fg(Color::Green).add_modifier(Modifier::BOLD)),
            Span::raw(": Enter right pane  "),
            Span::styled("L: Login  ", Style::default().fg(Color::Green)),
            Span::styled("O: Logout  ", Style::default().fg(Color::Red)),
            Span::styled("0-4/Tab", Style::default().fg(Color::Yellow)),
            Span::raw(": Main tab"),
        ]
    } else {
        match sidebar_idx {
            0 => vec![
                Span::styled(" b/Bksp: Sidebar  ", Style::default().fg(Color::Yellow)),
                Span::styled("↑↓/jk: List  ", Style::default().fg(Color::Cyan)),
                Span::styled("f: Filter  ", Style::default().fg(Color::Yellow)),
                Span::styled("x: Uninstall  ", Style::default().fg(Color::Red)),
                Span::styled("r: Refresh", Style::default().fg(Color::Green)),
            ],
            1 => vec![
                Span::styled(" b: Sidebar  ", Style::default().fg(Color::Yellow)),
                Span::styled("Enter/Bksp: Folder  ", Style::default().fg(Color::Cyan)),
                Span::styled("i/Enter: Install .ipa", Style::default().fg(Color::Green)),
            ],
            2 => vec![
                Span::styled(" b/Bksp: Sidebar  ", Style::default().fg(Color::Yellow)),
                Span::styled("/: Search  ", Style::default().fg(Color::Yellow)),
                Span::styled("L: Login  ", Style::default().fg(Color::Green)),
                Span::styled("O: Logout  ", Style::default().fg(Color::Red)),
                Span::styled("a: Auth info  ", Style::default().fg(Color::Cyan)),
                Span::styled("d: Download .ipa  ", Style::default().fg(Color::Green)),
                Span::styled("i: Download+Install", Style::default().fg(Color::Green)),
            ],
            _ => vec![
                Span::styled(" b/Bksp: Sidebar  ", Style::default().fg(Color::Yellow)),
                Span::styled("L: Login  ", Style::default().fg(Color::Green)),
                Span::styled("O: Logout  ", Style::default().fg(Color::Red)),
                Span::styled("d: Download .ipa  ", Style::default().fg(Color::Green)),
                Span::styled("i: Download+Install  ", Style::default().fg(Color::Green)),
                Span::styled("r: Refresh", Style::default().fg(Color::Cyan)),
            ],
        }
    };
    f.render_widget(
        Paragraph::new(Line::from(bar_spans)).block(Block::default().borders(Borders::ALL).title(" Actions ")),
        chunks[1],
    );

    render_apps_modal(f, area, state);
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

fn render_apps_modal(f: &mut Frame, area: Rect, state: &AppsManagerState) {
    match &state.modal {
        AppsModal::None => {}
        AppsModal::ConfirmUninstall { app } => {
            let popup = centered_rect(55, 25, area);
            f.render_widget(Clear, popup);
            let p = Paragraph::new(format!(
                "\nUninstall this app from the device?\n\n  {} ({})\n\n[y / Enter]: Yes   |   [n / Esc]: Cancel",
                app.name, app.bundle_id
            ))
            .wrap(Wrap { trim: true })
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .style(Style::default().bg(Color::Black).fg(Color::Red))
                    .title(" Uninstall App "),
            );
            f.render_widget(p, popup);
        }
        AppsModal::ConfirmDocDelete { item, .. } => {
            let popup = centered_rect(55, 25, area);
            f.render_widget(Clear, popup);
            let p = Paragraph::new(format!(
                "\nDelete this file from the app?\n\n  {}\n\n[y / Enter]: Yes   |   [n / Esc]: Cancel",
                item.title
            ))
            .wrap(Wrap { trim: true })
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .style(Style::default().bg(Color::Black).fg(Color::Red))
                    .title(" Delete File "),
            );
            f.render_widget(p, popup);
        }
        AppsModal::InputPrompt {
            title,
            hint,
            value,
            ..
        } => {
            let popup = centered_rect(65, 26, area);
            f.render_widget(Clear, popup);
            let lines = vec![
                Line::from(hint.as_str()),
                Line::from(""),
                Line::from(vec![
                    Span::raw("  > "),
                    Span::styled(
                        value.as_str(),
                        Style::default().fg(Color::Black).bg(Color::Yellow),
                    ),
                ]),
                Line::from(""),
                Line::from(Span::styled(
                    "  Enter: OK   |   Esc: Cancel",
                    Style::default().fg(Color::DarkGray),
                )),
            ];
            f.render_widget(
                Paragraph::new(lines).block(
                    Block::default()
                        .borders(Borders::ALL)
                        .style(Style::default().bg(Color::Black))
                        .title(format!(" {title} ")),
                ),
                popup,
            );
        }
        AppsModal::StoreLogin {
            step,
            email,
            password,
            code,
        } => {
            let popup = centered_rect(64, 30, area);
            f.render_widget(Clear, popup);
            let (title, prompt, display_val) = match step {
                StoreLoginStep::Email => (
                    " App Store Login (1/2: Apple ID) ",
                    "Enter your Apple ID email:",
                    email.clone(),
                ),
                StoreLoginStep::Password => (
                    " App Store Login (2/2: Password) ",
                    "Enter your Apple ID password (masked):",
                    "*".repeat(password.chars().count()),
                ),
                StoreLoginStep::TwoFactorCode => (
                    " App Store 2FA Verification ",
                    "Enter the 6-digit 2FA code from your Apple device:",
                    code.clone(),
                ),
            };
            let lines = vec![
                Line::from(prompt),
                Line::from(""),
                Line::from(vec![
                    Span::raw("  > "),
                    Span::styled(
                        display_val,
                        Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled("_", Style::default().fg(Color::White)),
                ]),
                Line::from(""),
                Line::from(Span::styled(
                    "[Enter: Next / Submit]   [Esc: Cancel]",
                    Style::default().fg(Color::DarkGray),
                )),
            ];
            f.render_widget(
                Paragraph::new(lines).block(
                    Block::default()
                        .borders(Borders::ALL)
                        .style(Style::default().bg(Color::Black).fg(Color::Green))
                        .title(title),
                ),
                popup,
            );
        }
    }
}
