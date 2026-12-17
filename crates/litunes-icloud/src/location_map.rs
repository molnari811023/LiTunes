//! OpenStreetMap Nominatim reverse geocoding and 3x3 street-level map tile builder.

use anyhow::{Context, Result};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;
use std::path::Path;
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

fn blend_pixel(dst: &mut image::Rgba<u8>, src: [u8; 4]) {
    let sa = src[3] as f32 / 255.0;
    let da = 1.0 - sa;
    dst[0] = (src[0] as f32 * sa + dst[0] as f32 * da).round().clamp(0.0, 255.0) as u8;
    dst[1] = (src[1] as f32 * sa + dst[1] as f32 * da).round().clamp(0.0, 255.0) as u8;
    dst[2] = (src[2] as f32 * sa + dst[2] as f32 * da).round().clamp(0.0, 255.0) as u8;
    dst[3] = 255;
}

fn draw_findmy_marker(img: &mut image::RgbaImage) {
    let cx = 256.0f32;
    let cy = 256.0f32;
    let (w, h) = img.dimensions();
    for y in 0..h {
        for x in 0..w {
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            let dist = (dx * dx + dy * dy).sqrt();
            let px = img.get_pixel_mut(x, y);
            if dist <= 7.0 {
                *px = image::Rgba([0x21, 0x96, 0xf3, 255]);
            } else if dist <= 10.0 {
                *px = image::Rgba([255, 255, 255, 255]);
            } else if (dist - 36.0).abs() <= 1.2 {
                blend_pixel(px, [0x21, 0x96, 0xf3, 115]);
            } else if dist < 36.0 {
                blend_pixel(px, [0x21, 0x96, 0xf3, 41]);
            }
        }
    }
}

/// Downloads a 3x3 grid of OpenStreetMap tiles around `(lat, lon)` at `zoom`, stitches & crops
/// 512x512 centered on the device in pure Rust (`image` crate, zero ImageMagick / temp files),
/// and draws the Find My blue dot + accuracy halo.
pub async fn build_iphone_map(
    lat: f64,
    lon: f64,
    zoom: u8,
    out_png: &Path,
) -> Result<MapBuildResult> {
    let (cx, cy, px, py) = lat_lon_to_tile_pixel(lat, lon, zoom);

    if let Some(parent) = out_png.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("Failed to create output dir {}", parent.display()))?;
    }

    let client = build_http_client()?;
    let max_tile = (1_i32 << zoom) - 1;
    let mut grid = image::RgbaImage::from_pixel(768, 768, image::Rgba([0x1e, 0x22, 0x2a, 255]));
    let mut failed_tiles = 0usize;

    for dy in [-1, 0, 1] {
        for dx in [-1, 0, 1] {
            let tx = (cx + dx).clamp(0, max_tile);
            let ty = (cy + dy).clamp(0, max_tile);
            let url = format!("https://tile.openstreetmap.org/{zoom}/{tx}/{ty}.png");

            let tile_img = match client.get(&url).send().await {
                Ok(resp) if resp.status().is_success() => match resp.bytes().await {
                    Ok(bytes) if bytes.len() > 100 => image::load_from_memory(&bytes).ok(),
                    _ => None,
                },
                _ => None,
            };

            if let Some(img) = tile_img {
                let ox = ((dx + 1) * 256) as i64;
                let oy = ((dy + 1) * 256) as i64;
                image::imageops::overlay(&mut grid, &img.to_rgba8(), ox, oy);
            } else {
                failed_tiles += 1;
            }
        }
    }

    let crop_x = px.clamp(0, 256) as u32;
    let crop_y = py.clamp(0, 256) as u32;
    let mut cropped = image::imageops::crop_imm(&grid, crop_x, crop_y, 512, 512).to_image();
    draw_findmy_marker(&mut cropped);
    cropped
        .save(out_png)
        .with_context(|| format!("Failed to save Find My map PNG to {}", out_png.display()))?;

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
