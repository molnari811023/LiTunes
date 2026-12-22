//! Unified "Smart Send" planner & executor: groups selected local files by extension,
//! inspects audio tags for missing/broken ID3 tags, and offers one combined target list
//! of native iOS sync destinations + `UIFileSharingEnabled=true` App Documents folders.

use crate::app_docs::{list_file_sharing_apps, push_app_documents_with_names};
use crate::books;
use crate::media_sync::{LocalAudioTagInspection, add_media_items_with_progress, inspect_local_media_tags};
use crate::{MediaKind, photos_sync};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SmartSendOption {
    /// Machine ID: `sync:music`, `sync:audiobook`, `sync:book`, `sync:movie`, `sync:podcast`,
    /// `sync:ringtone`, `sync:photo`, or `app:<bundle_id>`.
    pub target_id: String,
    pub label: String,
    pub target_type: String,
    pub requires_conversion: bool,
    pub note: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SmartSendGroup {
    pub extension: String,
    pub files: Vec<String>,
    pub remote_names: Vec<Option<String>>,
    pub tag_inspections: Vec<LocalAudioTagInspection>,
    pub options: Vec<SmartSendOption>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SmartSendPlan {
    pub total_files: usize,
    pub groups: Vec<SmartSendGroup>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SmartSendAssignment {
    pub target_id: String,
    pub files: Vec<PathBuf>,
    #[serde(default)]
    pub remote_names: Option<Vec<Option<String>>>,
    #[serde(default)]
    pub album: Option<String>,
    #[serde(default)]
    pub artist: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SmartSendExecutionItem {
    pub target_id: String,
    pub file_count: usize,
    pub detail: serde_json::Value,
}

#[derive(Clone, Debug, Serialize)]
pub struct SmartSendExecutionReport {
    pub completed: usize,
    pub results: Vec<SmartSendExecutionItem>,
}

/// Aggregate progress for a Smart Send run, reported after every uploaded file.
#[derive(Clone, Debug, Serialize)]
pub struct SmartSendProgress {
    pub done: usize,
    pub total: usize,
    pub phase: String,
}

fn is_audio_or_video_ext(ext: &str) -> bool {
    matches!(
        ext,
        "mp3" | "m4a" | "m4b" | "m4r" | "aac" | "flac" | "wav" | "ogg" | "opus" | "mp4" | "m4v"
            | "mov" | "mkv" | "avi"
    )
}

fn sync_options_for_extension(ext: &str) -> Vec<SmartSendOption> {
    let mut opts = Vec::new();
    match ext {
        "mp3" | "m4a" | "aac" | "wav" | "alac" => {
            opts.push(SmartSendOption {
                target_id: "sync:music".to_string(),
                label: "Zene (Apple Music)".to_string(),
                target_type: "sync".to_string(),
                requires_conversion: false,
                note: None,
            });
            opts.push(SmartSendOption {
                target_id: "sync:audiobook".to_string(),
                label: if ext == "mp3" {
                    "Hangoskönyv (Apple Books, auto .mp3 -> .m4b)".to_string()
                } else {
                    "Hangoskönyv (Apple Books)".to_string()
                },
                target_type: "sync".to_string(),
                requires_conversion: ext == "mp3",
                note: (ext == "mp3").then(|| "ffmpeg AAC .m4b konverzió".to_string()),
            });
            opts.push(SmartSendOption {
                target_id: "sync:podcast".to_string(),
                label: "Podcastok".to_string(),
                target_type: "sync".to_string(),
                requires_conversion: false,
                note: None,
            });
            opts.push(SmartSendOption {
                target_id: "sync:ringtone".to_string(),
                label: "Csengőhangok".to_string(),
                target_type: "sync".to_string(),
                requires_conversion: ext != "m4r",
                note: (ext != "m4r").then(|| "Csengőhang szinkron".to_string()),
            });
        }
        "m4b" => {
            opts.push(SmartSendOption {
                target_id: "sync:audiobook".to_string(),
                label: "Hangoskönyv (Apple Books)".to_string(),
                target_type: "sync".to_string(),
                requires_conversion: false,
                note: None,
            });
        }
        "m4r" => {
            opts.push(SmartSendOption {
                target_id: "sync:ringtone".to_string(),
                label: "Csengőhangok".to_string(),
                target_type: "sync".to_string(),
                requires_conversion: false,
                note: None,
            });
        }
        "epub" | "pdf" | "mobi" | "prc" | "azw" | "azw3" | "fb2" | "cbz" => {
            let needs_conv = !matches!(ext, "epub" | "pdf");
            opts.push(SmartSendOption {
                target_id: "sync:book".to_string(),
                label: if needs_conv {
                    "Könyvek (Apple Books — EPUB konverzió)".to_string()
                } else {
                    "Könyvek (Apple Books)".to_string()
                },
                target_type: "sync".to_string(),
                requires_conversion: needs_conv,
                note: needs_conv.then(|| "pure-Rust ebook → EPUB konverzió".to_string()),
            });
        }
        "mp4" | "m4v" => {
            opts.push(SmartSendOption {
                target_id: "sync:movie".to_string(),
                label: "Filmek (Apple TV)".to_string(),
                target_type: "sync".to_string(),
                requires_conversion: false,
                note: None,
            });
        }
        "mkv" | "mov" | "avi" | "webm" | "flv" | "wmv" | "ts" | "mts" | "m2ts" => {
            opts.push(SmartSendOption {
                target_id: "sync:movie".to_string(),
                label: "Filmek (Apple TV — MP4 konverzió)".to_string(),
                target_type: "sync".to_string(),
                requires_conversion: true,
                note: Some("ffmpeg iOS Apple TV MP4 konverzió".to_string()),
            });
        }
        "jpg" | "jpeg" | "png" | "heic" | "webp" | "bmp" | "gif" | "tiff" | "tif" => {
            let needs_conv = !matches!(ext, "jpg" | "jpeg" | "png");
            opts.push(SmartSendOption {
                target_id: "sync:photo".to_string(),
                label: "Szinkronizált Fotók (Album)".to_string(),
                target_type: "sync".to_string(),
                requires_conversion: needs_conv,
                note: needs_conv.then(|| "pure-Rust JPEG konverzió".to_string()),
            });
        }
        _ => {}
    }
    opts
}

/// Groups local files by extension, checks audio ID3/MP4 tags, and builds a unified list
/// of compatible native sync targets + `UIFileSharingEnabled=true` App Documents destinations.
/// Groups local files (and recursively expanded folders, preserving folder structure) by extension,
/// checks audio ID3/MP4 tags, and builds a unified list of compatible native sync targets +
/// `UIFileSharingEnabled=true` App Documents destinations.
pub async fn plan_smart_send(udid: Option<&str>, files: &[PathBuf]) -> Result<SmartSendPlan> {
    ensure!(!files.is_empty(), "No local files or folders provided for Smart Send");

    let mut by_ext: BTreeMap<String, Vec<(PathBuf, Option<String>)>> = BTreeMap::new();
    let mut total_files = 0usize;

    for root in files {
        if root.is_file() {
            let ext = root
                .extension()
                .and_then(|s| s.to_str())
                .map(str::to_ascii_lowercase)
                .unwrap_or_else(|| "file".to_string());
            by_ext.entry(ext).or_default().push((root.clone(), None));
            total_files += 1;
        } else if root.is_dir() {
            let root_parent = root.parent().unwrap_or(root.as_path());
            let mut stack = vec![root.clone()];
            while let Some(dir) = stack.pop() {
                let Ok(rd) = std::fs::read_dir(&dir) else {
                    continue;
                };
                let mut children: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
                children.sort();
                for child in children {
                    let name = child.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    if name.starts_with('.') {
                        continue;
                    }
                    if child.is_dir() {
                        stack.push(child);
                    } else if child.is_file() {
                        let rel = child
                            .strip_prefix(root_parent)
                            .ok()
                            .and_then(|r| r.to_str())
                            .map(|s| s.replace('\\', "/"));
                        let ext = child
                            .extension()
                            .and_then(|s| s.to_str())
                            .map(str::to_ascii_lowercase)
                            .unwrap_or_else(|| "file".to_string());
                        by_ext.entry(ext).or_default().push((child, rel));
                        total_files += 1;
                    }
                }
            }
        } else {
            anyhow::bail!("Path not found: {}", root.display());
        }
    }
    ensure!(total_files > 0, "Selected folder(s) contain no files");

    let sharing_apps = list_file_sharing_apps(udid).await.unwrap_or_default();

    let mut groups = Vec::with_capacity(by_ext.len());
    for (ext, entries) in by_ext {
        let mut tag_inspections = Vec::new();
        if is_audio_or_video_ext(&ext) {
            for (p, _) in &entries {
                tag_inspections.push(inspect_local_media_tags(p));
            }
        }

        let mut options = sync_options_for_extension(&ext);
        for app in &sharing_apps {
            options.push(SmartSendOption {
                target_id: format!("app:{}", app.bundle_id),
                label: format!("{} /Documents", app.name),
                target_type: "app_documents".to_string(),
                requires_conversion: false,
                note: Some(app.bundle_id.clone()),
            });
        }

        groups.push(SmartSendGroup {
            extension: ext,
            files: entries.iter().map(|(p, _)| p.display().to_string()).collect(),
            remote_names: entries.into_iter().map(|(_, r)| r).collect(),
            tag_inspections,
            options,
        });
    }

    Ok(SmartSendPlan {
        total_files,
        groups,
    })
}

struct ExpandedFile {
    path: PathBuf,
    /// Remote name for App Documents: an explicit override for files passed
    /// directly, or the path relative to the selected folder for recursive
    /// expansions.
    remote_name: Option<String>,
}

/// Expands the input list the same way the planner does: explicit files are
/// kept as-is, folders are walked recursively (hidden entries skipped). This
/// lets `smart-send` accept a music folder directly instead of forcing the
/// caller to run `find | xargs`.
fn expand_input_files(
    files: &[PathBuf],
    remote_names: Option<&Vec<Option<String>>>,
) -> Result<Vec<ExpandedFile>> {
    let mut out = Vec::new();
    for (index, root) in files.iter().enumerate() {
        if root.is_file() {
            out.push(ExpandedFile {
                path: root.clone(),
                remote_name: remote_names
                    .and_then(|names| names.get(index))
                    .and_then(|name| name.clone()),
            });
        } else if root.is_dir() {
            let base = root.parent().unwrap_or(root.as_path());
            let mut stack = vec![root.clone()];
            while let Some(dir) = stack.pop() {
                let Ok(entries) = std::fs::read_dir(&dir) else {
                    continue;
                };
                let mut children: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
                children.sort();
                for child in children {
                    let name = child.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    if name.starts_with('.') {
                        continue;
                    }
                    if child.is_dir() {
                        stack.push(child);
                    } else if child.is_file() {
                        let rel = child
                            .strip_prefix(base)
                            .ok()
                            .and_then(|r| r.to_str())
                            .map(|s| s.replace('\\', "/"));
                        out.push(ExpandedFile {
                            path: child,
                            remote_name: rel,
                        });
                    }
                }
            }
        } else {
            bail!("Path not found: {}", root.display());
        }
    }
    ensure!(!out.is_empty(), "Selected folder(s) contain no files");
    Ok(out)
}

/// Executes one or more Smart Send assignments (syncing to native iOS media libraries or App Documents).
pub async fn execute_smart_send(
    udid: Option<&str>,
    assignments: &[SmartSendAssignment],
    host_name: &str,
) -> Result<SmartSendExecutionReport> {
    execute_smart_send_with_progress(udid, assignments, host_name, |_| {}).await
}

/// As [`execute_smart_send`], reporting aggregate file-level progress so the
/// TUI can animate its bottom bar.
pub async fn execute_smart_send_with_progress<F>(
    udid: Option<&str>,
    assignments: &[SmartSendAssignment],
    host_name: &str,
    mut on_progress: F,
) -> Result<SmartSendExecutionReport>
where
    F: FnMut(SmartSendProgress) + Send,
{
    ensure!(!assignments.is_empty(), "No Smart Send assignments provided");

    // Expand everything up front so the total file count (and therefore a real
    // percentage) is known before the first upload starts.
    let mut prepared: Vec<Vec<ExpandedFile>> = Vec::with_capacity(assignments.len());
    for item in assignments {
        ensure!(!item.files.is_empty(), "Assignment '{}' has no files", item.target_id);
        prepared.push(expand_input_files(&item.files, item.remote_names.as_ref())?);
    }
    let total: usize = prepared.iter().map(Vec::len).sum();
    let mut done = 0usize;
    on_progress(SmartSendProgress {
        done,
        total,
        phase: "indítás".into(),
    });

    let mut results = Vec::with_capacity(assignments.len());
    for (item, expanded) in assignments.iter().zip(prepared) {
        let file_refs: Vec<&std::path::Path> =
            expanded.iter().map(|entry| entry.path.as_path()).collect();

        if let Some(bundle_id) = item.target_id.strip_prefix("app:") {
            let pairs: Vec<(&std::path::Path, Option<&str>)> = expanded
                .iter()
                .map(|entry| (entry.path.as_path(), entry.remote_name.as_deref()))
                .collect();
            let phase = item.target_id.clone();
            let pushed = push_app_documents_with_names(udid, bundle_id, &pairs).await?;
            done += expanded.len();
            on_progress(SmartSendProgress {
                done,
                total,
                phase: format!("{phase} (kész)"),
            });
            results.push(SmartSendExecutionItem {
                target_id: item.target_id.clone(),
                file_count: expanded.len(),
                detail: serde_json::to_value(pushed)?,
            });
            continue;
        }

        let kind = match item.target_id.as_str() {
            "sync:music" => MediaKind::Music,
            "sync:audiobook" => MediaKind::Audiobook,
            "sync:movie" => MediaKind::Movie,
            "sync:podcast" => MediaKind::Podcast,
            "sync:ringtone" => MediaKind::Ringtone,
            "sync:book" => MediaKind::Book,
            "sync:photo" => MediaKind::SyncedPhoto,
            other => bail!("Unknown Smart Send target '{other}'"),
        };

        let detail = match kind {
            MediaKind::Book => {
                let (_dev, provider) = litunes_core::connect_provider(udid).await?;
                let trace_dir = std::env::temp_dir().join("litunes_smart_books");
                let rep = books::add_books_with_overrides(
                    &*provider,
                    &file_refs,
                    None,
                    item.artist.as_deref(),
                    None,
                    host_name,
                    &trace_dir,
                )
                .await?;
                done += expanded.len();
                on_progress(SmartSendProgress {
                    done,
                    total,
                    phase: format!("{} (kész)", item.target_id),
                });
                serde_json::json!({
                    "added_count": rep.added.len(),
                    "total_books": rep.total_books,
                })
            }
            MediaKind::SyncedPhoto => {
                let (_dev, provider) = litunes_core::connect_provider(udid).await?;
                let trace_dir = std::env::temp_dir().join("litunes_smart_photos");
                let album = item.album.as_deref().unwrap_or("LiTunes");
                let rep = photos_sync::add_photos(&*provider, album, &file_refs, host_name, &trace_dir)
                    .await
                    .context("Smart Send photos")?;
                done += expanded.len();
                on_progress(SmartSendProgress {
                    done,
                    total,
                    phase: format!("{} (kész)", item.target_id),
                });
                serde_json::json!({
                    "album": album,
                    "added_count": rep.added.len(),
                })
            }
            MediaKind::Music
            | MediaKind::Audiobook
            | MediaKind::Movie
            | MediaKind::Podcast
            | MediaKind::Ringtone => {
                let base = done;
                let target = item.target_id.clone();
                let rep = add_media_items_with_progress(
                    udid,
                    kind,
                    &file_refs,
                    item.album.as_deref(),
                    item.artist.as_deref(),
                    host_name,
                    true,
                    |p| {
                        on_progress(SmartSendProgress {
                            done: base + p.done.min(expanded.len()),
                            total,
                            phase: format!("{target} ({})", p.phase),
                        });
                    },
                )
                .await?;
                done = base + expanded.len();
                on_progress(SmartSendProgress {
                    done,
                    total,
                    phase: format!("{} (kész)", item.target_id),
                });
                serde_json::to_value(rep)?
            }
            _ => unreachable!(),
        };

        results.push(SmartSendExecutionItem {
            target_id: item.target_id.clone(),
            file_count: expanded.len(),
            detail,
        });
    }

    Ok(SmartSendExecutionReport {
        completed: results.len(),
        results,
    })
}
