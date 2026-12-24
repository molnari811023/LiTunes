//! Multi-category offline iOS backup exporter (pure Rust).

pub mod comms;
pub mod iwork;
pub mod productivity;
pub mod web_health;

use std::path::Path;

use anyhow::{Result, bail};
use serde::Serialize;
use serde_json::Value;

use crate::util::ExportedFile;

pub const EXPORT_CATEGORIES: &[&str] = &[
    "all",
    "contacts",
    "messages",
    "calls",
    "notes",
    "voicememos",
    "whatsapp",
    "safari",
    "safari-history",
    "safari-tabs",
    "calendar",
    "health",
    "journal",
    "books-annotations",
    "preview-documents",
    "iwork",
    "podcasts",
];

#[derive(Debug, Clone, Serialize)]
pub struct ExportCategoryReport {
    pub name: String,
    pub records: usize,
    pub files: Vec<ExportedFile>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportManifest {
    pub kind: String,
    pub extracted_dir: String,
    pub output_dir: String,
    pub categories: Vec<ExportCategoryReport>,
}

#[derive(Debug, Clone)]
pub struct ExportOutput {
    pub report: Value,
    pub human_log: String,
}

type CategoryFn = fn(&Path, &Path) -> Result<(usize, Vec<String>, Vec<ExportedFile>)>;

fn run_one(
    name: &str,
    exporter: CategoryFn,
    source_path: &Path,
    out_dir: &Path,
    manifest: &mut ExportManifest,
    log: &mut Vec<String>,
) -> Result<()> {
    let mut entry = ExportCategoryReport {
        name: name.to_string(),
        records: 0,
        files: Vec::new(),
        warnings: Vec::new(),
    };
    if !source_path.exists() {
        entry
            .warnings
            .push(format!("not extracted: {}", source_path.display()));
        log.push(format!(
            "  [{name}] skipped (not extracted: {})",
            source_path.display()
        ));
        manifest.categories.push(entry);
        return Ok(());
    }
    let (count, warnings, files) = exporter(source_path, &out_dir.join(name))?;
    for f in &files {
        log.push(format!("  [{name}] {} ({} B)", f.path, f.bytes));
    }
    for w in &warnings {
        log.push(format!("  [{name}] warning: {w}"));
    }
    entry.records = count;
    entry.files = files;
    entry.warnings = warnings;
    manifest.categories.push(entry);
    Ok(())
}

/// Export one category (or `"all"`) from an extracted backup directory.
pub fn export_backup(
    kind: &str,
    extracted_dir: &Path,
    output_dir: &Path,
) -> Result<ExportOutput> {
    if !EXPORT_CATEGORIES.contains(&kind) {
        bail!("Ismeretlen export kategória: {kind}");
    }
    let selected: Vec<&str> = if kind == "all" {
        EXPORT_CATEGORIES
            .iter()
            .copied()
            .filter(|&c| c != "all")
            .collect()
    } else {
        vec![kind]
    };

    let mut manifest = ExportManifest {
        kind: kind.to_string(),
        extracted_dir: extracted_dir.display().to_string(),
        output_dir: output_dir.display().to_string(),
        categories: Vec::new(),
    };
    let mut log = Vec::new();

    let jobs: &[(&str, &str, CategoryFn)] = &[
        (
            "contacts",
            "contacts/AddressBook.sqlitedb",
            comms::export_contacts,
        ),
        ("messages", "messages/sms.db", comms::export_messages),
        (
            "calls",
            "calls/CallHistory.storedata",
            comms::export_calls,
        ),
        (
            "notes",
            "notes/NoteStore.sqlite",
            productivity::export_notes,
        ),
        (
            "voicememos",
            "voicememos/CloudRecordings.db",
            productivity::export_voicememos,
        ),
        (
            "whatsapp",
            "whatsapp/ChatStorage.sqlite",
            comms::export_whatsapp,
        ),
        (
            "safari",
            "safari-bookmarks/Bookmarks.db",
            web_health::export_safari,
        ),
        (
            "safari-history",
            "safari-history/History.db",
            web_health::export_safari_history,
        ),
        (
            "safari-tabs",
            "safari-tabs/SafariTabs.db",
            web_health::export_safari_tabs,
        ),
        (
            "calendar",
            "calendar/Calendar.sqlitedb",
            productivity::export_calendar,
        ),
        (
            "health",
            "health/healthdb_secure.sqlite",
            web_health::export_health,
        ),
        (
            "journal",
            "journal/Library/moments.sqlite",
            productivity::export_journal,
        ),
        (
            "books-annotations",
            "books-annotations",
            productivity::export_books_annotations,
        ),
        (
            "preview-documents",
            "preview-documents",
            productivity::export_preview_documents,
        ),
        ("iwork", "iwork", iwork::export_iwork),
        (
            "podcasts",
            "podcasts/MTLibrary.sqlite",
            web_health::export_podcasts,
        ),
    ];

    for (name, rel, func) in jobs {
        if selected.contains(name) {
            run_one(
                name,
                *func,
                &extracted_dir.join(rel),
                output_dir,
                &mut manifest,
                &mut log,
            )?;
        }
    }

    log.push(format!("Export complete -> {}", output_dir.display()));
    let report = serde_json::to_value(&manifest)?;
    Ok(ExportOutput {
        report,
        human_log: log.join("\n"),
    })
}
