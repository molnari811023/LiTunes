//! OpenStreetMap Nominatim reverse geocoding and 3x3 street-level map tile builder.

use anyhow::{Context, Result};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

const USER_AGENT: &str = "LiTunes/0.1 (https://github.com/molnari811023/LiTunes)";

/// Structured reverse-geocoded street-level address (Nominatim JSONv2).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GeoAddress {
    pub country: Option<String>,
    pub country_code: Option<String>,
    pub postcode: Option<String>,
    pub city: Option<String>,
    pub district: Option<String>,
    pub street: Option<String>,
    pub house_number: Option<String>,
    pub poi: Option<String>,
    pub street_full: Option<String>,
    pub short: Option<String>,
    pub display_name: Option<String>,
}

/// Output metadata for a generated Find My street map PNG.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MapBuildResult {
    pub lat: f64,
    pub lon: f64,
    pub zoom: u8,
    pub tile_x: i32,
    pub tile_y: i32,
    pub pixel_x: i32,
    pub pixel_y: i32,
    pub output_path: String,
    pub failed_tiles: usize,
}

#[derive(Debug, Deserialize)]
struct NominatimResponse {
    display_name: Option<String>,
    name: Option<String>,
    address: Option<NominatimAddress>,
}

#[derive(Debug, Deserialize)]
struct NominatimAddress {
    country: Option<String>,
    country_code: Option<String>,
    postcode: Option<String>,
    city: Option<String>,
    town: Option<String>,
    village: Option<String>,
    municipality: Option<String>,
    county: Option<String>,
    suburb: Option<String>,
    city_district: Option<String>,
    neighbourhood: Option<String>,
    quarter: Option<String>,
    road: Option<String>,
    pedestrian: Option<String>,
    footway: Option<String>,
    residential: Option<String>,
    path: Option<String>,
    house_number: Option<String>,
    amenity: Option<String>,
    building: Option<String>,
    shop: Option<String>,
    tourism: Option<String>,
    leisure: Option<String>,
}

