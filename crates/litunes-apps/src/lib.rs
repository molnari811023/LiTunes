//! 3. IPA / Apps & App Store module (native installation_proxy + reqwest Store search + ipatool).

use anyhow::{Context, Result, ensure};
use idevice::{
    IdeviceService,
    afc::{AfcClient, opcode::AfcFopenMode},
    installation_proxy::InstallationProxyClient,
};
use litunes_core::connect_provider;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppFilter {
    User,
    System,
    Removable,
    All,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InstalledApp {
    pub bundle_id: String,
    pub name: String,
    pub version: String,
    pub app_type: String,
    pub path: String,
    pub removable: bool,
    pub file_sharing_enabled: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct AppInstallReport {
    pub action: &'static str,
    pub target: String,
    pub ok: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StoreAppResult {
    #[serde(rename = "bundleId", default)]
    pub bundle_id: String,
    #[serde(rename = "trackName", default)]
    pub track_name: String,
    #[serde(rename = "artistName", default)]
    pub artist_name: String,
    #[serde(default)]
    pub version: String,
    #[serde(rename = "formattedPrice", default)]
    pub formatted_price: String,
    #[serde(rename = "trackId", default)]
    pub track_id: u64,
    #[serde(rename = "averageUserRating", default)]
    pub average_user_rating: Option<f64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct StoreSearchReport {
    pub term: String,
    pub country: String,
    pub count: usize,
    pub results: Vec<StoreAppResult>,
}

/// List installed apps natively via `com.apple.mobile.installation_proxy`.
pub async fn list_installed_apps(udid: Option<&str>, filter: AppFilter) -> Result<Vec<InstalledApp>> {
    let (_dev, provider) = connect_provider(udid).await?;
    let mut client = InstallationProxyClient::connect(&*provider)
        .await
        .context("connecting to installation_proxy")?;

    let app_type = match filter {
        AppFilter::User => Some("User"),
        AppFilter::System => Some("System"),
        AppFilter::Removable | AppFilter::All => None,
    };

    let raw = client
        .get_apps(app_type, None)
        .await
        .context("querying installed applications")?;

    let mut apps = Vec::with_capacity(raw.len());
    for (bundle_id, val) in raw {
        let Some(dict) = val.as_dictionary() else {
            continue;
        };
        let name = dict
            .get("CFBundleDisplayName")
            .or_else(|| dict.get("CFBundleName"))
            .and_then(|v| v.as_string())
            .unwrap_or(&bundle_id)
            .to_string();
        let version = dict
            .get("CFBundleShortVersionString")
            .or_else(|| dict.get("CFBundleVersion"))
            .and_then(|v| v.as_string())
            .unwrap_or("")
            .to_string();
        let app_type = dict
            .get("ApplicationType")
            .and_then(|v| v.as_string())
            .unwrap_or("")
            .to_string();
        let path = dict
            .get("Path")
            .and_then(|v| v.as_string())
            .unwrap_or("")
            .to_string();
        let removable = path.starts_with("/private/var/containers/Bundle/Application/");
        let file_sharing_enabled = dict
            .get("UIFileSharingEnabled")
            .and_then(|v| v.as_boolean())
            .unwrap_or(false);

        if filter == AppFilter::Removable && !removable {
            continue;
        }
        apps.push(InstalledApp {
            bundle_id,
            name,
            version,
            app_type,
            path,
            removable,
            file_sharing_enabled,
        });
    }
    apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(apps)
}

/// Stage a local `.ipa` under `/PublicStaging/` and install/upgrade it natively via `installation_proxy`.
pub async fn install_ipa(
    udid: Option<&str>,
    ipa_path: &Path,
    upgrade: bool,
) -> Result<AppInstallReport> {
    let bytes = std::fs::read(ipa_path)
        .with_context(|| format!("reading IPA {}", ipa_path.display()))?;
    ensure!(!bytes.is_empty(), "IPA {} is empty", ipa_path.display());
    let name = ipa_path
        .file_name()
        .and_then(|s| s.to_str())
        .context("IPA path has no filename")?;

    let (_dev, provider) = connect_provider(udid).await?;
    let mut afc = AfcClient::connect(&*provider)
        .await
        .context("connecting AFC to stage IPA")?;
    let _ = afc.mk_dir("/PublicStaging").await;
    let staged = format!("/PublicStaging/{name}");
    let _ = afc.remove(&staged).await;
    let mut fd = afc.open(&staged, AfcFopenMode::WrOnly).await?;
    fd.write_entire(&bytes).await?;
    let _ = fd.close().await;

    let mut proxy = InstallationProxyClient::connect(&*provider)
        .await
        .context("connecting to installation_proxy")?;
    if upgrade {
        proxy
            .upgrade(&staged, None)
            .await
            .context("upgrading IPA on device")?;
    } else {
        proxy
            .install(&staged, None)
            .await
            .context("installing IPA on device")?;
    }
    let _ = afc.remove(&staged).await;

    Ok(AppInstallReport {
        action: if upgrade { "upgrade" } else { "install" },
        target: ipa_path.display().to_string(),
        ok: true,
    })
}

/// Uninstall an app natively via `installation_proxy`.
pub async fn uninstall_app(udid: Option<&str>, bundle_id: &str) -> Result<AppInstallReport> {
    let (_dev, provider) = connect_provider(udid).await?;
    let mut proxy = InstallationProxyClient::connect(&*provider)
        .await
        .context("connecting to installation_proxy")?;
    proxy
        .uninstall(bundle_id, None)
        .await
        .with_context(|| format!("uninstalling '{bundle_id}'"))?;
    Ok(AppInstallReport {
        action: "uninstall",
        target: bundle_id.to_string(),
        ok: true,
    })
}

/// Search the iOS App Store via iTunes Search API (pure Rust `reqwest`).
pub async fn store_search(term: &str, country: &str, limit: usize) -> Result<StoreSearchReport> {
    #[derive(Deserialize)]
    struct ApiResp {
        results: Vec<StoreAppResult>,
    }
    let resp: ApiResp = reqwest::Client::new()
        .get("https://itunes.apple.com/search")
        .query(&[
            ("term", term),
            ("country", country),
            ("entity", "software"),
            ("limit", &limit.clamp(1, 50).to_string()),
        ])
        .header("User-Agent", "LiTunes/0.1")
        .send()
        .await
        .context("querying App Store search API")?
        .error_for_status()?
        .json()
        .await
        .context("decoding App Store search JSON")?;
    Ok(StoreSearchReport {
        term: term.to_string(),
        country: country.to_string(),
        count: resp.results.len(),
        results: resp.results,
    })
}

fn ipatool_data_dir() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("HOME")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(std::env::temp_dir)
                .join(".local/share")
        });
    base.join("litunes/ipatool")
}

fn open_ipatool_store() -> Result<(std::path::PathBuf, ipatool_core::account_store::AccountStore)> {
    let dir = ipatool_data_dir();
    std::fs::create_dir_all(&dir)?;
    let store = ipatool_core::account_store::AccountStore::open_in(&dir)
        .context("opening native ipatool account store")?;
    Ok((dir, store))
}

fn build_ipatool_client(
    data_dir: &Path,
    cookie_path: Option<&Path>,
) -> Result<ipatool_core::client::AppleClient> {
    let machine = ipatool_core::guid::generate_machine_identity_in(data_dir)
        .context("generating machine identity for App Store")?;
    let cache_dir = data_dir.join("cache");
    std::fs::create_dir_all(&cache_dir)?;
    let client = ipatool_core::client::AppleClient::new(machine, cookie_path, cache_dir)
        .context("creating App Store AppleClient")?
        .with_adi_state_dir(data_dir.join("adi"));
    Ok(client)
}

fn load_active_ipatool_session() -> Result<(
    std::path::PathBuf,
    ipatool_core::account_store::AccountStore,
    ipatool_core::model::AccountMetadata,
    ipatool_core::model::Account,
    ipatool_core::client::AppleClient,
)> {
    let (dir, store) = open_ipatool_store()?;
    let meta = store
        .resolve(None)
        .context("No App Store account signed in — run `litunes apps store-login`")?;
    let account = store
        .load_account(&meta.id)
        .context("loading App Store credentials")?
        .ok_or_else(|| anyhow::anyhow!("Saved App Store credentials missing — run `litunes apps store-login`"))?;
    let cookie_path = store.cookie_path_for(&meta.id);
    let mut client = build_ipatool_client(&dir, Some(&cookie_path))?;
    client.set_account(account.clone());
    Ok((dir, store, meta, account, client))
}

/// Query current native App Store authentication info (pure-Rust `ipatool-core`).
pub async fn store_auth_info() -> Result<serde_json::Value> {
    let (_dir, store) = open_ipatool_store()?;
    match store.resolve(None) {
        Ok(meta) => {
            let summary = store.summary_for(&meta);
            Ok(serde_json::json!({
                "authenticated": true,
                "email": summary.email,
                "name": summary.name,
                "storeFront": summary.store_front,
            }))
        }
        Err(_) => Ok(serde_json::json!({
            "authenticated": false,
            "output": "Not signed in to App Store. Run `litunes apps store-login`.",
        })),
    }
}

/// Authenticate with Apple App Store natively via `ipatool-core`.
pub async fn store_auth_login(
    email: Option<&str>,
    password: Option<&str>,
    auth_code: Option<&str>,
) -> Result<serde_json::Value> {
    use std::io::Write;
    let email = match email.map(str::trim).filter(|s| !s.is_empty()) {
        Some(e) => e.to_string(),
        None => {
            eprint!("App Store Apple ID: ");
            std::io::stderr().flush()?;
            let mut buf = String::new();
            std::io::stdin().read_line(&mut buf)?;
            let trimmed = buf.trim().to_string();
            ensure!(!trimmed.is_empty(), "Apple ID cannot be empty");
            trimmed
        }
    };
    let password = match password.filter(|s| !s.is_empty()) {
        Some(p) => p.to_string(),
        None => rpassword::prompt_password(format!("Password for {email}: "))
            .context("reading App Store password")?,
    };
    ensure!(!password.is_empty(), "Password cannot be empty");

    let (dir, store) = open_ipatool_store()?;
    let client = build_ipatool_client(&dir, None)?;
    let bag = ipatool_core::api::bag::fetch_bag(&client)
        .await
        .context("fetching Apple Store bag")?;
    client.set_amd_finish_url(bag.amd_finish_url.clone()).await;

    let signer = ipatool_core::sap::new_default_signer(&client, &bag.sap, client.hardware_id())
        .await
        .context("establishing App Store SAP signing session")?;
    let signer_ref: Option<&dyn ipatool_core::sap::ActionSigner> = Some(&signer);

    let mut account = match ipatool_core::api::auth::login(
        &client,
        &email,
        &password,
        auth_code,
        &bag.auth_endpoint,
        signer_ref,
    )
    .await
    {
        Ok(acc) => acc,
        Err(ipatool_core::error::ClientError::Store(
            ipatool_core::error::StoreError::AuthCodeRequired,
        )) if auth_code.is_none() => {
            eprint!("Two-factor code (6 digits): ");
            std::io::stderr().flush()?;
            let mut buf = String::new();
            std::io::stdin().read_line(&mut buf)?;
            let code = buf.trim();
            ensure!(!code.is_empty(), "2FA code required");
            ipatool_core::api::auth::login(
                &client,
                &email,
                &password,
                Some(code),
                &bag.auth_endpoint,
                signer_ref,
            )
            .await
            .context("App Store login with 2FA code failed")?
        }
        Err(e) => return Err(e).context("App Store login failed"),
    };

    account.password = Some(password);
    let outcome = store
        .upsert_login(&account, None, true)
        .context("saving App Store credentials")?;
    let cookie_path = store.cookie_path_for(&outcome.metadata.id);
    let _ = client.save_cookies(&cookie_path);

    Ok(serde_json::json!({
        "authenticated": true,
        "email": outcome.summary.email,
        "name": outcome.summary.name,
        "storeFront": outcome.summary.store_front,
    }))
}

/// Non-interactive App Store login result for TUI/GUI callers.
#[derive(Clone, Debug)]
pub enum StoreLoginOutcome {
    Authenticated(serde_json::Value),
    TwoFactorRequired,
}

/// Non-interactive App Store login step (never reads from stdin; safe for TUI/GUI).
pub async fn store_auth_login_step(
    email: &str,
    password: &str,
    auth_code: Option<&str>,
) -> Result<StoreLoginOutcome> {
    let email = email.trim();
    ensure!(!email.is_empty(), "Apple ID cannot be empty");
    ensure!(!password.is_empty(), "Password cannot be empty");

    let (dir, store) = open_ipatool_store()?;
    let client = build_ipatool_client(&dir, None)?;
    let bag = ipatool_core::api::bag::fetch_bag(&client)
        .await
        .context("fetching Apple Store bag")?;
    client.set_amd_finish_url(bag.amd_finish_url.clone()).await;

    let signer = ipatool_core::sap::new_default_signer(&client, &bag.sap, client.hardware_id())
        .await
        .context("establishing App Store SAP signing session")?;
    let signer_ref: Option<&dyn ipatool_core::sap::ActionSigner> = Some(&signer);

    let mut account = match ipatool_core::api::auth::login(
        &client,
        email,
        password,
        auth_code,
        &bag.auth_endpoint,
        signer_ref,
    )
    .await
    {
        Ok(acc) => acc,
        Err(ipatool_core::error::ClientError::Store(
            ipatool_core::error::StoreError::AuthCodeRequired,
        )) if auth_code.is_none() => {
            return Ok(StoreLoginOutcome::TwoFactorRequired);
        }
        Err(e) => return Err(e).context("App Store login failed"),
    };

    account.password = Some(password.to_string());
    let outcome = store
        .upsert_login(&account, None, true)
        .context("saving App Store credentials")?;
    let cookie_path = store.cookie_path_for(&outcome.metadata.id);
    let _ = client.save_cookies(&cookie_path);

    Ok(StoreLoginOutcome::Authenticated(serde_json::json!({
        "authenticated": true,
        "email": outcome.summary.email,
        "name": outcome.summary.name,
        "storeFront": outcome.summary.store_front,
    })))
}

/// Revoke saved native App Store credentials.
pub async fn store_auth_revoke() -> Result<serde_json::Value> {
    let (_dir, store) = open_ipatool_store()?;
    let count = store.revoke_all().context("revoking App Store accounts")?;
    Ok(serde_json::json!({
        "revoked": true,
        "count": count,
    }))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PurchasedApp {
    #[serde(rename = "bundleID", default)]
    pub bundle_id: String,
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub price: f64,
    #[serde(rename = "purchaseDate", default)]
    pub purchase_date: String,
    #[serde(default)]
    pub platforms: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PurchasesReport {
    #[serde(default)]
    pub count: usize,
    #[serde(default)]
    pub page: usize,
    #[serde(rename = "totalCount", default)]
    pub total_count: usize,
    #[serde(default)]
    pub apps: Vec<PurchasedApp>,
}

/// List owned / previously purchased App Store apps natively via `ipatool-core`.
pub async fn store_list_purchases(max_results: usize, page: usize) -> Result<PurchasesReport> {
    let (_dir, _store, _meta, account, client) = load_active_ipatool_session()?;
    let all_apps = ipatool_core::api::purchases::list_all_purchases(&client, &account)
        .await
        .context("listing App Store purchases")?;
    let total_count = all_apps.len();
    let page_num = page.max(1);
    let limit = max_results.max(1);
    let start = (page_num - 1) * limit;
    let apps: Vec<PurchasedApp> = all_apps
        .into_iter()
        .skip(start)
        .take(limit)
        .map(|a| PurchasedApp {
            bundle_id: a.bundle_id,
            id: a.id,
            name: a.name,
            version: a.version.unwrap_or_default(),
            price: 0.0,
            purchase_date: a.purchase_date.unwrap_or_default(),
            platforms: a
                .platforms
                .into_iter()
                .map(|p| p.display_name().to_string())
                .collect(),
        })
        .collect();
    Ok(PurchasesReport {
        count: apps.len(),
        page: page_num,
        total_count,
        apps,
    })
}

/// Download an `.ipa` from the App Store natively via `ipatool-core` and optionally install it onto the iPhone.
pub async fn store_download(
    bundle_id: &str,
    output: &Path,
    purchase: bool,
    install_after: bool,
    udid: Option<&str>,
) -> Result<serde_json::Value> {
    let (_dir, _store, _meta, account, client) = load_active_ipatool_session()?;
    let platform = ipatool_core::model::Platform::default();
    let app = ipatool_core::api::lookup::lookup(&client, bundle_id, &account.store_front, platform)
        .await
        .with_context(|| format!("looking up App Store bundle '{bundle_id}'"))?
        .ok_or_else(|| anyhow::anyhow!("App Store bundle '{bundle_id}' not found"))?;

    if purchase {
        let _ = ipatool_core::api::purchase::purchase(&client, app.id, &account).await;
    }

    let item = ipatool_core::api::download::get_download_info_for_platform(
        &client,
        app.id,
        &account,
        None,
        platform,
    )
    .await
    .with_context(|| format!("fetching download info for '{bundle_id}' (id={})", app.id))?;

    if let Some(parent) = output.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }

    ipatool_core::api::download::download_file(&client, &item.url, output, false)
        .await
        .context("downloading IPA binary from Apple CDN")?;

    ipatool_core::ipa::patch::patch_ipa_in_place(output, &item, &account.email)
        .context("injecting iTunesMetadata.plist & SINF into IPA")?;

    let mut result = serde_json::json!({
        "bundle_id": bundle_id,
        "app_id": app.id,
        "name": app.name,
        "output": output.display().to_string(),
    });

    if install_after {
        let install_rep = install_ipa(udid, output, true).await?;
        if let Some(obj) = result.as_object_mut() {
            obj.insert(
                "install".to_string(),
                serde_json::to_value(&install_rep).unwrap_or(serde_json::Value::Null),
            );
        }
    }
    Ok(result)
}
