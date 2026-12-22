//! Unified `com.apple.atc` + Grappa `.cig` upload (`add`) and deletion (`remove`)
//! for Music, Audiobooks, Movies, Podcasts, and Ringtones.

use crate::MediaKind;
use crate::atc::{
    AtcClient, command_name, dict, ensure_dir, fnv1a_nonzero_u32, random_four_letters,
    random_nonzero_i64, read_db_info_over_afc, read_library_id_or_default,
    read_next_artwork_cache_id_over_afc, remove_if_exists, write_afc_file,
};
use crate::cover::{
    CoverSelection, DEFAULT_MAX_PX, NormalizedCover, normalize_for_device, select_cover,
};
use crate::signing::{FixedHostSession, HOST_REQUEST};
use anyhow::{Context, Result, bail, ensure};
use idevice::IdeviceService;
use litunes_core::connect_provider;
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::tag::Accessor;
use plist::{Date, Dictionary, Value};
use serde::Serialize;
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::time::{Instant, timeout_at};

const SESSION_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Clone, Debug, Serialize)]
pub struct AddedMediaItem {
    pub pid: i64,
    pub track_id_hex: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub track_number: u32,
    pub ext: String,
    pub has_cover: bool,
    /// Detected cover source format (`jpeg`, `png`, `tiff`, ...).
    pub cover_source: Option<String>,
    /// True when the cover was re-encoded to JPEG before upload.
    pub cover_converted: bool,
    /// Why a cover was present but could not be prepared, if applicable.
    pub cover_skipped: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct MediaAddReport {
    pub kind: MediaKind,
    pub added_count: usize,
    pub items: Vec<AddedMediaItem>,
    /// Read-back verification; `None` for categories without a Media catalogue.
    pub verification: Option<crate::verify::MediaVerifyReport>,
}

/// Per-asset upload progress for the TUI bottom bar. `done` counts assets the
/// device has acknowledged, `total` is the prepared item count.
#[derive(Clone, Debug, Serialize)]
pub struct MediaAddProgress {
    pub done: usize,
    pub total: usize,
    pub phase: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct MediaRemoveReport {
    pub kind: MediaKind,
    pub removed_count: usize,
    pub removed_pids: Vec<i64>,
}

struct PreparedItem {
    pid: i64,
    title: String,
    artist: String,
    album: String,
    genre: String,
    track_number: u32,
    total_time_ms: u64,
    sample_rate: f64,
    bit_rate: u32,
    audio_format: u64,
    ext: String,
    bytes: Vec<u8>,
    cover: Option<NormalizedCover>,
    cover_skipped: Option<String>,
    artwork_cache_id: u32,
}

fn kind_flag_key(kind: MediaKind) -> Result<&'static str> {
    match kind {
        MediaKind::Music => Ok("is_song"),
        MediaKind::Audiobook => Ok("is_audio_book"),
        MediaKind::Movie => Ok("is_movie"),
        MediaKind::Podcast => Ok("is_podcast"),
        MediaKind::Ringtone => Ok("is_ringtone"),
        _ => bail!("{kind:?} does not use ATC Media sync"),
    }
}

fn kind_dataclass(kind: MediaKind) -> &'static str {
    if kind == MediaKind::Ringtone {
        "Ringtone"
    } else {
        "Media"
    }
}

fn kind_sync_dir(kind: MediaKind) -> &'static str {
    if kind == MediaKind::Ringtone {
        "/iTunes_Control/Ringtones/Sync"
    } else {
        "/iTunes_Control/Sync/Media"
    }
}

fn kind_airlock_dir(kind: MediaKind) -> &'static str {
    if kind == MediaKind::Ringtone {
        "/Airlock/Ringtone"
    } else {
        "/Airlock/Media"
    }
}