fn non_empty(val: Option<String>) -> Option<String> {
    val.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn build_http_client() -> Result<Client> {
    Client::builder()
        .user_agent(USER_AGENT)
        .timeout(Duration::from_secs(12))
        .build()
        .context("Failed to initialize HTTP client")
}

/// Reverse-geocodes GPS coordinates into street & house-number detail via OpenStreetMap Nominatim.
pub async fn reverse_geocode(lat: f64, lon: f64) -> Result<GeoAddress> {
    let client = build_http_client()?;
    let url = format!(
        "https://nominatim.openstreetmap.org/reverse?format=jsonv2&lat={lat:.6}&lon={lon:.6}&zoom=18&addressdetails=1"
    );

    let resp = client
        .get(&url)
        .header("Accept-Language", "hu,de,en")
        .send()
        .await
        .with_context(|| format!("Nominatim request failed for ({lat}, {lon})"))?;

    let status = resp.status();
    if !status.is_success() {
        anyhow::bail!("Nominatim HTTP error {status} for ({lat}, {lon})");
    }

    let raw: NominatimResponse = resp
        .json()
        .await
        .context("Failed to parse Nominatim JSON response")?;

    let addr = raw.address;
    let country = addr.as_ref().and_then(|a| non_empty(a.country.clone()));
    let country_code = addr
        .as_ref()
        .and_then(|a| non_empty(a.country_code.clone()))
        .map(|c| c.to_uppercase());
    let postcode = addr.as_ref().and_then(|a| non_empty(a.postcode.clone()));
    let city = addr.as_ref().and_then(|a| {
        non_empty(a.city.clone())
            .or_else(|| non_empty(a.town.clone()))
            .or_else(|| non_empty(a.village.clone()))
            .or_else(|| non_empty(a.municipality.clone()))
            .or_else(|| non_empty(a.county.clone()))
    });
    let district = addr.as_ref().and_then(|a| {
        non_empty(a.suburb.clone())
            .or_else(|| non_empty(a.city_district.clone()))
            .or_else(|| non_empty(a.neighbourhood.clone()))
            .or_else(|| non_empty(a.quarter.clone()))
    });
    let street = addr.as_ref().and_then(|a| {
        non_empty(a.road.clone())
            .or_else(|| non_empty(a.pedestrian.clone()))
            .or_else(|| non_empty(a.footway.clone()))
            .or_else(|| non_empty(a.residential.clone()))
            .or_else(|| non_empty(a.path.clone()))
    });
    let house_number = addr
        .as_ref()
        .and_then(|a| non_empty(a.house_number.clone()));
    let poi = addr
        .as_ref()
        .and_then(|a| {
            non_empty(a.amenity.clone())
                .or_else(|| non_empty(a.building.clone()))
                .or_else(|| non_empty(a.shop.clone()))
                .or_else(|| non_empty(a.tourism.clone()))
                .or_else(|| non_empty(a.leisure.clone()))
        })
        .or_else(|| non_empty(raw.name));

    let street_full = match (&street, &house_number) {
        (Some(s), Some(h)) => Some(format!("{s} {h}")),
        (Some(s), None) => Some(s.clone()),
        _ => None,
    };

    let mut short_parts = Vec::new();
    if let Some(s) = &street_full {
        short_parts.push(s.clone());
    }
    if let Some(c) = &city {
        short_parts.push(c.clone());
    }
    let short = if short_parts.is_empty() {
        non_empty(raw.display_name.clone())
    } else {
        Some(short_parts.join(", "))
    };

    Ok(GeoAddress {
        country,
        country_code,
        postcode,
        city,
        district,
        street,
        house_number,
        poi,
        street_full,
        short,
        display_name: non_empty(raw.display_name),
    })
}

/// Computes slippy-map Mercator tile `(cx, cy)` and within-tile pixel `(px, py)` for `(lat, lon, zoom)`.
pub fn lat_lon_to_tile_pixel(lat: f64, lon: f64, zoom: u8) -> (i32, i32, i32, i32) {
    let n = 2.0_f64.powi(zoom as i32);
    let clamped_lat = lat.clamp(-85.05112878, 85.05112878);
    let rad = clamped_lat.to_radians();
    let xtile_f = (lon + 180.0) / 360.0 * n;
    let ytile_f = (1.0 - rad.tan().asinh() / PI) / 2.0 * n;
    let cx = xtile_f.floor() as i32;
    let cy = ytile_f.floor() as i32;
    let px = ((xtile_f - cx as f64) * 256.0).round() as i32;
    let py = ((ytile_f - cy as f64) * 256.0).round() as i32;
    (cx, cy, px, py)
}

fn find_magick_bin() -> Result<&'static str> {
    for bin in ["magick", "convert"] {
        if Command::new(bin).arg("-version").output().is_ok() {
            return Ok(bin);
        }
    }
    anyhow::bail!("ImageMagick (`magick` or `convert`) is required to compose the Find My map PNG")
}

