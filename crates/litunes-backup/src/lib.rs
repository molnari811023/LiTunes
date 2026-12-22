//! Pure-Rust iOS backup extractor (powered by `crabapple`), multi-category exporter,
//! snapshot diff, unified search, and merged People timeline.

pub mod diff;
pub mod export;
pub mod extract;
pub mod files;
pub mod people;
pub mod search;
pub mod util;

pub use diff::{BackupDiffReport, DiffEntry, diff_backups};
pub use export::{ExportOutput, export_backup};
pub use extract::{CustomExtractFilter, ExtractOutput, extract_backup, extract_backup_filtered};
pub use files::{
    BackupFileDeleteReport, BackupFileRecord, BackupFileReplaceReport, BackupFileSearchReport,
    BackupVerifyReport, delete_backup_file, replace_backup_file, search_backup_files,
    verify_backup_integrity,
};
pub use people::{
    PeopleListReport, PersonExportReport, PersonSummary, TimelineEvent, export_person_timeline,
    list_people, normalize_person_key,
};
pub use search::{BackupSearchReport, SearchHit, search_exported_backup};
