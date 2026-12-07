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

/// Query current `ipatool auth info --format json`.
pub async fn store_auth_info() -> Result<serde_json::Value> {
    let out = tokio::process::Command::new("ipatool")
        .args(["auth", "info", "--format", "json"])
        .output()
        .await
        .context("running ipatool auth info")?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
        return Ok(v);
    }
    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
    Ok(serde_json::json!({
        "authenticated": false,
        "output": if text.is_empty() { err } else { text },
    }))
}

/// Authenticate with Apple App Store via `ipatool auth login`.
pub async fn store_auth_login(
    email: Option<&str>,
    password: Option<&str>,
    auth_code: Option<&str>,
) -> Result<serde_json::Value> {
    let mut cmd = tokio::process::Command::new("ipatool");
    cmd.args(["auth", "login", "--format", "json"]);
    if let Some(e) = email {
        cmd.args(["-e", e]);
    }
    if let Some(p) = password {
        cmd.args(["-p", p]);
    }
    if let Some(code) = auth_code {
        cmd.args(["--auth-code", code]);
    }

    // If credentials are omitted, let ipatool prompt interactively on the terminal.
    if email.is_none() || password.is_none() {
        let status = cmd.status().await.context("running interactive ipatool auth login")?;
        ensure!(status.success(), "ipatool auth login failed");
        return store_auth_info().await;
    }

    let out = cmd.output().await.context("running ipatool auth login")?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    ensure!(
        out.status.success(),
        "ipatool auth login failed: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(serde_json::from_str(&text)
        .unwrap_or_else(|_| serde_json::json!({ "authenticated": true, "output": text })))
}

/// Revoke saved App Store credentials via `ipatool auth revoke`.
pub async fn store_auth_revoke() -> Result<serde_json::Value> {
    let out = tokio::process::Command::new("ipatool")
        .args(["auth", "revoke", "--format", "json"])
        .output()
        .await
        .context("running ipatool auth revoke")?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    ensure!(
        out.status.success(),
        "ipatool auth revoke failed: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(serde_json::from_str(&text)
        .unwrap_or_else(|_| serde_json::json!({ "revoked": true, "output": text })))
}

fn extract_ipatool_error(stdout: &str, stderr: &str) -> String {
    for line in stdout.lines().rev() {
        let trimmed = line.trim();
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed)
            && let Some(err) = v.get("error").and_then(|e| e.as_str())
        {
            return err.to_string();
        }
    }
    if !stderr.trim().is_empty() {
        return stderr.trim().to_string();
    }
    stdout.trim().to_string()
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

/// List owned / previously purchased App Store apps via `ipatool list-purchases`.
pub async fn store_list_purchases(max_results: usize, page: usize) -> Result<PurchasesReport> {
    let out = tokio::process::Command::new("ipatool")
        .args([
            "list-purchases",
            "-l",
            &max_results.to_string(),
            "-p",
            &page.to_string(),
            "--format",
            "json",
            "--non-interactive",
        ])
        .output()
        .await
        .context("running ipatool list-purchases")?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    ensure!(
        out.status.success(),
        "ipatool list-purchases failed: {}",
        extract_ipatool_error(&stdout, &stderr)
    );
    let mut parsed: PurchasesReport = serde_json::from_str(&stdout)
        .context("parsing ipatool list-purchases JSON")?;
    if parsed.count == 0 {
        parsed.count = parsed.apps.len();
    }
    Ok(parsed)
}

/// Download an `.ipa` from App Store using `ipatool download` and optionally install it onto the iPhone.
pub async fn store_download(
    bundle_id: &str,
    output: &Path,
    purchase: bool,
    install_after: bool,
    udid: Option<&str>,
) -> Result<serde_json::Value> {
    let mut last_err = String::new();
    let mut text = String::new();
    let mut ok = false;

    for attempt in 1..=2 {
        let mut cmd = tokio::process::Command::new("ipatool");
        cmd.args(["download", "-b", bundle_id, "-o"])
            .arg(output)
            .args(["--format", "json", "--non-interactive"]);
        if purchase && attempt == 1 {
            cmd.arg("--purchase");
        }
        let out = cmd.output().await.context("running ipatool download")?;
        text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if out.status.success() {
            ok = true;
            break;
        }
        last_err = extract_ipatool_error(&text, &stderr);
        let transient = last_err.contains("connection reset")
            || last_err.contains("EOF")
            || last_err.contains("timeout")
            || last_err.contains("timed out");
        if !transient || attempt == 2 {
            break;
        }
    }

    ensure!(ok, "ipatool download failed: {last_err}");
    let mut result = serde_json::from_str(&text)
        .unwrap_or_else(|_| serde_json::json!({ "bundle_id": bundle_id, "output": output.display().to_string() }));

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
