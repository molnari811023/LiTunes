//! SpringBoard previews (lockscreen/homescreen PNG), app icons, and layout JSON
//! via `com.apple.springboardservices` (works without Developer Mode).

use anyhow::{Context, Result};
use idevice::{IdeviceService, springboardservices::SpringBoardServicesClient};
use litunes_core::connect_provider;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewMode {
    Homescreen,
    Lockscreen,
    Auto,
}

#[derive(Clone, Debug, Serialize)]
pub struct WallpaperPreviewReport {
    pub mode: PreviewMode,
    pub output: String,
    pub bytes: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct AppIconReport {
    pub bundle_id: String,
    pub output: String,
    pub bytes: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct SpringBoardLayoutReport {
    pub page_count: usize,
    pub pages: serde_json::Value,
}

pub async fn preview_wallpaper(
    udid: Option<&str>,
    mode: PreviewMode,
    output: &Path,
) -> Result<WallpaperPreviewReport> {
    let (_dev, provider) = connect_provider(udid).await?;
    let mut sb = SpringBoardServicesClient::connect(&*provider)
        .await
        .context("connecting to springboardservices")?;

    let (actual_mode, png_bytes) = match mode {
        PreviewMode::Homescreen => (
            PreviewMode::Homescreen,
            sb.get_home_screen_wallpaper_preview_pngdata()
                .await
                .context("reading homescreen wallpaper preview")?,
        ),
        PreviewMode::Lockscreen => (
            PreviewMode::Lockscreen,
            sb.get_lock_screen_wallpaper_preview_pngdata()
                .await
                .context("reading lockscreen wallpaper preview")?,
        ),
        PreviewMode::Auto => match sb.get_lock_screen_wallpaper_preview_pngdata().await {
            Ok(b) => (PreviewMode::Lockscreen, b),
            Err(_) => (
                PreviewMode::Homescreen,
                sb.get_home_screen_wallpaper_preview_pngdata()
                    .await
                    .context("reading homescreen wallpaper preview")?,
            ),
        },
    };

    if let Some(parent) = output.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(output, &png_bytes)
        .with_context(|| format!("writing wallpaper preview to {}", output.display()))?;

    Ok(WallpaperPreviewReport {
        mode: actual_mode,
        output: output.display().to_string(),
        bytes: png_bytes.len(),
    })
}

pub async fn export_app_icon(
    udid: Option<&str>,
    bundle_id: &str,
    output: &Path,
) -> Result<AppIconReport> {
    let (_dev, provider) = connect_provider(udid).await?;
    let mut sb = SpringBoardServicesClient::connect(&*provider)
        .await
        .context("connecting to springboardservices")?;
    let png_bytes = sb
        .get_icon_pngdata(bundle_id.to_string())
        .await
        .with_context(|| format!("reading icon PNG for '{bundle_id}'"))?;

    if let Some(parent) = output.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(output, &png_bytes)
        .with_context(|| format!("writing icon to {}", output.display()))?;

    Ok(AppIconReport {
        bundle_id: bundle_id.to_string(),
        output: output.display().to_string(),
        bytes: png_bytes.len(),
    })
}

pub async fn read_icon_layout(udid: Option<&str>) -> Result<SpringBoardLayoutReport> {
    let (_dev, provider) = connect_provider(udid).await?;
    let mut sb = SpringBoardServicesClient::connect(&*provider)
        .await
        .context("connecting to springboardservices")?;
    let raw = sb
        .get_icon_state(Some("2"))
        .await
        .context("reading SpringBoard icon state")?;
    let json = serde_json::to_value(&raw).context("converting icon state to JSON")?;
    let page_count = json.as_array().map(|a| a.len()).unwrap_or(0);
    Ok(SpringBoardLayoutReport {
        page_count,
        pages: json,
    })
}