/// Downloads a 3x3 grid of OpenStreetMap tiles around `(lat, lon)` at `zoom`, stitches & crops
/// 512x512 centered on the device, and draws the Find My blue dot + accuracy halo.
pub async fn build_iphone_map(
    lat: f64,
    lon: f64,
    zoom: u8,
    out_png: &Path,
) -> Result<MapBuildResult> {
    let magick = find_magick_bin()?;
    let (cx, cy, px, py) = lat_lon_to_tile_pixel(lat, lon, zoom);

    if let Some(parent) = out_png.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("Failed to create output dir {}", parent.display()))?;
        }
    }

    let tmp_dir = std::env::temp_dir().join(format!(
        "litunes_osm_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&tmp_dir)
        .with_context(|| format!("Failed to create temp tile dir {}", tmp_dir.display()))?;

    let client = build_http_client()?;
    let max_tile = (1_i32 << zoom) - 1;
    let mut tile_paths = Vec::with_capacity(9);
    let mut failed_tiles = 0usize;

    for dy in [-1, 0, 1] {
        for dx in [-1, 0, 1] {
            let tx = (cx + dx).clamp(0, max_tile);
            let ty = (cy + dy).clamp(0, max_tile);
            let idx = (dy + 1) * 3 + (dx + 1);
            let tile_path = tmp_dir.join(format!("tile_{idx}.png"));
            let url = format!("https://tile.openstreetmap.org/{zoom}/{tx}/{ty}.png");

            let downloaded = match client.get(&url).send().await {
                Ok(resp) if resp.status().is_success() => match resp.bytes().await {
                    Ok(bytes) if bytes.len() > 100 => std::fs::write(&tile_path, &bytes).is_ok(),
                    _ => false,
                },
                _ => false,
            };

            if !downloaded {
                failed_tiles += 1;
                let status = Command::new(magick)
                    .args(["-size", "256x256", "xc:#1e222a"])
                    .arg(&tile_path)
                    .status()
                    .context("Failed to generate fallback map tile with ImageMagick")?;
                if !status.success() {
                    let _ = std::fs::remove_dir_all(&tmp_dir);
                    anyhow::bail!("ImageMagick failed generating fallback tile");
                }
            }
            tile_paths.push(tile_path);
        }
    }

    let grid_path = tmp_dir.join("grid.png");
    let mut stitch_cmd = Command::new(magick);
    // Stitch 3 rows horizontally, then vertically into a 768x768 grid
    for row in 0..3 {
        stitch_cmd.arg("(");
        for col in 0..3 {
            stitch_cmd.arg(&tile_paths[row * 3 + col]);
        }
        stitch_cmd.arg("+append");
        stitch_cmd.arg(")");
    }
    stitch_cmd.arg("-append").arg(&grid_path);

    let stitch_status = stitch_cmd
        .status()
        .context("Failed to invoke ImageMagick to stitch OSM tiles")?;
    if !stitch_status.success() {
        let _ = std::fs::remove_dir_all(&tmp_dir);
        anyhow::bail!("ImageMagick failed stitching 3x3 OSM tile grid");
    }

    let crop_x = (px).clamp(0, 256);
    let crop_y = (py).clamp(0, 256);
    let crop_geom = format!("512x512+{crop_x}+{crop_y}");

    let draw_status = Command::new(magick)
        .arg(&grid_path)
        .args(["-crop", &crop_geom, "+repage"])
        .args(["-fill", "rgba(33,150,243,0.16)", "-stroke", "rgba(33,150,243,0.45)", "-strokewidth", "1.5", "-draw", "circle 256,256 256,220"])
        .args(["-fill", "#ffffff", "-stroke", "none", "-draw", "circle 256,256 256,246"])
        .args(["-fill", "#2196f3", "-stroke", "none", "-draw", "circle 256,256 256,249"])
        .arg(out_png)
        .status()
        .context("Failed to crop and annotate Find My map PNG")?;

    let _ = std::fs::remove_dir_all(&tmp_dir);

    if !draw_status.success() {
        anyhow::bail!("ImageMagick failed cropping/annotating Find My map PNG");
    }

    Ok(MapBuildResult {
        lat,
        lon,
        zoom,
        tile_x: cx,
        tile_y: cy,
        pixel_x: px,
        pixel_y: py,
        output_path: out_png.display().to_string(),
        failed_tiles,
    })
}

#[cfg(test)]
mod tests {
    use super::lat_lon_to_tile_pixel;

    #[test]
    fn tile_pixel_math_budapest() {
        let (cx, cy, px, py) = lat_lon_to_tile_pixel(47.4979, 19.0402, 16);
        assert_eq!(cx, 36234);
        assert_eq!(cy, 22917);
        assert!((0..=256).contains(&px));
        assert!((0..=256).contains(&py));
    }
}