fn kind_location_kind(kind: MediaKind, ext: &str) -> &'static str {
    match kind {
        MediaKind::Movie => "MPEG-4 video file",
        MediaKind::Ringtone => "Ringtone",
        _ if ext.eq_ignore_ascii_case("m4a") || ext.eq_ignore_ascii_case("m4b") => "AAC audio file",
        _ => "MPEG audio file",
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct LocalAudioTagInspection {
    pub path: String,
    pub extension: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub genre: Option<String>,
    pub track_number: Option<u32>,
    pub has_cover: bool,
    pub tag_warnings: Vec<String>,
}

fn sanitize_tag_str(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .filter(|&c| c != '\0' && !c.is_control())
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || trimmed.chars().all(|c| c == '\u{FFFD}' || c == '?') {
        return None;
    }
    Some(trimmed.to_string())
}

fn infer_from_filename_and_parent(
    path: &Path,
) -> (Option<String>, String, Option<String>, Option<u32>) {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Media")
        .trim();

    let mut track_num = None;
    let mut rest = stem;
    if let Some((prefix, after)) = stem.split_once(" - ") {
        if let Ok(n) = prefix.trim().parse::<u32>() {
            track_num = Some(n);
            rest = after.trim();
        }
    } else if let Some((prefix, after)) = stem.split_once(". ") {
        if let Ok(n) = prefix.trim().parse::<u32>() {
            track_num = Some(n);
            rest = after.trim();
        }
    }

    let (inferred_artist, inferred_title) = if let Some((a, t)) = rest.split_once(" - ") {
        let a_clean = a.trim();
        let t_clean = t.trim();
        if !a_clean.is_empty() && !t_clean.is_empty() {
            (Some(a_clean.to_string()), t_clean.to_string())
        } else {
            (None, rest.to_string())
        }
    } else {
        (None, rest.to_string())
    };

    let inferred_album = path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .map(str::trim)
        .filter(|dir| {
            !dir.is_empty()
                && !matches!(
                    dir.to_ascii_lowercase().as_str(),
                    "music"
                        | "zenék"
                        | "downloads"
                        | "letöltések"
                        | "desktop"
                        | "asztal"
                        | "tmp"
                        | "/"
                )
        })
        .map(ToString::to_string);

    (inferred_artist, inferred_title, inferred_album, track_num)
}

/// Inspects an audio/video file's ID3/MP4 tags, applies sanitization and filename/folder fallback,
/// and reports any broken or missing tag warnings.
pub fn inspect_local_media_tags(path: &Path) -> LocalAudioTagInspection {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();

    let (inferred_artist, inferred_title, inferred_album, inferred_track) =
        infer_from_filename_and_parent(path);

    let mut warnings = Vec::new();
    let probed = lofty::probe::Probe::open(path)
        .ok()
        .and_then(|p| p.read().ok());
    if probed.is_none() {
        warnings.push(
            "Nem sikerült beolvasni az ID/konténer taget (hiányzó vagy sérült tag)".to_string(),
        );
    }
    let tag = probed
        .as_ref()
        .and_then(|t| t.primary_tag().or_else(|| t.first_tag()));

    let raw_title = tag.and_then(|t| t.title().map(|s| s.into_owned()));
    if raw_title.as_deref().is_some_and(|s| s.contains('\u{FFFD}')) {
        warnings.push("Hibás karakterkódolás a Cím (Title) tagben".to_string());
    }
    let title = raw_title
        .as_deref()
        .and_then(sanitize_tag_str)
        .unwrap_or_else(|| {
            warnings.push("Hiányzó Cím tag (fájlnévből pótolva)".to_string());
            inferred_title.clone()
        });

    let raw_artist = tag.and_then(|t| t.artist().map(|s| s.into_owned()));
    if raw_artist
        .as_deref()
        .is_some_and(|s| s.contains('\u{FFFD}'))
    {
        warnings.push("Hibás karakterkódolás az Előadó (Artist) tagben".to_string());
    }
    let artist = raw_artist
        .as_deref()
        .and_then(sanitize_tag_str)
        .unwrap_or_else(|| {
            warnings.push("Hiányzó Előadó tag".to_string());
            inferred_artist.unwrap_or_else(|| "Unknown Artist".to_string())
        });

    let raw_album = tag.and_then(|t| t.album().map(|s| s.into_owned()));
    if raw_album.as_deref().is_some_and(|s| s.contains('\u{FFFD}')) {
        warnings.push("Hibás karakterkódolás az Album tagben".to_string());
    }
    let album = raw_album
        .as_deref()
        .and_then(sanitize_tag_str)
        .or(inferred_album)
        .unwrap_or_else(|| {
            warnings.push("Hiányzó Album tag".to_string());
            title.clone()
        });

    let genre = tag
        .and_then(|t| t.genre().map(|s| s.into_owned()))
        .as_deref()
        .and_then(sanitize_tag_str);
    let track_number = tag.and_then(|t| t.track()).or(inferred_track);
    let has_cover = tag.is_some_and(|t| !t.pictures().is_empty());

    LocalAudioTagInspection {
        path: path.display().to_string(),
        extension: ext,
        title,
        artist,
        album,
        genre,
        track_number,
        has_cover,
        tag_warnings: warnings,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum VideoConvertMode {
    Passthrough,
    Remux { hevc_tag: bool },
    AudioOnly { hevc_tag: bool },
    FullTranscode,
}

fn decide_ios_video_mode(
    ext: &str,
    v_codec: Option<&str>,
    pix_fmt: Option<&str>,
    a_codec: Option<&str>,
) -> VideoConvertMode {
    let is_mp4_container = matches!(ext, "mp4" | "m4v");
    let video_ok = matches!(v_codec, Some("h264" | "hevc" | "h265"))
        && matches!(pix_fmt, None | Some("yuv420p" | "yuvj420p"));
    let hevc_tag = matches!(v_codec, Some("hevc" | "h265"));
    let audio_ok = matches!(a_codec, None | Some("aac"));

    if is_mp4_container && video_ok && audio_ok {
        VideoConvertMode::Passthrough
    } else if video_ok && audio_ok {
        VideoConvertMode::Remux { hevc_tag }
    } else if video_ok {
        VideoConvertMode::AudioOnly { hevc_tag }
    } else {
        VideoConvertMode::FullTranscode
    }
}

fn probe_video_streams(path: &Path) -> (Option<String>, Option<String>, Option<String>) {
    let Ok(out) = std::process::Command::new("ffprobe")
        .args(["-v", "quiet", "-print_format", "json", "-show_streams"])
        .arg(path)
        .output()
    else {
        return (None, None, None);
    };
    if !out.status.success() {
        return (None, None, None);
    }
    let Ok(val) = serde_json::from_slice::<serde_json::Value>(&out.stdout) else {
        return (None, None, None);
    };
    let Some(streams) = val.get("streams").and_then(|s| s.as_array()) else {
        return (None, None, None);
    };
    let mut v_codec = None;
    let mut pix_fmt = None;
    let mut a_codec = None;
    for s in streams {
        match s.get("codec_type").and_then(|v| v.as_str()) {
            Some("video") if v_codec.is_none() => {
                v_codec = s
                    .get("codec_name")
                    .and_then(|v| v.as_str())
                    .map(|c| c.to_ascii_lowercase());
                pix_fmt = s
                    .get("pix_fmt")
                    .and_then(|v| v.as_str())
                    .map(|p| p.to_ascii_lowercase());
            }
            Some("audio") if a_codec.is_none() => {
                a_codec = s
                    .get("codec_name")
                    .and_then(|v| v.as_str())
                    .map(|c| c.to_ascii_lowercase());
            }
            _ => {}
        }
    }
    (v_codec, pix_fmt, a_codec)
}

fn convert_video_for_ios_apple_tv(path: &Path, ext: &str) -> Result<Option<Vec<u8>>> {
    let (v_codec, pix_fmt, a_codec) = probe_video_streams(path);
    let mode = decide_ios_video_mode(
        ext,
        v_codec.as_deref(),
        pix_fmt.as_deref(),
        a_codec.as_deref(),
    );
    if mode == VideoConvertMode::Passthrough {
        return Ok(None);
    }

    let tmp_mp4 = std::env::temp_dir().join(format!(
        "litunes-ios-tv-{}-{}.mp4",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));

    let mut cmd = std::process::Command::new("ffmpeg");
    cmd.args(["-y", "-v", "error", "-i"])
        .arg(path)
        .args(["-map", "0:v:0", "-map", "0:a:0?"]);

    match mode {
        VideoConvertMode::Passthrough => unreachable!(),
        VideoConvertMode::Remux { hevc_tag } => {
            cmd.args(["-c", "copy"]);
            if hevc_tag {
                cmd.args(["-tag:v", "hvc1"]);
            }
        }
        VideoConvertMode::AudioOnly { hevc_tag } => {
            cmd.args(["-c:v", "copy"]);
            if hevc_tag {
                cmd.args(["-tag:v", "hvc1"]);
            }
            cmd.args(["-c:a", "aac", "-b:a", "192k", "-ac", "2"]);
        }
        VideoConvertMode::FullTranscode => {
            cmd.args([
                "-c:v", "libx264", "-pix_fmt", "yuv420p", "-profile:v", "high", "-level", "4.1",
                "-crf", "20", "-preset", "veryfast", "-c:a", "aac", "-b:a", "192k", "-ac", "2",
            ]);
        }
    }
    cmd.args(["-movflags", "+faststart"]).arg(&tmp_mp4);

    let status = cmd
        .status()
        .context("running ffmpeg to convert video for iOS Apple TV app")?;
    ensure!(
        status.success(),
        "ffmpeg failed converting {} to iOS-compatible MP4",
        path.display()
    );
    let bytes = std::fs::read(&tmp_mp4)?;
    let _ = std::fs::remove_file(&tmp_mp4);
    ensure!(!bytes.is_empty(), "converted MP4 output is empty");
    Ok(Some(bytes))
}

fn prepare_media_item(
    kind: MediaKind,
    path: &Path,
    default_track: u32,
    album_override: Option<&str>,
    artist_override: Option<&str>,
) -> Result<PreparedItem> {
    let insp = inspect_local_media_tags(path);
    let ext = insp.extension.clone();

    let probed = lofty::probe::Probe::open(path)
        .ok()
        .and_then(|p| p.read().ok());
    let tag = probed
        .as_ref()
        .and_then(|t| t.primary_tag().or_else(|| t.first_tag()));

    let title = insp.title;
    let artist = artist_override
        .and_then(sanitize_tag_str)
        .unwrap_or(insp.artist);
    let album = album_override
        .and_then(sanitize_tag_str)
        .unwrap_or(insp.album);
    let genre = insp.genre.unwrap_or_else(|| match kind {
        MediaKind::Audiobook => "Audiobook".into(),
        MediaKind::Podcast => "Podcast".into(),
        MediaKind::Ringtone => "Ringtone".into(),
        MediaKind::Movie => "Movie".into(),
        _ => "Music".into(),
    });
    let track_number = insp.track_number.unwrap_or(default_track);
    // Pick the front cover and normalize any JPEG/PNG/GIF/BMP/TIFF/WebP image
    // to a white-flattened JPEG. A cover failure never drops the track.
    let (cover, cover_skipped) = match tag.map(|t| select_cover(t.pictures())) {
        Some(CoverSelection::Chosen(raw)) => match normalize_for_device(&raw, DEFAULT_MAX_PX) {
            Ok(normalized) => (Some(normalized), None),
            Err(err) => (None, Some(format!("cover skipped: {err}"))),
        },
        Some(CoverSelection::None { reason }) => (None, Some(format!("cover skipped: {reason}"))),
        None => (None, None),
    };

    // Audiobooks from MP3 are transcoded to M4B via ffmpeg so Apple Books accepts them.
    let (final_ext, bytes, props_opt) = if kind == MediaKind::Audiobook && ext == "mp3" {
        let tmp_m4b = std::env::temp_dir().join(format!(
            "litunes-mp3-m4b-{}-{}.m4b",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let status = std::process::Command::new("ffmpeg")
            .args(["-y", "-v", "error", "-i"])
            .arg(path)
            .args(["-vn", "-c:a", "aac", "-b:a", "64k", "-f", "mp4"])
            .arg(&tmp_m4b)
            .status()
            .context("running ffmpeg to convert MP3 audiobook to M4B")?;
        ensure!(status.success(), "ffmpeg failed converting MP3 audiobook");
        let b = std::fs::read(&tmp_m4b)?;
        let p2 = lofty::probe::Probe::open(&tmp_m4b)
            .ok()
            .and_then(|p| p.read().ok());
        let _ = std::fs::remove_file(&tmp_m4b);
        ("m4b".to_string(), b, p2)
    } else if kind == MediaKind::Movie {
        if let Some(converted) = convert_video_for_ios_apple_tv(path, &ext)? {
            ("mp4".to_string(), converted, probed)
        } else {
            let b = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
            ensure!(!b.is_empty(), "file {} is empty", path.display());
            (ext, b, probed)
        }
    } else {
        let b = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        ensure!(!b.is_empty(), "file {} is empty", path.display());
        let out_ext = if kind == MediaKind::Ringtone && ext != "m4r" {
            "m4r".to_string()
        } else {
            ext
        };
        (out_ext, b, probed)
    };

    let (total_time_ms, sample_rate, bit_rate) = if let Some(p) = &props_opt {
        let pr = p.properties();
        (
            (pr.duration().as_millis() as u64).max(1000),
            pr.sample_rate().unwrap_or(44_100) as f64,
            pr.audio_bitrate().unwrap_or(128),
        )
    } else {
        (10_000, 44_100.0, 128)
    };
    let audio_format = if final_ext == "mp3" { 301 } else { 502 };

    Ok(PreparedItem {
        pid: random_nonzero_i64(),
        title,
        artist,
        album,
        genre,
        track_number,
        total_time_ms,
        sample_rate,
        bit_rate,
        audio_format,
        ext: final_ext,
        bytes,
        cover,
        cover_skipped,
        artwork_cache_id: 0,
    })
}

pub(crate) fn db_info_op((db_pid, primary_container_pid): (i64, i64)) -> Value {
    dict([
        ("operation", Value::String("update_db_info".into())),
        ("pid", Value::Integer(db_pid.into())),
        (
            "db_info",
            dict([(
                "primary_container_pid",
                Value::Integer(primary_container_pid.into()),
            )]),
        ),
    ])
}

fn encode_insert_plist(
    kind: MediaKind,
    revision: u32,
    db_info: Option<(i64, i64)>,
    items: &[PreparedItem],
) -> Result<Vec<u8>> {
    let flag_key = kind_flag_key(kind)?;
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let now = Date::from(UNIX_EPOCH + Duration::from_secs(secs));
    let mut ops = Vec::with_capacity(items.len() + usize::from(db_info.is_some()));
    if let Some(info) = db_info {
        ops.push(db_info_op(info));
    }
    for ch in items {
        let mut item = Dictionary::new();
        item.insert(flag_key.to_string(), Value::Boolean(true));
        item.insert("title".into(), Value::String(ch.title.clone()));
        item.insert("sort_name".into(), Value::String(ch.title.clone()));
        item.insert("artist".into(), Value::String(ch.artist.clone()));
        item.insert("sort_artist".into(), Value::String(ch.artist.clone()));
        item.insert("album".into(), Value::String(ch.album.clone()));
        item.insert("sort_album".into(), Value::String(ch.album.clone()));
        item.insert("genre".into(), Value::String(ch.genre.clone()));
        item.insert("album_artist".into(), Value::String(ch.artist.clone()));
        item.insert("composer".into(), Value::String(String::new()));
        item.insert("comment".into(), Value::String(String::new()));
        item.insert(
            "track_number".into(),
            Value::Integer((ch.track_number as i64).into()),
        );
        item.insert(
            "total_time_ms".into(),
            Value::Integer((ch.total_time_ms as i64).into()),
        );
        item.insert("date_created".into(), Value::Date(now));
        if let Some(cover) = &ch.cover
            && ch.artwork_cache_id >= 100
        {
            item.insert(
                "artwork_cache_id".into(),
                Value::Integer((ch.artwork_cache_id as i64).into()),
            );
            item.insert(
                "artwork_checksum".into(),
                Value::Integer((fnv1a_nonzero_u32(&cover.bytes) as i64).into()),
            );
        } else {
            item.insert("artwork_checksum".into(), Value::Integer(0.into()));
        }

        let stats = dict([
            ("user_rating", Value::Integer(0.into())),
            ("has_been_played", Value::Boolean(false)),
            ("play_count_recent", Value::Integer(0.into())),
            ("play_count_user", Value::Integer(0.into())),
            ("skip_count_user", Value::Integer(0.into())),
            ("skip_count_recent", Value::Integer(0.into())),
        ]);
        let avformat = dict([
            (
                "audio_format",
                Value::Integer((ch.audio_format as i64).into()),
            ),
            ("bit_rate", Value::Integer((ch.bit_rate as i64).into())),
            ("sample_rate", Value::Real(ch.sample_rate)),
        ]);
        ops.push(dict([
            ("operation", Value::String("insert_track".into())),
            ("pid", Value::Integer(ch.pid.into())),
            (
                "location",
                dict([(
                    "kind",
                    Value::String(kind_location_kind(kind, &ch.ext).into()),
                )]),
            ),
            ("avformat_info", avformat),
            ("item", Value::Dictionary(item)),
            ("item_stats", stats),
        ]));
    }

    let mut root = Dictionary::new();
    root.insert("revision".into(), Value::Integer((revision as i64).into()));
    root.insert("timestamp".into(), Value::Date(now));
    root.insert("operations".into(), Value::Array(ops));

    let mut out = Vec::new();
    plist::to_writer_binary(&mut out, &Value::Dictionary(root)).context("encoding sync plist")?;
    Ok(out)
}

fn encode_delete_plist(
    revision: u32,
    db_info: Option<(i64, i64)>,
    pids: &[i64],
) -> Result<Vec<u8>> {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let now = Date::from(UNIX_EPOCH + Duration::from_secs(secs));
    let mut ops = Vec::with_capacity(pids.len() + usize::from(db_info.is_some()));
    if let Some(info) = db_info {
        ops.push(db_info_op(info));
    }
    ops.extend(pids.iter().map(|&pid| {
        dict([
            ("operation", Value::String("delete_track".into())),
            ("pid", Value::Integer(pid.into())),
        ])
    }));
    let mut root = Dictionary::new();
    root.insert("revision".into(), Value::Integer((revision as i64).into()));
    root.insert("timestamp".into(), Value::Date(now));
    root.insert("operations".into(), Value::Array(ops));

    let mut out = Vec::new();
    plist::to_writer_binary(&mut out, &Value::Dictionary(root)).context("encoding delete plist")?;
    Ok(out)
}

fn extract_asset_ids(msg: &Value, dataclass: &str) -> Vec<String> {
    let Some(arr) = msg
        .as_dictionary()
        .and_then(|d| d.get("Params"))
        .and_then(|v| v.as_dictionary())
        .and_then(|d| d.get("AssetManifest"))
        .and_then(|v| v.as_dictionary())
        .and_then(|d| d.get(dataclass))
        .and_then(|v| v.as_array())
    else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|item| {
            item.as_dictionary()
                .and_then(|d| d.get("AssetID"))
                .and_then(|v| v.as_string())
                .map(ToString::to_string)
        })
        .collect()
}

async fn start_sync_handshake(
    atc: &mut AtcClient,
    dataclass: &'static str,
    library_id: &str,
    host_name: &str,
    deadline: Instant,
) -> Result<(u32, Vec<u8>)> {
    atc.send_plist(
        &dict([
            ("Session", Value::Integer(0.into())),
            ("Command", Value::String("PowerAssertion".into())),
            ("Params", dict([("Enabled", Value::Boolean(true))])),
        ]),
        deadline,
    )
    .await?;
    atc.send_plist(
        &dict([
            ("Session", Value::Integer(0.into())),
            ("Command", Value::String("Capabilities".into())),
            (
                "Params",
                dict([("LibraryID", Value::String(library_id.into()))]),
            ),
        ]),
        deadline,
    )
    .await?;
    atc.send_plist(
        &dict([
            ("Session", Value::Integer(1.into())),
            ("Command", Value::String("RequestingSync".into())),
            (
                "Params",
                dict([
                    (
                        "Dataclasses",
                        Value::Array(vec![
                            Value::String(dataclass.into()),
                            Value::String("Keybag".into()),
                        ]),
                    ),
                    (
                        "DataclassAnchors",
                        dict([(dataclass, Value::String("0".into()))]),
                    ),
                    (
                        "HostInfo",
                        dict([
                            ("SyncHostName", Value::String(host_name.into())),
                            ("Version", Value::String("n/a".into())),
                            ("LibraryID", Value::String(library_id.into())),
                            ("Wakeable", Value::Integer(0.into())),
                            ("Grappa", Value::Data(HOST_REQUEST.to_vec())),
                        ]),
                    ),
                ]),
            ),
        ]),
        deadline,
    )
    .await?;
    atc.send_plist(
        &dict([
            ("Session", Value::Integer(1.into())),
            ("Command", Value::String("Ping".into())),
        ]),
        deadline,
    )
    .await?;

    loop {
        let msg = atc.recv_plist(deadline).await?;
        match command_name(&msg).as_deref() {
            Some("ReadyForSync") => {
                let anchor = msg
                    .as_dictionary()
                    .and_then(|d| d.get("Params"))
                    .and_then(|v| v.as_dictionary())
                    .and_then(|d| d.get("DataclassAnchors"))
                    .and_then(|v| v.as_dictionary())
                    .and_then(|d| d.get(dataclass))
                    .and_then(|v| v.as_string())
                    .unwrap_or("0")
                    .parse::<u32>()
                    .unwrap_or(0);
                let grappa = msg
                    .as_dictionary()
                    .and_then(|d| d.get("Params"))
                    .and_then(|v| v.as_dictionary())
                    .and_then(|d| d.get("DeviceInfo"))
                    .and_then(|v| v.as_dictionary())
                    .and_then(|d| d.get("Grappa"))
                    .and_then(|v| v.as_data())
                    .context("ReadyForSync missing DeviceInfo.Grappa")?
                    .to_vec();
                return Ok((anchor, grappa));
            }
            Some("SyncFailed") => bail!("device rejected sync: {msg:?}"),
            Some("ConnectionInvalid") => bail!("device closed sync before ReadyForSync"),
            Some("Ping") => {
                atc.send_plist(
                    &dict([
                        ("Session", Value::Integer(1.into())),
                        ("Command", Value::String("Pong".into())),
                    ]),
                    deadline,
                )
                .await?;
            }
            _ => {}
        }
    }
}

/// Upload one or more files for Music, Audiobook, Movie, Podcast, or Ringtone.
pub async fn add_media_items(
    udid: Option<&str>,
    kind: MediaKind,
    files: &[&Path],
    album_override: Option<&str>,
    artist_override: Option<&str>,
    host_name: &str,
) -> Result<MediaAddReport> {
    add_media_items_with_options(
        udid,
        kind,
        files,
        album_override,
        artist_override,
        host_name,
        true,
    )
    .await
}

/// As [`add_media_items`], with read-back verification switchable.
pub async fn add_media_items_with_options(
    udid: Option<&str>,
    kind: MediaKind,
    files: &[&Path],
    album_override: Option<&str>,
    artist_override: Option<&str>,
    host_name: &str,
    verify: bool,
) -> Result<MediaAddReport> {
    add_media_items_with_progress(
        udid,
        kind,
        files,
        album_override,
        artist_override,
        host_name,
        verify,
        |_| {},
    )
    .await
}

/// As [`add_media_items_with_options`], invoking `on_progress` after every
/// asset the device acknowledges (and once before read-back verification).
pub async fn add_media_items_with_progress<F>(
    udid: Option<&str>,
    kind: MediaKind,
    files: &[&Path],
    album_override: Option<&str>,
    artist_override: Option<&str>,
    host_name: &str,
    verify: bool,
    mut on_progress: F,
) -> Result<MediaAddReport>
where
    F: FnMut(MediaAddProgress) + Send,
{
    ensure!(!files.is_empty(), "no files provided");
    let owned_files: Vec<std::path::PathBuf> = files.iter().map(|p| p.to_path_buf()).collect();
    let album_owned = album_override.map(ToOwned::to_owned);
    let artist_owned = artist_override.map(ToOwned::to_owned);
    let mut items = tokio::task::spawn_blocking(move || -> Result<Vec<PreparedItem>> {
        let mut out = Vec::with_capacity(owned_files.len());
        for (idx, p) in owned_files.iter().enumerate() {
            out.push(prepare_media_item(
                kind,
                p,
                (idx + 1) as u32,
                album_owned.as_deref(),
                artist_owned.as_deref(),
            )?);
        }
        Ok(out)
    })
    .await
    .context("media preparation task panicked")??;

    let (dev, provider) = connect_provider(udid).await?;
    let _wifi_assertion = if dev.transport == litunes_core::TransportKind::Network {
        litunes_core::acquire_wireless_sync_assertion(
            &*provider,
            "LiTunesMediaSync",
            "LiTunes wireless media sync power assertion",
        )
        .await
        .ok()
    } else {
        None
    };
    let mut afc = idevice::afc::AfcClient::connect(&*provider)
        .await
        .context("connecting AFC")?;

    let db_info = if kind == MediaKind::Ringtone {
        None
    } else {
        Some(read_db_info_over_afc(&mut afc).await?)
    };
    let mut next_cid = read_next_artwork_cache_id_over_afc(&mut afc).await?;
    let mut cid_by_cover: HashMap<Vec<u8>, u32> = HashMap::new();
    let mut item_map: HashMap<String, &PreparedItem> = HashMap::new();
    for item in &mut items {
        if let Some(cover) = &item.cover {
            let cid = if let Some(&existing) = cid_by_cover.get(&cover.bytes) {
                existing
            } else {
                let assigned = next_cid;
                next_cid = next_cid.saturating_add(1);
                cid_by_cover.insert(cover.bytes.clone(), assigned);
                assigned
            };
            item.artwork_cache_id = cid;
        }
    }
    for item in &items {
        item_map.insert(item.pid.to_string(), item);
    }

    for dir in [
        "/Airlock",
        kind_airlock_dir(kind),
        "/Airlock/Media/Artwork",
        "/iTunes_Control",
        "/iTunes_Control/Music",
        "/iTunes_Control/Sync",
        kind_sync_dir(kind),
        "/iTunes_Control/Ringtones",
        "/iTunes_Control/Ringtones/Sync",
    ] {
        ensure_dir(&mut afc, dir).await?;
    }

    let deadline = Instant::now() + SESSION_TIMEOUT;
    let library_id = read_library_id_or_default(&mut afc).await;
    let mut atc = timeout_at(deadline, AtcClient::connect(&*provider))
        .await
        .context("connecting com.apple.atc timed out")?
        .context("connecting com.apple.atc")?;

    let dataclass = kind_dataclass(kind);
    let total = items.len();
    let mut done = 0usize;
    on_progress(MediaAddProgress {
        done,
        total,
        phase: "előkészítés".into(),
    });
    let (anchor, grappa) =
        start_sync_handshake(&mut atc, dataclass, &library_id, host_name, deadline).await?;
    let next_anchor = anchor.checked_add(1).context("anchor overflow")?;
    let plist_bytes = encode_insert_plist(kind, next_anchor, db_info, &items)?;
    let cig_bytes = FixedHostSession::from_reply(&HOST_REQUEST, &grappa)?.sign(&plist_bytes)?;

    let plist_path = format!("{}/Sync_00000000.plist", kind_sync_dir(kind));
    let cig_path = format!("{plist_path}.cig");
    remove_if_exists(&mut afc, &plist_path).await?;
    write_afc_file(&mut afc, &plist_path, &plist_bytes).await?;
    remove_if_exists(&mut afc, &cig_path).await?;
    write_afc_file(&mut afc, &cig_path, &cig_bytes).await?;

    atc.send_plist(
        &dict([
            ("Session", Value::Integer(1.into())),
            ("Command", Value::String("FinishedSyncingMetadata".into())),
            (
                "Params",
                dict([
                    (
                        "DataclassAnchors",
                        dict([(dataclass, Value::String(next_anchor.to_string()))]),
                    ),
                    (
                        "SyncTypes",
                        dict([
                            (dataclass, Value::String("1".into())),
                            ("Keybag", Value::String("1".into())),
                        ]),
                    ),
                ]),
            ),
        ]),
        deadline,
    )
    .await?;

    loop {
        let msg = atc.recv_plist(deadline).await?;
        match command_name(&msg).as_deref() {
            Some("SyncFinished") => break,
            Some("AssetManifest") => {
                for asset_id in extract_asset_ids(&msg, dataclass) {
                    let Some(item) = item_map.remove(&asset_id) else {
                        atc.send_plist(
                            &dict([
                                ("Session", Value::Integer(1.into())),
                                ("Command", Value::String("FileComplete".into())),
                                (
                                    "Params",
                                    dict([
                                        ("AssetID", Value::String(asset_id)),
                                        ("AssetPath", Value::String(String::new())),
                                        ("Dataclass", Value::String(dataclass.into())),
                                    ]),
                                ),
                            ]),
                            deadline,
                        )
                        .await?;
                        continue;
                    };
                    let stage = format!("{}/{asset_id}", kind_airlock_dir(kind));
                    remove_if_exists(&mut afc, &stage).await?;
                    write_afc_file(&mut afc, &stage, &item.bytes).await?;
                    if let Some(cover) = &item.cover
                        && kind != MediaKind::Ringtone
                    {
                        let art_stage = format!("/Airlock/Media/Artwork/{asset_id}");
                        remove_if_exists(&mut afc, &art_stage).await?;
                        write_afc_file(&mut afc, &art_stage, &cover.bytes).await?;
                    }
                    let dest_path = if kind == MediaKind::Ringtone {
                        format!(
                            "/iTunes_Control/Ringtones/{}.{}",
                            random_four_letters(),
                            item.ext
                        )
                    } else {
                        let folder =
                            format!("/iTunes_Control/Music/F{:02}", item.pid.unsigned_abs() % 50);
                        ensure_dir(&mut afc, &folder).await?;
                        format!("{folder}/{}.{}", random_four_letters(), item.ext)
                    };
                    atc.send_plist(
                        &dict([
                            ("Session", Value::Integer(1.into())),
                            ("Command", Value::String("FileComplete".into())),
                            (
                                "Params",
                                dict([
                                    ("AssetID", Value::String(asset_id)),
                                    ("AssetPath", Value::String(dest_path)),
                                    ("Dataclass", Value::String(dataclass.into())),
                                ]),
                            ),
                        ]),
                        deadline,
                    )
                    .await?;
                    done += 1;
                    on_progress(MediaAddProgress {
                        done,
                        total,
                        phase: "feltöltés".into(),
                    });
                }
            }
            Some("SyncFailed") => bail!("device media sync failed: {msg:?}"),
            Some("ConnectionInvalid") => bail!("device closed media sync unexpectedly"),
            _ => {}
        }
    }

    let _ = atc
        .send_plist(
            &dict([
                ("Session", Value::Integer(1.into())),
                ("Command", Value::String("PowerAssertion".into())),
                ("Params", dict([("Enabled", Value::Boolean(false))])),
            ]),
            deadline,
        )
        .await;
    let _ = atc
        .send_plist(
            &dict([
                ("Session", Value::Integer(1.into())),
                ("Command", Value::String("ConnectionInvalid".into())),
            ]),
            deadline,
        )
        .await;

    on_progress(MediaAddProgress {
        done: total,
        total,
        phase: "ellenőrzés".into(),
    });
    let verification = if verify && kind != MediaKind::Ringtone {
        let expected: Vec<crate::verify::ExpectedMediaItem> = items
            .iter()
            .map(|item| crate::verify::ExpectedMediaItem {
                pid: item.pid,
                expected_size: item.bytes.len() as u64,
                has_cover: item.cover.is_some(),
            })
            .collect();
        Some(crate::verify::verify_written_items(&mut afc, kind, &expected).await?)
    } else {
        None
    };

    let added: Vec<AddedMediaItem> = items
        .into_iter()
        .map(|i| {
            let has_cover = i.cover.is_some();
            let cover_source = i.cover.as_ref().map(|c| c.source.to_string());
            let cover_converted = i.cover.as_ref().is_some_and(|c| c.converted);
            AddedMediaItem {
                pid: i.pid,
                track_id_hex: format!("{:016x}", i.pid as u64),
                title: i.title,
                artist: i.artist,
                album: i.album,
                track_number: i.track_number,
                ext: i.ext,
                has_cover,
                cover_source,
                cover_converted,
                cover_skipped: i.cover_skipped,
            }
        })
        .collect();
    Ok(MediaAddReport {
        kind,
        added_count: added.len(),
        items: added,
        verification,
    })
}

/// Execute a metadata-only ATC sync mutation (such as item deletion or playlist CRUD).
pub(crate) async fn run_media_metadata_mutation<F>(
    udid: Option<&str>,
    kind: MediaKind,
    host_name: &str,
    failure_label: &str,
    build_plist: F,
) -> Result<()>
where
    F: FnOnce(u32, Option<(i64, i64)>) -> Result<Vec<u8>>,
{
    let (dev, provider) = connect_provider(udid).await?;
    let _wifi_assertion = if dev.transport == litunes_core::TransportKind::Network {
        litunes_core::acquire_wireless_sync_assertion(
            &*provider,
            "LiTunesMediaSync",
            "LiTunes wireless media sync power assertion",
        )
        .await
        .ok()
    } else {
        None
    };
    let mut afc = idevice::afc::AfcClient::connect(&*provider)
        .await
        .context("connecting AFC")?;
    let db_info = if kind == MediaKind::Ringtone {
        None
    } else {
        Some(read_db_info_over_afc(&mut afc).await?)
    };

    for dir in [
        "/iTunes_Control",
        "/iTunes_Control/Sync",
        kind_sync_dir(kind),
        "/iTunes_Control/Ringtones",
        "/iTunes_Control/Ringtones/Sync",
    ] {
        ensure_dir(&mut afc, dir).await?;
    }

    let deadline = Instant::now() + SESSION_TIMEOUT;
    let library_id = read_library_id_or_default(&mut afc).await;
    let mut atc = timeout_at(deadline, AtcClient::connect(&*provider))
        .await
        .context("connecting com.apple.atc timed out")?
        .context("connecting com.apple.atc")?;

    let dataclass = kind_dataclass(kind);
    let (anchor, grappa) =
        start_sync_handshake(&mut atc, dataclass, &library_id, host_name, deadline).await?;
    let next_anchor = anchor.checked_add(1).context("anchor overflow")?;
    let plist_bytes = build_plist(next_anchor, db_info)?;
    let cig_bytes = FixedHostSession::from_reply(&HOST_REQUEST, &grappa)?.sign(&plist_bytes)?;

    let plist_path = format!("{}/Sync_00000000.plist", kind_sync_dir(kind));
    let cig_path = format!("{plist_path}.cig");
    remove_if_exists(&mut afc, &plist_path).await?;
    write_afc_file(&mut afc, &plist_path, &plist_bytes).await?;
    remove_if_exists(&mut afc, &cig_path).await?;
    write_afc_file(&mut afc, &cig_path, &cig_bytes).await?;

    atc.send_plist(
        &dict([
            ("Session", Value::Integer(1.into())),
            ("Command", Value::String("FinishedSyncingMetadata".into())),
            (
                "Params",
                dict([
                    (
                        "DataclassAnchors",
                        dict([(dataclass, Value::String(next_anchor.to_string()))]),
                    ),
                    (
                        "SyncTypes",
                        dict([
                            (dataclass, Value::String("1".into())),
                            ("Keybag", Value::String("1".into())),
                        ]),
                    ),
                ]),
            ),
        ]),
        deadline,
    )
    .await?;

    loop {
        let msg = atc.recv_plist(deadline).await?;
        match command_name(&msg).as_deref() {
            Some("SyncFinished") => break,
            Some("AssetManifest") => {
                for asset_id in extract_asset_ids(&msg, dataclass) {
                    atc.send_plist(
                        &dict([
                            ("Session", Value::Integer(1.into())),
                            ("Command", Value::String("FileComplete".into())),
                            (
                                "Params",
                                dict([
                                    ("AssetID", Value::String(asset_id)),
                                    ("AssetPath", Value::String(String::new())),
                                    ("Dataclass", Value::String(dataclass.into())),
                                ]),
                            ),
                        ]),
                        deadline,
                    )
                    .await?;
                }
            }
            Some("SyncFailed") => bail!("{failure_label} failed: {msg:?}"),
            Some("ConnectionInvalid") => bail!("{failure_label} closed unexpectedly"),
            _ => {}
        }
    }

    Ok(())
}

/// Remove one or more items by PID (`Music`, `Audiobook`, `Movie`, `Podcast`, `Ringtone`).
pub async fn remove_media_items(
    udid: Option<&str>,
    kind: MediaKind,
    pids: &[i64],
    host_name: &str,
) -> Result<MediaRemoveReport> {
    ensure!(!pids.is_empty(), "no PIDs provided for removal");
    run_media_metadata_mutation(
        udid,
        kind,
        host_name,
        "media removal",
        |next_anchor, db_info| encode_delete_plist(next_anchor, db_info, pids),
    )
    .await?;

    Ok(MediaRemoveReport {
        kind,
        removed_count: pids.len(),
        removed_pids: pids.to_vec(),
    })
}

#[cfg(test)]
mod video_convert_tests {
    use super::*;

    #[test]
    fn ios_apple_tv_video_mode_selection() {
        assert_eq!(
            decide_ios_video_mode("mp4", Some("h264"), Some("yuv420p"), Some("aac")),
            VideoConvertMode::Passthrough
        );
        assert_eq!(
            decide_ios_video_mode("mkv", Some("h264"), Some("yuv420p"), Some("aac")),
            VideoConvertMode::Remux { hevc_tag: false }
        );
        assert_eq!(
            decide_ios_video_mode("mkv", Some("hevc"), Some("yuv420p"), Some("ac3")),
            VideoConvertMode::AudioOnly { hevc_tag: true }
        );
        assert_eq!(
            decide_ios_video_mode("avi", Some("mpeg4"), Some("yuv420p"), Some("mp3")),
            VideoConvertMode::FullTranscode
        );
        assert_eq!(
            decide_ios_video_mode("mkv", Some("hevc"), Some("yuv420p10le"), Some("aac")),
            VideoConvertMode::FullTranscode
        );
    }
}
