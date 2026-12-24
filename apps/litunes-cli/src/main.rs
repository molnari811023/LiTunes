//! Unified LiTunes CLI with `--json` output on every command for TUI/GUI frontends.

use anyhow::Result;
use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use litunes_apps::AppFilter;
use litunes_core::{JsonEnvelope, list_devices, navigation_tree, read_device_summary};
use serde::Serialize;
use std::io::Write;

#[derive(Parser)]
#[command(name = "litunes", version, about = "LiTunes Rust Engine & JSON API")]
struct Cli {
    /// Target device UDID (defaults to first connected iOS device).
    #[arg(long, global = true)]
    device: Option<String>,
    /// Emit machine-readable JSON on stdout.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// UI navigation layout (Top header tabs + dynamic sidebar).
    Ui {
        #[command(subcommand)]
        action: UiCommand,
    },
    /// Device discovery and Home overview.
    Device {
        #[command(subcommand)]
        action: DeviceCommand,
    },
    /// Media management (Music, Audiobooks, Books, Movies, Podcasts, Ringtones, Photos, App Docs).
    Media {
        #[command(subcommand)]
        action: MediaCommand,
    },
    /// Service, diagnostics, backup, export, pairing, firmware & AirPlay.
    Service {
        #[command(subcommand)]
        action: ServiceCommand,
    },
    /// IPA / Apps & built-in App Store (`ipatool-core`).
    Apps {
        #[command(subcommand)]
        action: AppsCommand,
    },
    /// Native Rust iCloud integration (`icloud-rs`).
    Icloud {
        #[command(subcommand)]
        action: IcloudCommand,
    },
    /// Run anonymized environment & dependency diagnostics (works without a device).
    Doctor,
    /// Inspect persistent session/operation logs stored in `~/.local/share/litunes/logs/`.
    Logs {
        /// Print the persistent logs directory path.
        #[arg(long)]
        path: bool,
        /// List available rotated log files (newest first).
        #[arg(long)]
        list: bool,
        /// Print the last N lines of the newest log file (default: 80).
        #[arg(long)]
        tail: Option<usize>,
    },
    /// Generate a privacy-redacted diagnostic bundle (doctor + recent logs) for GitHub issues.
    Report {
        /// Optional short note describing what happened.
        #[arg(long)]
        note: Option<String>,
        /// Number of recent session log files to include (default: 3).
        #[arg(long, default_value_t = 3)]
        logs: usize,
        /// Write the redacted report to a specific file path instead of `~/.local/share/litunes/reports/`.
        #[arg(short, long)]
        out: Option<std::path::PathBuf>,
        /// Print the redacted report directly to stdout instead of saving to disk.
        #[arg(long)]
        stdout: bool,
    },
    /// Generate shell completion scripts (`bash`, `zsh`, `fish`, `elvish`, `powershell`).
    Completions {
        /// Target shell (`bash`, `zsh`, `fish`, `elvish`, `powershell`).
        shell: clap_complete::Shell,
    },
}

#[derive(Subcommand)]
enum UiCommand {
    /// Print the 5-tab header + dynamic sidebar tree.
    Nav,
}

#[derive(Subcommand)]
enum DeviceCommand {
    /// List connected USB/Wi-Fi devices.
    List,
    /// Read device overview (0. Home).
    Info,
}

#[derive(Clone, Copy, ValueEnum)]
enum CliMediaKind {
    Music,
    Audiobook,
    Book,
    Movie,
    Podcast,
    Ringtone,
    Photo,
    Camera,
}

impl From<CliMediaKind> for litunes_media::MediaKind {
    fn from(v: CliMediaKind) -> Self {
        match v {
            CliMediaKind::Music => Self::Music,
            CliMediaKind::Audiobook => Self::Audiobook,
            CliMediaKind::Book => Self::Book,
            CliMediaKind::Movie => Self::Movie,
            CliMediaKind::Podcast => Self::Podcast,
            CliMediaKind::Ringtone => Self::Ringtone,
            CliMediaKind::Photo => Self::SyncedPhoto,
            CliMediaKind::Camera => Self::CameraDcim,
        }
    }
}

#[derive(Subcommand)]
enum MediaCommand {
    /// List supported media categories and capabilities.
    Categories,
    /// Prepare a never-synced iOS device for media sync (write the library identity and the first ATC session).
    Init {
        /// Only inspect the phone and print the plan; write nothing.
        #[arg(long)]
        dry_run: bool,
        /// Confirm writing to the phone (required unless --dry-run).
        #[arg(long)]
        yes: bool,
        #[arg(long, default_value = "litunes")]
        host_name: String,
    },
    /// Verify a media category against the phone's catalogue (row, file, size, cover).
    Verify {
        /// Category to check; defaults to music.
        #[arg(value_enum)]
        category: Option<CliMediaKind>,
    },
    /// List media items of the selected category on the device.
    List {
        #[arg(value_enum)]
        kind: CliMediaKind,
        /// Optional Camera Roll album filter (`recents`, `favorites`, `videos`, `hidden`, `recently_deleted`, or user album name/id; only for `camera`).
        #[arg(long)]
        album: Option<String>,
    },
    /// List iPhone Camera Roll albums (Recents, Favorites, Videos, Hidden, Recently Deleted, and user/app albums from Photos.sqlite).
    CameraAlbums,
    /// Download any AFC media file to local disk (`/Books/...` unpacked EPUB directories are re-packed into a valid `.epub`).
    Pull {
        remote_path: String,
        #[arg(short, long)]
        output: std::path::PathBuf,
    },
    /// Unpack a USB-synced EPUB (by Persistent ID or name) into a local directory so it can be read in place.
    BookUnpack {
        id_or_name: String,
        #[arg(long)]
        out_dir: std::path::PathBuf,
    },
    /// Upload one or more files (Music, Audiobook, Book, Movie, Podcast, Ringtone, Photo).
    Add {
        #[arg(value_enum)]
        kind: CliMediaKind,
        #[arg(required = true)]
        files: Vec<std::path::PathBuf>,
        /// Album / Book / Photo-album name.
        #[arg(long)]
        album: Option<String>,
        #[arg(long)]
        artist: Option<String>,
        /// Skip the read-back verification after the upload.
        #[arg(long)]
        no_verify: bool,
        #[arg(long, default_value = "litunes")]
        host_name: String,
    },
    /// Remove items by PID (Music/Audiobook/Movie/Podcast/Ringtone) or UUID (Book/Synced Photo).
    Remove {
        #[arg(value_enum)]
        kind: CliMediaKind,
        #[arg(required = true, allow_hyphen_values = true)]
        ids: Vec<String>,
        #[arg(long, default_value = "litunes")]
        host_name: String,
    },
    /// App Documents file sharing (VLC, Brave, MDX Reader, etc.).
    AppDocs {
        #[command(subcommand)]
        action: AppDocsCommand,
    },
    /// Mount all playable & browsable iPhone media (Music, Audiobooks, Podcasts, Movies, Ringtones, Books, Camera, SyncedPhotos) via built-in FUSE3 (ifuse), or export with embedded cover art. Voice Memos are backup-only: use `service backup-extract -c voicememos`.
    Mount {
        #[arg(long, default_value = "/tmp/iphone-afc")]
        afc_mount: std::path::PathBuf,
        #[arg(long, default_value = "/tmp/iphone_media")]
        out_dir: std::path::PathBuf,
        #[arg(long)]
        music_only: bool,
        #[arg(long)]
        export: Option<std::path::PathBuf>,
        #[arg(long)]
        unmount: bool,
    },
    /// Bulk-download all Camera Roll (/DCIM) or Synced Photos (/PhotoData/Sync) over AFC.
    PullCamera {
        output_dir: std::path::PathBuf,
        #[arg(long)]
        synced: bool,
    },
    /// Edit metadata tags of an existing item (Music, Audiobook, Movie, Podcast, Book, Ringtone).
    Metadata {
        category: CliMediaKind,
        #[arg(allow_hyphen_values = true)]
        id: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        artist: Option<String>,
        #[arg(long)]
        album: Option<String>,
        #[arg(long)]
        genre: Option<String>,
        #[arg(long)]
        year: Option<u32>,
        #[arg(long)]
        track: Option<u32>,
        #[arg(long, default_value = "litunes")]
        host_name: String,
    },
    /// Update cover artwork of an existing item (Music, Audiobook, Movie, Podcast).
    Artwork {
        category: CliMediaKind,
        #[arg(allow_hyphen_values = true)]
        id: String,
        cover: std::path::PathBuf,
        #[arg(long, default_value = "litunes")]
        host_name: String,
    },
    /// Remove all items from a media category (requires --yes).
    Clear {
        category: CliMediaKind,
        #[arg(long)]
        yes: bool,
        #[arg(long, default_value = "litunes")]
        host_name: String,
    },
    /// Group local files by extension, inspect audio ID3 tags, and list unified sync + App Documents destinations.
    SmartPlan {
        #[arg(required = true)]
        files: Vec<std::path::PathBuf>,
    },
    /// Execute a Smart Send upload to either a native sync category (`sync:*`) or App Documents (`app:<bundle_id>`).
    SmartSend {
        /// Target ID (`sync:music`, `sync:audiobook`, `app:org.videolan.vlc-ios`, etc.), or use --plan-json.
        #[arg(long)]
        target: Option<String>,
        #[arg(long)]
        plan_json: Option<std::path::PathBuf>,
        #[arg(long)]
        album: Option<String>,
        #[arg(long)]
        artist: Option<String>,
        #[arg(long, default_value = "litunes")]
        host_name: String,
        files: Vec<std::path::PathBuf>,
    },
    /// Browse device media or App Documents with per-item edit/artwork/pull/remove capability flags.
    Browse {
        category: Option<CliMediaKind>,
        #[arg(long)]
        bundle_id: Option<String>,
        #[arg(long)]
        dir: Option<String>,
    },
    /// List, create, update, or delete Music playlists on the device.
    Playlist {
        #[command(subcommand)]
        action: PlaylistCommand,
    },
    /// Serve local photos/videos over Wi-Fi HTTP and print a terminal QR code for Camera Roll import.
    QrImport {
        /// Port to bind (defaults to 8080, falls back to any free port if busy).
        #[arg(long, default_value_t = 8080)]
        port: u16,
        /// Stop the HTTP server automatically after serving the first file download.
        #[arg(long)]
        once: bool,
        /// Print URL/QR/JSON metadata and exit immediately without waiting for connections.
        #[arg(long)]
        no_wait: bool,
        /// Local image/video files to share.
        #[arg(required = true)]
        files: Vec<std::path::PathBuf>,
    },
    /// Aggregate summary counts (tracks, albums, artists, duration_ms, bytes) without full item listing.
    Stats {
        #[arg(value_enum, default_value_t = CliMediaKind::Music)]
        kind: CliMediaKind,
    },
}

#[derive(Subcommand)]
enum PlaylistCommand {
    /// List visible Music playlists and their tracks.
    List,
    /// Create a new Music playlist (metadata-only ATC sync).
    Create {
        name: String,
        #[arg(allow_hyphen_values = true)]
        track_pids: Vec<i64>,
        #[arg(long, default_value = "litunes")]
        host_name: String,
    },
    /// Replace a playlist's name and ordered track list (metadata-only ATC sync).
    Update {
        #[arg(allow_hyphen_values = true)]
        pid: i64,
        name: String,
        #[arg(allow_hyphen_values = true)]
        track_pids: Vec<i64>,
        #[arg(long, default_value = "litunes")]
        host_name: String,
    },
    /// Delete a PC-synced Music playlist (keeps all tracks).
    Delete {
        #[arg(allow_hyphen_values = true)]
        pid: i64,
        #[arg(long, default_value = "litunes")]
        host_name: String,
    },
}

#[derive(Subcommand)]
enum AppDocsCommand {
    /// List all apps with UIFileSharingEnabled=true.
    Apps,
    /// List files inside an app's /Documents directory.
    Ls {
        bundle_id: String,
        #[arg(long)]
        dir: Option<String>,
    },
    /// Upload a local file into an app's /Documents directory.
    Push {
        bundle_id: String,
        local_file: std::path::PathBuf,
        #[arg(long)]
        remote_name: Option<String>,
    },
    /// Download a file from an app's /Documents directory.
    Pull {
        bundle_id: String,
        remote_path: String,
        #[arg(short, long)]
        output: std::path::PathBuf,
    },
    /// Remove a file or directory from an app's /Documents directory.
    Rm {
        bundle_id: String,
        remote_path: String,
    },
    /// Scan `.Trash` / `.Trashes` sizes across all file-sharing apps.
    TrashScan,
    /// Empty `.Trash` / `.Trashes` inside an app's `/Documents` container (or all apps if omitted).
    CleanTrash { bundle_id: Option<String> },
}

#[derive(Clone, Copy, ValueEnum)]
enum CliPreviewMode {
    Homescreen,
    Lockscreen,
    Auto,
}

#[derive(Clone, Copy, ValueEnum)]
enum CliPowerAction {
    Restart,
    Shutdown,
    Sleep,
    EnterRecovery,
}

#[derive(Subcommand)]
enum ServiceCommand {
    /// Read battery diagnostics.
    Battery,
    /// Read storage breakdown.
    Storage,
    /// Read full lockdownd device properties (ideviceinfo equivalent).
    FullInfo,
    /// Read device clock & timezone.
    Date,
    /// Export homescreen or lockscreen wallpaper preview PNG (no Developer Mode needed).
    SpringboardPreview {
        #[arg(long, value_enum, default_value_t = CliPreviewMode::Auto)]
        mode: CliPreviewMode,
        #[arg(short, long)]
        output: std::path::PathBuf,
    },
    /// Export an app icon PNG from SpringBoard.
    SpringboardIcon {
        bundle_id: String,
        #[arg(short, long)]
        output: std::path::PathBuf,
    },
    /// Read SpringBoard home screen pages & icon layout.
    SpringboardLayout,
    /// List crash reports (and optionally copy them to a local directory).
    Crashlogs {
        #[arg(short, long)]
        output_dir: Option<std::path::PathBuf>,
    },
    /// Capture live syslog lines from the device.
    Syslog {
        #[arg(long, default_value_t = 30)]
        lines: usize,
        #[arg(long)]
        filter: Option<String>,
    },
    /// Measure AFC write/read throughput in MiB/s.
    Speedtest {
        #[arg(long, default_value_t = 8)]
        mb: usize,
    },
    /// Restart, shutdown, sleep, or enter Recovery mode (requires --yes).
    Power {
        #[arg(value_enum)]
        action: CliPowerAction,
        #[arg(long)]
        yes: bool,
    },
    /// Query available IPSW firmwares from api.ipsw.me.
    FirmwareList {
        #[arg(long, default_value = "iPhone16,2")]
        product: String,
        #[arg(long)]
        signed: bool,
    },
    /// Inspect a local backup directory.
    BackupInfo { dir: std::path::PathBuf },
    /// Validate Lockdown pairing record.
    PairCheck,
    /// Read USB cable / charger power negotiation info.
    Cable,
    /// Read /PhotoData/Photos.sqlite album counts.
    Gallery,
    /// Watch lock/unlock state and optionally update wallpaper PNG.
    Lockwatch {
        #[arg(long)]
        once: bool,
        #[arg(short, long)]
        output: Option<std::path::PathBuf>,
    },
    /// Run all safe read-only device checks.
    TestAll,
    /// Run incremental, full, or selective (`--only`) pure-Rust iOS backup (USB or Wi-Fi).
    Backup {
        dir: std::path::PathBuf,
        #[arg(long)]
        full: bool,
        /// Selective streaming backup: keep only comma-separated categories (sms,contacts,calls,notes,calendar,safari,voicemail,whatsapp) and discard other files in-flight.
        #[arg(long)]
        only: Option<String>,
    },
    /// Extract files/databases from a local backup (supports encrypted backups).
    BackupExtract {
        backup_dir: std::path::PathBuf,
        output_dir: std::path::PathBuf,
        /// Category to extract: all, messages, contacts, contacts-images, calls, voicememos, notes, whatsapp, safari-bookmarks, safari-history, safari-tabs, calendar, health, journal, books-annotations, preview-documents, iwork, podcasts
        #[arg(short, long)]
        category: Option<String>,
        /// Extract arbitrary files whose relativePath contains this substring (case-insensitive, e.g. `sms.db`).
        #[arg(long)]
        file: Option<String>,
        /// Extract arbitrary files whose domain contains this substring (case-insensitive, e.g. `AppDomain-com.apple.Maps`).
        #[arg(long)]
        domain: Option<String>,
        /// Preserve original `<domain>/<relativePath>` folder structure when using `--file`/`--domain`.
        #[arg(short, long)]
        relative: bool,
        /// Number of parallel worker threads for decryption/copying (`0` = auto).
        #[arg(long, default_value_t = 0)]
        workers: usize,
        /// Read backup encryption password from stdin (or set LITUNES_BACKUP_PASSWORD).
        #[arg(long)]
        password_stdin: bool,
    },
    /// Export a category from an extracted backup (VCF/CSV/JSON/TXT/ICS/HTML/MD/OPML/XML/PDF/PNG).
    BackupExport {
        extracted_dir: std::path::PathBuf,
        output_dir: std::path::PathBuf,
        #[arg(short, long, default_value = "all")]
        kind: String,
    },
    /// Compare two iOS backup snapshots (Manifest.db diff: added, modified, removed files).
    BackupDiff {
        older_dir: std::path::PathBuf,
        newer_dir: std::path::PathBuf,
        /// Cap the number of sample file entries returned per diff bucket (`0` = unlimited).
        #[arg(long, default_value_t = 100)]
        max_entries: usize,
        /// Read backup encryption password from stdin (or set LITUNES_BACKUP_PASSWORD).
        #[arg(long)]
        password_stdin: bool,
    },
    /// Search across all exported backup categories (SMS, recovered SMS, WhatsApp, Notes, Contacts, Calls, Safari, Podcasts, iWork).
    BackupSearch {
        export_dir: std::path::PathBuf,
        query: String,
        /// Maximum number of search hits (`0` = unlimited).
        #[arg(long, default_value_t = 100)]
        limit: usize,
    },
    /// List merged People across exported SMS/iMessage, WhatsApp, and Calls.
    BackupPeople {
        export_dir: std::path::PathBuf,
    },
    /// Export one person's complete chronological timeline (SMS + WhatsApp + Calls) as HTML, CSV, and JSON.
    BackupPerson {
        export_dir: std::path::PathBuf,
        /// Person name, phone number, or identifier substring.
        person: String,
        output_dir: std::path::PathBuf,
    },
    /// Create a hardlink-safe point-in-time snapshot of an iOS backup directory (payload blobs hardlinked, SQLite/plist metadata always copied).
    BackupSnapshot {
        #[arg(long)]
        source: std::path::PathBuf,
        #[arg(long)]
        history_dir: std::path::PathBuf,
        /// Optional snapshot directory name (defaults to `snapshot-<unix_ts>`).
        #[arg(long)]
        label: Option<String>,
    },
    /// Generate (and optionally install) a `systemd --user` service + timer for scheduled Wi-Fi/USB backups.
    BackupSchedule {
        #[arg(long)]
        backup_dir: std::path::PathBuf,
        /// Optional history directory for automatic post-backup hardlink snapshots.
        #[arg(long)]
        history_dir: Option<std::path::PathBuf>,
        /// systemd `OnCalendar` expression (e.g. `daily`, `*-*-* 03:00:00`).
        #[arg(long, default_value = "daily")]
        on_calendar: String,
        /// Optional selective backup categories (e.g. `sms,contacts,calls,notes`).
        #[arg(long)]
        only: Option<String>,
        /// Write the generated units into `~/.config/systemd/user/`.
        #[arg(long)]
        write: bool,
    },
    /// Search `Manifest.db` files using SQLite LIKE patterns (`%` / `_`) or list the largest files in a backup.
    BackupFiles {
        backup_dir: std::path::PathBuf,
        /// SQLite LIKE domain filter (e.g. `CameraRollDomain`, `%whatsapp%`).
        #[arg(long)]
        domain: Option<String>,
        /// SQLite LIKE relativePath filter (e.g. `%.mov`, `%.sqlite`, `Media/DCIM/%`).
        #[arg(long)]
        path: Option<String>,
        /// Sort results descending by file size ("largest files" view).
        #[arg(long)]
        largest: bool,
        /// Maximum number of files to return (`0` = unlimited).
        #[arg(long, default_value_t = 50)]
        limit: usize,
        /// Read backup encryption password from stdin (or set LITUNES_BACKUP_PASSWORD).
        #[arg(long)]
        password_stdin: bool,
    },
    /// Replace a single file inside a plain or encrypted backup (re-encrypts payload, updates Size/SHA-1 Digest & Manifest.db; requires --yes).
    BackupReplace {
        backup_dir: std::path::PathBuf,
        /// Target fileID (40-char hex) or `domain:relativePath` (e.g. `HomeDomain:Library/SMS/sms.db`).
        target: String,
        /// Local replacement file to encrypt/copy into the backup.
        new_file: std::path::PathBuf,
        /// Read backup encryption password from stdin (or set LITUNES_BACKUP_PASSWORD).
        #[arg(long)]
        password_stdin: bool,
        #[arg(long)]
        yes: bool,
    },
    /// Delete a single file from a plain or encrypted backup (removes blob + Manifest.db row and re-encrypts Manifest.db; requires --yes).
    BackupDelete {
        backup_dir: std::path::PathBuf,
        /// Target fileID (40-char hex) or `domain:relativePath`.
        target: String,
        /// Read backup encryption password from stdin (or set LITUNES_BACKUP_PASSWORD).
        #[arg(long)]
        password_stdin: bool,
        #[arg(long)]
        yes: bool,
    },
    /// Verify structural & SHA-1 integrity of a plain or encrypted backup (missing blobs, orphan files, SHA-1 digests).
    BackupVerify {
        backup_dir: std::path::PathBuf,
        /// Skip SHA-1 payload digest verification (faster structural-only check).
        #[arg(long)]
        no_sha1: bool,
        /// Maximum sample issues listed per bucket (`0` = unlimited).
        #[arg(long, default_value_t = 50)]
        max_issues: usize,
        /// Read backup encryption password from stdin (or set LITUNES_BACKUP_PASSWORD).
        #[arg(long)]
        password_stdin: bool,
    },
    /// Restore a local backup onto the connected iOS device (overwrites device data; requires --yes).
    BackupRestore {
        backup_dir: std::path::PathBuf,
        /// Read backup encryption password from stdin (or set LITUNES_BACKUP_PASSWORD).
        #[arg(long)]
        password_stdin: bool,
        #[arg(long)]
        yes: bool,
    },
    /// Factory reset (Erase All Content & Settings) on the connected iOS device (requires --yes).
    Erase {
        #[arg(long)]
        yes: bool,
    },
    /// Detect Normal / Recovery / DFU mode + marketing device name.
    FirmwareStatus,
    /// Download IPSW firmware with resume + SHA-1 verification.
    FirmwareDownload {
        version: String,
        output_dir: std::path::PathBuf,
    },
    /// Update or clean-restore iOS from an IPSW (requires --yes; pass --all for parallel multi-device flash).
    FirmwareApply {
        ipsw: std::path::PathBuf,
        #[arg(long)]
        restore: bool,
        /// Flash all connected USB iOS devices in parallel using the same IPSW.
        #[arg(long)]
        all: bool,
        #[arg(long)]
        yes: bool,
    },
    /// List provisioning profiles installed on device.
    Profiles,
    /// Capture Developer Mode screenshot.
    Screenshot { output: std::path::PathBuf },
    /// Simulate GPS coordinates (requires Developer Mode).
    SetLocation {
        #[arg(allow_hyphen_values = true)]
        lat: f64,
        #[arg(allow_hyphen_values = true)]
        lon: f64,
    },
    /// Pair this host with the connected iOS device via Lockdown.
    Pair,
    /// Unpair this host from the connected iOS device (requires --yes).
    Unpair {
        #[arg(long)]
        yes: bool,
    },
    /// Export the device's Lockdown (or iOS 17.4+ Remote Pairing with --remote) file atomically with 0600 permissions.
    PairingExport {
        output: std::path::PathBuf,
        /// Generate an iOS 17.4+ Remote Pairing (`RPPairing`) file instead of a Lockdown pairing record.
        #[arg(long)]
        remote: bool,
    },
    /// List installed sideload/debug apps (SideStore, LiveContainer, StikDebug, Feather, etc.) with known pairing-file paths.
    PairingApps,
    /// Push the device's Lockdown (or --remote RPPairing) file directly into an app's `/Documents` container via HouseArrest AFC.
    PairingPush {
        bundle_id: String,
        /// Optional relative path inside `/Documents` (defaults to the known path for the app, or `pairingFile.plist`).
        #[arg(long)]
        path: Option<String>,
        /// Generate and push an iOS 17.4+ Remote Pairing (`RPPairing`) file instead of Lockdown.
        #[arg(long)]
        remote: bool,
    },
    /// Enable or disable encrypted iOS backups (requires --yes).
    BackupEncryption {
        /// "on" or "off"
        state: String,
        /// Read encryption password from stdin (or set LITUNES_BACKUP_PASSWORD, or prompt interactively).
        #[arg(long)]
        password_stdin: bool,
        #[arg(long)]
        backup_dir: Option<std::path::PathBuf>,
        #[arg(long)]
        yes: bool,
    },
    /// Print Linux udev rules for non-root Apple Normal/Recovery/DFU access.
    UdevRule,
    /// Discover Wi-Fi (Network) paired Apple devices.
    Network,
    /// Start AirPlay Screen Mirroring receiver (pipes video to GStreamer `gst-launch-1.0` or `ffplay`).
    Airplay {
        /// Advertised AirPlay receiver name.
        #[arg(long, default_value = "LiTunes-AirPlay")]
        name: String,
        /// TCP port to listen on.
        #[arg(long, default_value_t = 7000)]
        port: u16,
        /// Video player backend (`gstreamer` or `ffplay`).
        #[arg(long, default_value = "gstreamer")]
        player: String,
    },
    /// Run 2-step jailbreak check (com.apple.afc2 + root /bin probe).
    JailbreakCheck,
    /// Reveal the hidden Developer Mode toggle in iOS Settings.
    RevealDevmode,
    /// Read or toggle Wi-Fi Sync (EnableWifiConnections).
    WifiSync {
        /// Set true/false (omit to read current status).
        #[arg(long)]
        enable: Option<bool>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum CliAppFilter {
    User,
    System,
    Removable,
    All,
}

impl From<CliAppFilter> for AppFilter {
    fn from(v: CliAppFilter) -> Self {
        match v {
            CliAppFilter::User => Self::User,
            CliAppFilter::System => Self::System,
            CliAppFilter::Removable => Self::Removable,
            CliAppFilter::All => Self::All,
        }
    }
}

#[derive(Subcommand)]
enum AppsCommand {
    /// List installed applications on the device.
    List {
        #[arg(long = "type", value_enum, default_value_t = CliAppFilter::Removable)]
        filter: CliAppFilter,
    },
    /// Install or upgrade a local .ipa file on the iOS device.
    Install {
        ipa_path: std::path::PathBuf,
        #[arg(long)]
        upgrade: bool,
    },
    /// Uninstall an app by bundle ID (requires --yes).
    Uninstall {
        bundle_id: String,
        #[arg(long)]
        yes: bool,
    },
    /// Search the iOS App Store.
    StoreSearch {
        term: String,
        #[arg(long, default_value = "us")]
        country: String,
        #[arg(long, default_value_t = 15)]
        limit: usize,
    },
    /// Check App Store authentication info (built-in ipatool-core).
    StoreAuthInfo,
    /// Authenticate with Apple App Store (built-in ipatool-core, SAP + 2FA).
    StoreAuthLogin {
        #[arg(short, long)]
        email: Option<String>,
        /// Read Apple ID password from stdin (or set LITUNES_STORE_PASSWORD).
        #[arg(long)]
        password_stdin: bool,
        #[arg(long)]
        auth_code: Option<String>,
    },
    /// Revoke saved App Store credentials (built-in ipatool-core).
    StoreAuthRevoke,
    /// Download an .ipa from the App Store (built-in ipatool-core, optionally installing it immediately).
    StoreDownload {
        bundle_id: String,
        #[arg(short, long)]
        output: std::path::PathBuf,
        #[arg(long)]
        purchase: bool,
        #[arg(long)]
        install: bool,
    },
    /// List already-owned / purchased App Store apps (built-in ipatool-core).
    StorePurchases {
        #[arg(long, default_value_t = 50)]
        limit: usize,
        #[arg(long, default_value_t = 1)]
        page: usize,
    },
}

#[derive(Subcommand)]
enum IcloudCommand {
    /// Show saved iCloud session status.
    Status,
    /// Interactive iCloud sign-in (with 2FA prompt).
    Login {
        #[arg(long)]
        apple_id: Option<String>,
        #[arg(long)]
        save: bool,
        #[arg(long)]
        no_save: bool,
    },
    /// Remove saved Apple ID config and all iCloud session cookies.
    Logout,
    /// Show iCloud account storage quota and per-media breakdown.
    Storage {
        #[arg(long)]
        apple_id: Option<String>,
    },
    /// List Find My Apple devices, battery, and GPS location.
    Devices {
        #[arg(long)]
        apple_id: Option<String>,
    },
    /// List iCloud Drive directory contents.
    DriveLs {
        #[arg(long)]
        apple_id: Option<String>,
        #[arg(default_value = "/")]
        path: String,
    },
    /// Download a file from iCloud Drive.
    DrivePull {
        #[arg(long)]
        apple_id: Option<String>,
        remote_path: String,
        output: std::path::PathBuf,
    },
    /// Upload a local file to iCloud Drive.
    DrivePush {
        #[arg(long)]
        apple_id: Option<String>,
        local_file: std::path::PathBuf,
        #[arg(default_value = "/")]
        remote_dir: String,
    },
    /// List recent iCloud Photos.
    Photos {
        #[arg(long)]
        apple_id: Option<String>,
        #[arg(short = 'n', long, default_value_t = 20)]
        limit: usize,
    },
    /// Download recent iCloud Photos to a local directory.
    PhotosPull {
        #[arg(long)]
        apple_id: Option<String>,
        output_dir: std::path::PathBuf,
        #[arg(short = 'n', long, default_value_t = 10)]
        limit: usize,
    },
    /// List iCloud Contacts (and optionally export to .vcf).
    Contacts {
        #[arg(long)]
        apple_id: Option<String>,
        #[arg(long)]
        vcf: Option<std::path::PathBuf>,
    },
    /// List upcoming iCloud Calendar events.
    Calendar {
        #[arg(long)]
        apple_id: Option<String>,
        #[arg(long, default_value_t = 14)]
        days: u32,
    },
    /// List iCloud Reminders.
    Reminders {
        #[arg(long)]
        apple_id: Option<String>,
    },
    /// Reverse-geocode GPS coordinates into street & house-number address via OSM Nominatim.
    ReverseGeocode {
        #[arg(allow_hyphen_values = true)]
        lat: f64,
        #[arg(allow_hyphen_values = true)]
        lon: f64,
    },
    /// Build a 3x3 OpenStreetMap street-level PNG map centered on GPS coordinates.
    Map {
        #[arg(allow_hyphen_values = true)]
        lat: f64,
        #[arg(allow_hyphen_values = true)]
        lon: f64,
        #[arg(long, default_value_t = 16)]
        zoom: u8,
        #[arg(short, long, default_value = "iphone_map.png")]
        output: std::path::PathBuf,
    },
    /// Fetch iCloud storage, Find My devices, street-level address & optional OSM map PNG.
    Fetch {
        #[arg(long)]
        apple_id: Option<String>,
        #[arg(long)]
        force: bool,
        #[arg(long)]
        map_output: Option<std::path::PathBuf>,
        #[arg(long, default_value_t = 16)]
        zoom: u8,
        #[arg(long)]
        cache_json: Option<std::path::PathBuf>,
    },
    /// Play Find My sound on a device index (requires --yes).
    PlaySound {
        #[arg(long)]
        apple_id: Option<String>,
        #[arg(default_value_t = 0)]
        index: usize,
        #[arg(long)]
        yes: bool,
    },
    /// Run an iCloud action (storage, devices, drive-ls, photos, mail, notes, contacts, calendar, reminders, hidemyemail, invites, doctor).
    Run {
        #[arg(long)]
        apple_id: Option<String>,
        subcommand: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

fn exit_after_output(code: i32) -> ! {
    use std::io::Write;
    let _ = std::io::stdout().flush();
    std::process::exit(code)
}

fn format_human_scalar(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Null => "—".to_string(),
        serde_json::Value::Bool(b) => b.to_string(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::String(s) => s.clone(),
        _ => v.to_string(),
    }
}

fn format_human_value(val: &serde_json::Value, indent: usize) -> String {
    let pad = " ".repeat(indent);
    match val {
        serde_json::Value::Null
        | serde_json::Value::Bool(_)
        | serde_json::Value::Number(_)
        | serde_json::Value::String(_) => format!("{pad}{}", format_human_scalar(val)),
        serde_json::Value::Array(arr) => {
            if arr.is_empty() {
                return format!("{pad}(empty)");
            }
            let mut lines = Vec::new();
            for item in arr {
                match item {
                    serde_json::Value::Object(map) => {
                        let mut first = true;
                        for (k, v) in map {
                            let prefix = if first {
                                first = false;
                                format!("{pad}- ")
                            } else {
                                format!("{pad}  ")
                            };
                            match v {
                                serde_json::Value::Object(_) | serde_json::Value::Array(_) => {
                                    lines.push(format!("{prefix}{k}:"));
                                    lines.push(format_human_value(v, indent + 4));
                                }
                                _ => lines.push(format!("{prefix}{k}: {}", format_human_scalar(v))),
                            }
                        }
                        if first {
                            lines.push(format!("{pad}- {{}}"));
                        }
                    }
                    serde_json::Value::Array(_) => {
                        lines.push(format!("{pad}-"));
                        lines.push(format_human_value(item, indent + 2));
                    }
                    _ => lines.push(format!("{pad}- {}", format_human_scalar(item))),
                }
            }
            lines.join("\n")
        }
        serde_json::Value::Object(map) => {
            if map.is_empty() {
                return format!("{pad}(empty)");
            }
            let mut lines = Vec::new();
            for (k, v) in map {
                match v {
                    serde_json::Value::Array(arr)
                        if arr.iter().all(|x| !x.is_object() && !x.is_array()) && arr.len() <= 6 =>
                    {
                        if arr.is_empty() {
                            lines.push(format!("{pad}{k}: []"));
                        } else {
                            let joined: Vec<String> = arr.iter().map(format_human_scalar).collect();
                            lines.push(format!("{pad}{k}: {}", joined.join(", ")));
                        }
                    }
                    serde_json::Value::Object(_) | serde_json::Value::Array(_) => {
                        lines.push(format!("{pad}{k}:"));
                        lines.push(format_human_value(v, indent + 2));
                    }
                    _ => lines.push(format!("{pad}{k}: {}", format_human_scalar(v))),
                }
            }
            lines.join("\n")
        }
    }
}

fn classify_error_code(err: &anyhow::Error) -> &'static str {
    let msg = format!("{err:#}").to_lowercase();
    if msg.contains("no ios device") || msg.contains("no device connected") || msg.contains("usbmuxd") {
        "device_not_found"
    } else if msg.contains("pair") || msg.contains("trust") {
        "pairing_required"
    } else if msg.contains("locked") || msg.contains("passcode") {
        "device_locked"
    } else if msg.contains("not found") || msg.contains("no such file") {
        "not_found"
    } else if msg.contains("permission denied") {
        "permission_denied"
    } else if msg.contains("--yes") || msg.contains("refusing") {
        "confirmation_required"
    } else {
        "command_failed"
    }
}

fn read_password_from_stdin() -> Result<String> {
    use std::io::BufRead;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}

fn prompt_password_hidden(prompt: &str) -> Result<String> {
    let pw = rpassword::prompt_password(prompt)?;
    Ok(pw.trim_end_matches(['\r', '\n']).to_string())
}

fn resolve_secret(
    password_stdin: bool,
    env_var: &str,
    prompt: &str,
    required: bool,
) -> Result<Option<String>> {
    use std::io::IsTerminal;
    if password_stdin {
        let pw = read_password_from_stdin()?;
        anyhow::ensure!(!pw.is_empty(), "empty password read from stdin");
        return Ok(Some(pw));
    }
    if let Ok(pw) = std::env::var(env_var)
        && !pw.is_empty()
    {
        return Ok(Some(pw));
    }
    if required {
        if std::io::stdin().is_terminal() {
            let pw = prompt_password_hidden(prompt)?;
            anyhow::ensure!(!pw.is_empty(), "password cannot be empty");
            return Ok(Some(pw));
        }
        anyhow::bail!("password required: pass --password-stdin or set {env_var}");
    }
    Ok(None)
}

fn print_out<T: Serialize + std::fmt::Debug>(
    schema: &'static str,
    data: &T,
    json: bool,
) -> Result<()> {
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&JsonEnvelope::ok(schema, data))?
        );
    } else if let Ok(val) = serde_json::to_value(data) {
        println!("{}", format_human_value(&val, 0));
    } else {
        println!("{data:#?}");
    }
    Ok(())
}

fn print_icloud_out(
    schema: &'static str,
    rep: &litunes_icloud::IcloudCommandOutput,
    json: bool,
) -> Result<()> {
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(&rep.output) {
        print_out(schema, &val, json)
    } else if json {
        print_out(schema, rep, true)
    } else {
        if !rep.output.is_empty() {
            println!("{}", rep.output);
        }
        Ok(())
    }
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let json = cli.json;
    if let Err(err) = run(cli).await {
        if json {
            let payload = serde_json::json!({
                "schema": "litunes.error",
                "ok": false,
                "error": {
                    "code": classify_error_code(&err),
                    "message": err.to_string(),
                    "details": format!("{err:#}"),
                }
            });
            println!(
                "{}",
                serde_json::to_string_pretty(&payload).unwrap_or_default()
            );
            let _ = std::io::stdout().flush();
        } else {
            eprintln!("Error: {err:#}");
        }
        std::process::exit(1);
    }
}

#[derive(Serialize, Debug)]
struct DoctorTool {
    name: &'static str,
    found: bool,
    version: Option<String>,
}

#[derive(Serialize, Debug)]
struct DoctorReport {
    version: &'static str,
    os: &'static str,
    arch: &'static str,
    usbmuxd_socket: bool,
    connected_devices_count: Option<usize>,
    lockdown_dir_readable: bool,
    pairing_records_count: usize,
    wifi_mdns_devices_count: usize,
    icloud_backend: Option<String>,
    tools: Vec<DoctorTool>,
}

async fn probe_tool(name: &'static str, version_arg: &str) -> DoctorTool {
    let res = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        tokio::process::Command::new(name)
            .arg(version_arg)
            .stdin(std::process::Stdio::null())
            .output(),
    )
    .await;
    match res {
        Ok(Ok(out)) => {
            let raw = if out.stdout.is_empty() {
                String::from_utf8_lossy(&out.stderr).to_string()
            } else {
                String::from_utf8_lossy(&out.stdout).to_string()
            };
            let first = raw
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .map(str::to_string);
            DoctorTool {
                name,
                found: true,
                version: first,
            }
        }
        _ => DoctorTool {
            name,
            found: false,
            version: None,
        },
    }
}

async fn run_doctor() -> DoctorReport {
    #[cfg(unix)]
    let usbmuxd_socket = std::path::Path::new("/var/run/usbmuxd").exists();
    #[cfg(not(unix))]
    let usbmuxd_socket = false;

    let connected_devices_count = list_devices().await.ok().map(|v| v.len());
    let lockdown_status = litunes_core::wifi::inspect_lockdown_dir();
    let wifi_mdns_devices_count = litunes_core::wifi::browse_wifi_endpoints()
        .await
        .map(|v| v.len())
        .unwrap_or(0);

    let icloud_backend = Some("built-in (icloud-rs)".to_string());

    let tool_specs = [
        ("ffmpeg", "-version"),
        ("ffplay", "-version"),
        ("gst-launch-1.0", "--version"),
        ("xdg-open", "--version"),
    ];
    let mut tools = Vec::with_capacity(tool_specs.len() + 1);
    for (name, flag) in tool_specs {
        tools.push(probe_tool(name, flag).await);
    }
    tools.push(DoctorTool {
        name: "restore",
        found: true,
        version: Some("built-in (idevice::services::restore)".into()),
    });
    tools.push(DoctorTool {
        name: "usbmux",
        found: true,
        version: Some(if usbmuxd_socket {
            "usbmuxd socket + built-in fallback (rusbmux/nusb)".into()
        } else {
            "built-in direct USB (rusbmux/nusb)".into()
        }),
    });

    DoctorReport {
        version: env!("CARGO_PKG_VERSION"),
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        usbmuxd_socket,
        connected_devices_count,
        lockdown_dir_readable: lockdown_status.readable,
        pairing_records_count: lockdown_status.pairing_records,
        wifi_mdns_devices_count,
        icloud_backend,
        tools,
    }
}

async fn run(cli: Cli) -> Result<()> {
    let udid = cli.device.as_deref();
    match cli.command {
        Command::Ui {
            action: UiCommand::Nav,
        } => {
            let tree = navigation_tree();
            print_out("litunes.ui.nav", &tree, cli.json)?;
        }
        Command::Device { action } => match action {
            DeviceCommand::List => {
                let devs = list_devices().await?;
                print_out("litunes.device.list", &devs, cli.json)?;
            }
            DeviceCommand::Info => {
                let info = read_device_summary(udid).await?;
                print_out("litunes.device.info", &info, cli.json)?;
            }
        },
        Command::Media { action } => match action {
            MediaCommand::Init {
                dry_run,
                yes,
                host_name,
            } => {
                let plan = litunes_media::plan_init(udid, &host_name).await?;
                if dry_run || plan.readiness == litunes_media::InitReadiness::AlreadyInitialised {
                    print_out("litunes.media.init.plan", &plan, cli.json)?;
                } else {
                    anyhow::ensure!(
                        yes,
                        "pass --yes to write to the phone (or --dry-run to only show the plan)"
                    );
                    let rep = litunes_media::run_init(udid, &plan).await?;
                    print_out("litunes.media.init", &rep, cli.json)?;
                }
            }
            MediaCommand::Verify { category } => {
                let kind: litunes_media::MediaKind =
                    category.unwrap_or(CliMediaKind::Music).into();
                let rep = litunes_media::audit_media_category(udid, kind).await?;
                print_out("litunes.media.verify", &rep, cli.json)?;
                if !rep.all_ok {
                    exit_after_output(3);
                }
            }
            MediaCommand::Categories => {
                let cats = litunes_media::supported_categories();
                print_out("litunes.media.categories", &cats, cli.json)?;
            }
            MediaCommand::CameraAlbums => {
                let gal = litunes_media::list_camera_gallery(udid).await?;
                print_out("litunes.media.camera.albums", &gal.to_overview(), cli.json)?;
            }
            MediaCommand::List { kind, album } => match kind {
                CliMediaKind::Music => {
                    let data = litunes_media::list_music(udid).await?;
                    print_out("litunes.media.music", &data, cli.json)?;
                }
                CliMediaKind::Audiobook => {
                    let data = litunes_media::list_audiobooks(udid).await?;
                    print_out("litunes.media.audiobooks", &data, cli.json)?;
                }
                CliMediaKind::Book => {
                    let data = litunes_media::list_books(udid).await?;
                    print_out("litunes.media.books", &data, cli.json)?;
                }
                CliMediaKind::Movie => {
                    let data = litunes_media::list_movies(udid).await?;
                    print_out("litunes.media.movies", &data, cli.json)?;
                }
                CliMediaKind::Podcast => {
                    let data = litunes_media::list_podcasts(udid).await?;
                    print_out("litunes.media.podcasts", &data, cli.json)?;
                }
                CliMediaKind::Ringtone => {
                    let data = litunes_media::list_ringtones(udid).await?;
                    print_out("litunes.media.ringtones", &data, cli.json)?;
                }
                CliMediaKind::Photo => {
                    let data = litunes_media::list_photos(udid).await?;
                    print_out("litunes.media.photos", &data, cli.json)?;
                }
                CliMediaKind::Camera => {
                    if let Some(ref album_q) = album {
                        let gal = litunes_media::list_camera_gallery(udid).await?;
                        let found = gal.find_album(album_q).ok_or_else(|| {
                            let names: Vec<&str> =
                                gal.albums.iter().map(|a| a.id.as_str()).collect();
                            anyhow::anyhow!(
                                "Camera Roll album '{album_q}' not found (available: {})",
                                names.join(", ")
                            )
                        })?;
                        print_out("litunes.media.camera.album", found, cli.json)?;
                    } else {
                        let data = litunes_media::list_dcim(udid).await?;
                        print_out("litunes.media.camera", &data, cli.json)?;
                    }
                }
            },
            MediaCommand::Pull {
                remote_path,
                output,
            } => {
                #[derive(Debug, Serialize)]
                struct PullReport {
                    remote_path: String,
                    output: String,
                    bytes: usize,
                }
                // `/Books/<name>.epub` is an *unpacked directory* on iOS: re-pack it into a real `.epub`.
                if let Some(rel) = remote_path.strip_prefix("/Books/") {
                    let (_dev, provider) = litunes_core::connect_provider(udid).await?;
                    let books = litunes_media::books::list_books(&*provider).await?;
                    let rel_trim = rel.trim_matches('/');
                    if let Some(b) = books
                        .iter()
                        .find(|b| b.path.trim_matches('/') == rel_trim)
                    {
                        let (_entry, bytes) = litunes_media::books::pull_book(
                            &*provider,
                            &b.persistent_id,
                            &output,
                        )
                        .await?;
                        print_out(
                            "litunes.media.pull",
                            &PullReport {
                                remote_path,
                                output: output.display().to_string(),
                                bytes,
                            },
                            cli.json,
                        )?;
                        return Ok(());
                    }
                }
                let bytes = litunes_media::pull_afc_file(udid, &remote_path, &output).await?;
                print_out(
                    "litunes.media.pull",
                    &PullReport {
                        remote_path,
                        output: output.display().to_string(),
                        bytes,
                    },
                    cli.json,
                )?;
            }
            MediaCommand::BookUnpack {
                id_or_name,
                out_dir,
            } => {
                let (_dev, provider) = litunes_core::connect_provider(udid).await?;
                let (entry, files) =
                    litunes_media::books::unpack_book(&*provider, &id_or_name, &out_dir).await?;
                #[derive(Debug, Serialize)]
                struct BookUnpackReport {
                    persistent_id: String,
                    name: String,
                    artist: String,
                    extension: String,
                    out_dir: String,
                    files: usize,
                }
                print_out(
                    "litunes.media.book.unpack",
                    &BookUnpackReport {
                        persistent_id: entry.persistent_id,
                        name: entry.name,
                        artist: entry.artist,
                        extension: entry.extension,
                        out_dir: out_dir.display().to_string(),
                        files,
                    },
                    cli.json,
                )?;
            }
            MediaCommand::Add {
                kind,
                files,
                album,
                artist,
                no_verify,
                host_name,
            } => {
                let refs: Vec<&std::path::Path> = files.iter().map(|p| p.as_path()).collect();
                match kind {
                    CliMediaKind::Book => {
                        let (_dev, provider) = litunes_core::connect_provider(udid).await?;
                        let trace_dir = std::env::temp_dir()
                            .join(format!("litunes-books-{}", std::process::id()));
                        let _ = std::fs::create_dir_all(&trace_dir);
                        let rep = litunes_media::books::add_books(
                            &*provider, &refs, &host_name, &trace_dir,
                        )
                        .await?;
                        let _ = std::fs::remove_dir_all(&trace_dir);
                        #[derive(Debug, Serialize)]
                        struct BooksAddOut {
                            added_count: usize,
                            total_books: usize,
                            added_ids: Vec<String>,
                        }
                        let out_rep = BooksAddOut {
                            added_count: rep.added.len(),
                            total_books: rep.total_books,
                            added_ids: rep.added.into_iter().map(|b| b.persistent_id).collect(),
                        };
                        print_out("litunes.media.book.add", &out_rep, cli.json)?;
                    }
                    CliMediaKind::Photo => {
                        let (_dev, provider) = litunes_core::connect_provider(udid).await?;
                        let album_name = album.as_deref().unwrap_or("LiTunes");
                        let trace_dir = std::env::temp_dir()
                            .join(format!("litunes-photos-{}", std::process::id()));
                        let _ = std::fs::create_dir_all(&trace_dir);
                        let rep = litunes_media::photos_sync::add_photos(
                            &*provider, album_name, &refs, &host_name, &trace_dir,
                        )
                        .await?;
                        let _ = std::fs::remove_dir_all(&trace_dir);
                        #[derive(Debug, Serialize)]
                        struct PhotosAddOut {
                            added_count: usize,
                            total_photos: usize,
                            added_uuids: Vec<String>,
                        }
                        let out_rep = PhotosAddOut {
                            added_count: rep.added.len(),
                            total_photos: rep.total_photos,
                            added_uuids: rep.added.into_iter().map(|a| a.uuid).collect(),
                        };
                        print_out("litunes.media.photo.add", &out_rep, cli.json)?;
                    }
                    CliMediaKind::Camera => {
                        anyhow::bail!(
                            "Camera Roll (/DCIM) does not support USB add; use Photo synced albums instead"
                        );
                    }
                    _ => {
                        let mk = match kind {
                            CliMediaKind::Music => litunes_media::MediaKind::Music,
                            CliMediaKind::Audiobook => litunes_media::MediaKind::Audiobook,
                            CliMediaKind::Movie => litunes_media::MediaKind::Movie,
                            CliMediaKind::Podcast => litunes_media::MediaKind::Podcast,
                            CliMediaKind::Ringtone => litunes_media::MediaKind::Ringtone,
                            _ => unreachable!(),
                        };
                        let rep = litunes_media::add_media_items_with_options(
                            udid,
                            mk,
                            &refs,
                            album.as_deref(),
                            artist.as_deref(),
                            &host_name,
                            !no_verify,
                        )
                        .await?;
                        print_out("litunes.media.add", &rep, cli.json)?;
                        if rep.verification.as_ref().is_some_and(|v| !v.all_ok) {
                            exit_after_output(3);
                        }
                    }
                }
            }
            MediaCommand::Remove {
                kind,
                ids,
                host_name,
            } => match kind {
                CliMediaKind::Book => {
                    let (_dev, provider) = litunes_core::connect_provider(udid).await?;
                    let trace_dir = std::env::temp_dir()
                        .join(format!("litunes-books-rm-{}", std::process::id()));
                    let _ = std::fs::create_dir_all(&trace_dir);
                    let rep = litunes_media::books::remove_books(
                        &*provider, &ids, &host_name, &trace_dir,
                    )
                    .await?;
                    let _ = std::fs::remove_dir_all(&trace_dir);
                    #[derive(Debug, Serialize)]
                    struct BooksRmOut {
                        removed_ids: Vec<String>,
                        total_books: usize,
                    }
                    print_out(
                        "litunes.media.book.remove",
                        &BooksRmOut {
                            removed_ids: rep.removed_ids,
                            total_books: rep.total_books,
                        },
                        cli.json,
                    )?;
                }
                CliMediaKind::Photo => {
                    let (_dev, provider) = litunes_core::connect_provider(udid).await?;
                    let trace_dir = std::env::temp_dir()
                        .join(format!("litunes-photos-rm-{}", std::process::id()));
                    let _ = std::fs::create_dir_all(&trace_dir);
                    let rep = litunes_media::photos_sync::remove_photos(
                        &*provider, &ids, &host_name, &trace_dir,
                    )
                    .await?;
                    let _ = std::fs::remove_dir_all(&trace_dir);
                    #[derive(Debug, Serialize)]
                    struct PhotosRmOut {
                        removed_ids: Vec<String>,
                        total_photos: usize,
                    }
                    print_out(
                        "litunes.media.photo.remove",
                        &PhotosRmOut {
                            removed_ids: rep.removed_ids,
                            total_photos: rep.total_photos,
                        },
                        cli.json,
                    )?;
                }
                CliMediaKind::Camera => {
                    anyhow::bail!(
                        "Camera Roll (/DCIM) is read-only on the Media tab (iOS Photos.sqlite cannot be updated safely over USB/AFC); delete photos on the iPhone or via `litunes icloud photos` + `litunes icloud photo-delete --id <PHOTO_ID> --yes`."
                    );
                }
                _ => {
                    let pids: Vec<i64> = ids
                        .iter()
                        .map(|s| {
                            s.parse::<i64>().map_err(|_| {
                                anyhow::anyhow!("expected signed 64-bit PID, got '{s}'")
                            })
                        })
                        .collect::<Result<Vec<_>>>()?;
                    let mk = match kind {
                        CliMediaKind::Music => litunes_media::MediaKind::Music,
                        CliMediaKind::Audiobook => litunes_media::MediaKind::Audiobook,
                        CliMediaKind::Movie => litunes_media::MediaKind::Movie,
                        CliMediaKind::Podcast => litunes_media::MediaKind::Podcast,
                        CliMediaKind::Ringtone => litunes_media::MediaKind::Ringtone,
                        _ => unreachable!(),
                    };
                    let rep =
                        litunes_media::remove_media_items(udid, mk, &pids, &host_name).await?;
                    print_out("litunes.media.remove", &rep, cli.json)?;
                }
            },
            MediaCommand::Mount {
                afc_mount,
                out_dir,
                music_only,
                export,
                unmount,
            } => {
                let rep = if unmount {
                    litunes_media::unmount_media(&afc_mount, &out_dir)?
                } else {
                    litunes_media::mount_media(
                        udid,
                        &afc_mount,
                        &out_dir,
                        music_only,
                        export.as_deref(),
                    )?
                };
                print_out("litunes.media.mount", &rep, cli.json)?;
            }
            MediaCommand::PullCamera { output_dir, synced } => {
                let rep = litunes_media::pull_dcim_all(udid, &output_dir, synced).await?;
                print_out("litunes.media.pull_camera", &rep, cli.json)?;
            }
            MediaCommand::Metadata {
                category,
                id,
                title,
                artist,
                album,
                genre,
                year,
                track,
                host_name,
            } => {
                let patch = litunes_media::MediaEditPatch {
                    title,
                    artist,
                    album,
                    genre,
                    year,
                    track_number: track,
                    cover_image: None,
                };
                let rep =
                    litunes_media::edit_media_item(udid, category.into(), &id, patch, &host_name)
                        .await?;
                print_out("litunes.media.metadata", &rep, cli.json)?;
            }
            MediaCommand::Artwork {
                category,
                id,
                cover,
                host_name,
            } => {
                let patch = litunes_media::MediaEditPatch {
                    cover_image: Some(cover),
                    ..Default::default()
                };
                let rep =
                    litunes_media::edit_media_item(udid, category.into(), &id, patch, &host_name)
                        .await?;
                print_out("litunes.media.artwork", &rep, cli.json)?;
            }
            MediaCommand::Clear {
                category,
                yes,
                host_name,
            } => {
                let rep =
                    litunes_media::clear_media_category(udid, category.into(), yes, &host_name)
                        .await?;
                print_out("litunes.media.clear", &rep, cli.json)?;
            }
            MediaCommand::SmartPlan { files } => {
                let plan = litunes_media::plan_smart_send(udid, &files).await?;
                print_out("litunes.media.smart_plan", &plan, cli.json)?;
            }
            MediaCommand::SmartSend {
                target,
                plan_json,
                album,
                artist,
                host_name,
                files,
            } => {
                let assignments: Vec<litunes_media::SmartSendAssignment> =
                    if let Some(json_path) = plan_json {
                        let raw = std::fs::read_to_string(&json_path)?;
                        serde_json::from_str(&raw)?
                    } else {
                        let target_id = target.ok_or_else(|| {
                            anyhow::anyhow!("Specify --target <id> or --plan-json <path>")
                        })?;
                        vec![litunes_media::SmartSendAssignment {
                            target_id,
                            files,
                            remote_names: None,
                            album,
                            artist,
                        }]
                    };
                let rep = litunes_media::execute_smart_send(udid, &assignments, &host_name).await?;
                print_out("litunes.media.smart_send", &rep, cli.json)?;
            }
            MediaCommand::Browse {
                category,
                bundle_id,
                dir,
            } => {
                let rep = if let Some(bid) = bundle_id {
                    litunes_media::browse_app_documents(udid, &bid, dir.as_deref()).await?
                } else if let Some(cat) = category {
                    litunes_media::browse_phone_category(udid, cat.into()).await?
                } else {
                    anyhow::bail!("Specify a media category or --bundle-id <app>");
                };
                print_out("litunes.media.browse", &rep, cli.json)?;
            }
            MediaCommand::AppDocs { action } => match action {
                AppDocsCommand::Apps => {
                    let apps = litunes_media::list_file_sharing_apps(udid).await?;
                    print_out("litunes.media.app_docs.apps", &apps, cli.json)?;
                }
                AppDocsCommand::Ls { bundle_id, dir } => {
                    let ls =
                        litunes_media::list_app_documents(udid, &bundle_id, dir.as_deref()).await?;
                    print_out("litunes.media.app_docs.ls", &ls, cli.json)?;
                }
                AppDocsCommand::Push {
                    bundle_id,
                    local_file,
                    remote_name,
                } => {
                    let rep = litunes_media::push_app_document(
                        udid,
                        &bundle_id,
                        &local_file,
                        remote_name.as_deref(),
                    )
                    .await?;
                    print_out("litunes.media.app_docs.push", &rep, cli.json)?;
                }
                AppDocsCommand::Pull {
                    bundle_id,
                    remote_path,
                    output,
                } => {
                    let rep =
                        litunes_media::pull_app_document(udid, &bundle_id, &remote_path, &output)
                            .await?;
                    print_out("litunes.media.app_docs.pull", &rep, cli.json)?;
                }
                AppDocsCommand::Rm {
                    bundle_id,
                    remote_path,
                } => {
                    let removed =
                        litunes_media::remove_app_document(udid, &bundle_id, &remote_path).await?;
                    #[derive(Debug, Serialize)]
                    struct RmReport {
                        bundle_id: String,
                        removed_path: String,
                    }
                    print_out(
                        "litunes.media.app_docs.rm",
                        &RmReport {
                            bundle_id,
                            removed_path: removed,
                        },
                        cli.json,
                    )?;
                }
                AppDocsCommand::TrashScan => {
                    let items = litunes_media::scan_all_apps_trash(udid).await?;
                    print_out("litunes.media.app_docs.trash_scan", &items, cli.json)?;
                }
                AppDocsCommand::CleanTrash { bundle_id } => {
                    if let Some(bundle_id) = bundle_id {
                        let cleaned = litunes_media::clean_app_trash(udid, &bundle_id).await?;
                        #[derive(Debug, Serialize)]
                        struct CleanTrashReport {
                            bundle_id: String,
                            cleaned_paths: Vec<String>,
                        }
                        print_out(
                            "litunes.media.app_docs.clean_trash",
                            &CleanTrashReport {
                                bundle_id,
                                cleaned_paths: cleaned,
                            },
                            cli.json,
                        )?;
                    } else {
                        let (apps_cleaned, freed_bytes) =
                            litunes_media::clean_all_apps_trash(udid).await?;
                        #[derive(Debug, Serialize)]
                        struct CleanAllTrashReport {
                            apps_cleaned: usize,
                            freed_bytes: u64,
                        }
                        print_out(
                            "litunes.media.app_docs.clean_all_trash",
                            &CleanAllTrashReport {
                                apps_cleaned,
                                freed_bytes,
                            },
                            cli.json,
                        )?;
                    }
                }
            },
            MediaCommand::Playlist { action } => match action {
                PlaylistCommand::List => {
                    let lists = litunes_media::list_playlists(udid).await?;
                    print_out("litunes.media.playlist.list", &lists, cli.json)?;
                }
                PlaylistCommand::Create {
                    name,
                    track_pids,
                    host_name,
                } => {
                    let rep = litunes_media::create_playlist(udid, &name, &track_pids, &host_name)
                        .await?;
                    print_out("litunes.media.playlist.create", &rep, cli.json)?;
                }
                PlaylistCommand::Update {
                    pid,
                    name,
                    track_pids,
                    host_name,
                } => {
                    let rep =
                        litunes_media::update_playlist(udid, pid, &name, &track_pids, &host_name)
                            .await?;
                    print_out("litunes.media.playlist.update", &rep, cli.json)?;
                }
                PlaylistCommand::Delete { pid, host_name } => {
                    let rep = litunes_media::delete_playlist(udid, pid, &host_name).await?;
                    print_out("litunes.media.playlist.delete", &rep, cli.json)?;
                }
            },
            MediaCommand::QrImport {
                port,
                once,
                no_wait,
                files,
            } => {
                let srv = litunes_media::start_qr_import_server(files, port).await?;
                if cli.json {
                    let meta = serde_json::json!({
                        "url": srv.url,
                        "port": srv.port,
                        "file_count": srv.file_count,
                        "once": once,
                        "no_wait": no_wait,
                        "qr_lines": srv.qr_lines,
                    });
                    print_out("litunes.media.qr_import", &meta, true)?;
                    let _ = std::io::stdout().flush();
                } else {
                    println!("Camera Roll QR Import ({} file(s))", srv.file_count);
                    println!("URL: {}", srv.url);
                    if !no_wait {
                        println!(
                            "Scan with iPhone Camera ({}):\n",
                            if once {
                                "exits after first download, or Ctrl+C"
                            } else {
                                "Ctrl+C to stop"
                            }
                        );
                    }
                    for line in &srv.qr_lines {
                        println!("\x1b[30;47m{line}\x1b[0m");
                    }
                }
                if !no_wait {
                    if once {
                        tokio::select! {
                            _ = srv.wait_for_download() => {}
                            _ = tokio::signal::ctrl_c() => {}
                        }
                    } else {
                        tokio::signal::ctrl_c().await?;
                    }
                }
                srv.stop();
            }
            MediaCommand::Stats { kind } => match kind {
                CliMediaKind::Music => {
                    let st = litunes_media::music_stats(udid).await?;
                    print_out("litunes.media.stats.music", &st, cli.json)?;
                }
                CliMediaKind::Audiobook
                | CliMediaKind::Movie
                | CliMediaKind::Podcast
                | CliMediaKind::Ringtone => {
                    let (schema, listing) = match kind {
                        CliMediaKind::Audiobook => (
                            "litunes.media.stats.audiobook",
                            litunes_media::list_audiobooks(udid).await?,
                        ),
                        CliMediaKind::Movie => (
                            "litunes.media.stats.movie",
                            litunes_media::list_movies(udid).await?,
                        ),
                        CliMediaKind::Podcast => (
                            "litunes.media.stats.podcast",
                            litunes_media::list_podcasts(udid).await?,
                        ),
                        CliMediaKind::Ringtone => (
                            "litunes.media.stats.ringtone",
                            litunes_media::list_ringtones(udid).await?,
                        ),
                        _ => unreachable!(),
                    };
                    let duration_ms: u64 =
                        listing.groups.iter().map(|c| c.total_time_ms).sum();
                    let summary = serde_json::json!({
                        "category": listing.kind,
                        "items": listing.count,
                        "collections": listing.group_count,
                        "duration_ms": duration_ms,
                        "total_bytes": listing.total_bytes,
                    });
                    print_out(schema, &summary, cli.json)?;
                }
                CliMediaKind::Book => {
                    let books = litunes_media::list_books(udid).await?;
                    let epub_count = books
                        .books
                        .iter()
                        .filter(|b| b.extension.eq_ignore_ascii_case("epub"))
                        .count();
                    let pdf_count = books
                        .books
                        .iter()
                        .filter(|b| b.extension.eq_ignore_ascii_case("pdf"))
                        .count();
                    let summary = serde_json::json!({
                        "category": "book",
                        "books": books.count,
                        "authors": books.author_count,
                        "epub_count": epub_count,
                        "pdf_count": pdf_count,
                    });
                    print_out("litunes.media.stats.book", &summary, cli.json)?;
                }
                CliMediaKind::Photo => {
                    let photos = litunes_media::list_photos(udid).await?;
                    let total_bytes: u64 = photos.files.iter().map(|f| f.size).sum();
                    let summary = serde_json::json!({
                        "category": "synced_photo",
                        "assets": photos.asset_count,
                        "albums": photos.album_count,
                        "files": photos.file_count,
                        "total_bytes": total_bytes,
                    });
                    print_out("litunes.media.stats.photo", &summary, cli.json)?;
                }
                CliMediaKind::Camera => {
                    let dcim = litunes_media::list_dcim(udid).await?;
                    let mut photos = 0usize;
                    let mut videos = 0usize;
                    let mut other = 0usize;
                    for f in &dcim.files {
                        match f.extension.to_ascii_lowercase().as_str() {
                            "jpg" | "jpeg" | "heic" | "heif" | "png" | "gif" | "dng" | "webp" => {
                                photos += 1;
                            }
                            "mov" | "mp4" | "m4v" | "avi" => videos += 1,
                            _ => other += 1,
                        }
                    }
                    let summary = serde_json::json!({
                        "category": "camera_dcim",
                        "files": dcim.count,
                        "photos": photos,
                        "videos": videos,
                        "other": other,
                        "total_bytes": dcim.total_bytes,
                    });
                    print_out("litunes.media.stats.camera", &summary, cli.json)?;
                }
            },
        },
        Command::Service { action } => match action {
            ServiceCommand::Battery => {
                let bat = litunes_service::read_battery(udid).await?;
                print_out("litunes.service.battery", &bat, cli.json)?;
            }
            ServiceCommand::Storage => {
                let st = litunes_service::read_detailed_storage(udid).await?;
                print_out("litunes.service.storage", &st, cli.json)?;
            }
            ServiceCommand::FullInfo => {
                let info = litunes_service::read_full_lockdown_info(udid).await?;
                print_out("litunes.service.full_info", &info, cli.json)?;
            }
            ServiceCommand::Date => {
                let dt = litunes_service::read_device_date(udid).await?;
                print_out("litunes.service.date", &dt, cli.json)?;
            }
            ServiceCommand::SpringboardPreview { mode, output } => {
                let m = match mode {
                    CliPreviewMode::Homescreen => litunes_service::PreviewMode::Homescreen,
                    CliPreviewMode::Lockscreen => litunes_service::PreviewMode::Lockscreen,
                    CliPreviewMode::Auto => litunes_service::PreviewMode::Auto,
                };
                let rep = litunes_service::preview_wallpaper(udid, m, &output).await?;
                print_out("litunes.service.springboard.preview", &rep, cli.json)?;
            }
            ServiceCommand::SpringboardIcon { bundle_id, output } => {
                let rep = litunes_service::export_app_icon(udid, &bundle_id, &output).await?;
                print_out("litunes.service.springboard.icon", &rep, cli.json)?;
            }
            ServiceCommand::SpringboardLayout => {
                let layout = litunes_service::read_icon_layout(udid).await?;
                print_out("litunes.service.springboard.layout", &layout, cli.json)?;
            }
            ServiceCommand::Crashlogs { output_dir } => {
                let rep = litunes_service::crashlogs(udid, output_dir.as_deref()).await?;
                print_out("litunes.service.crashlogs", &rep, cli.json)?;
            }
            ServiceCommand::Syslog { lines, filter } => {
                let snap = litunes_service::capture_syslog(udid, lines, filter.as_deref()).await?;
                print_out("litunes.service.syslog", &snap, cli.json)?;
            }
            ServiceCommand::Speedtest { mb } => {
                let rep = litunes_service::afc_speedtest(udid, mb).await?;
                print_out("litunes.service.speedtest", &rep, cli.json)?;
            }
            ServiceCommand::Power { action, yes } => {
                anyhow::ensure!(yes, "pass --yes to confirm power action");
                let act = match action {
                    CliPowerAction::Restart => litunes_service::PowerAction::Restart,
                    CliPowerAction::Shutdown => litunes_service::PowerAction::Shutdown,
                    CliPowerAction::Sleep => litunes_service::PowerAction::Sleep,
                    CliPowerAction::EnterRecovery => litunes_service::PowerAction::EnterRecovery,
                };
                let rep = litunes_service::power_action(udid, act).await?;
                print_out("litunes.service.power", &rep, cli.json)?;
            }
            ServiceCommand::FirmwareList { product, signed } => {
                let cat = litunes_service::list_ipsw_firmwares(&product, signed).await?;
                print_out("litunes.service.firmware_list", &cat, cli.json)?;
            }
            ServiceCommand::BackupInfo { dir } => {
                let info = litunes_service::inspect_backup_dir(&dir);
                print_out("litunes.service.backup_info", &info, cli.json)?;
            }
            ServiceCommand::PairCheck => {
                let rep = litunes_service::pair_check(udid).await?;
                print_out("litunes.service.pair_check", &rep, cli.json)?;
            }
            ServiceCommand::Cable => {
                let rep = litunes_service::read_cable_info(udid).await?;
                print_out("litunes.service.cable", &rep, cli.json)?;
            }
            ServiceCommand::Gallery => {
                let rep = litunes_service::read_gallery_summary(udid).await?;
                print_out("litunes.service.gallery", &rep, cli.json)?;
            }
            ServiceCommand::Lockwatch { once, output } => {
                let events =
                    litunes_service::lockwatch(udid, once, output.as_deref(), cli.json).await?;
                if !cli.json {
                    print_out("litunes.service.lockwatch", &events, false)?;
                }
            }
            ServiceCommand::TestAll => {
                let rep = litunes_service::run_test_all(udid).await;
                print_out("litunes.service.test_all", &rep, cli.json)?;
            }
            ServiceCommand::Backup { dir, full, only } => {
                let cats = match only.as_deref() {
                    Some(spec) => Some(litunes_service::parse_backup_categories(spec)?),
                    None => None,
                };
                let rep = litunes_service::run_backup_streaming_filtered(
                    udid,
                    &dir,
                    full,
                    cats.as_deref(),
                    |line| {
                        eprintln!("{line}");
                    },
                )
                .await?;
                print_out("litunes.service.backup", &rep, cli.json)?;
            }
            ServiceCommand::BackupExtract {
                backup_dir,
                output_dir,
                category,
                file,
                domain,
                relative,
                workers,
                password_stdin,
            } => {
                let password = resolve_secret(
                    password_stdin,
                    "LITUNES_BACKUP_PASSWORD",
                    "Backup password: ",
                    false,
                )?;
                let rep = if file.is_some() || domain.is_some() {
                    litunes_service::extract_backup_filtered(
                        &backup_dir,
                        &output_dir,
                        password.as_deref(),
                        file.as_deref(),
                        domain.as_deref(),
                        relative,
                        workers,
                    )
                    .await?
                } else {
                    litunes_service::extract_backup(
                        &backup_dir,
                        &output_dir,
                        category.as_deref(),
                        password.as_deref(),
                    )
                    .await?
                };
                print_out("litunes.service.backup_extract", &rep, cli.json)?;
            }
            ServiceCommand::BackupExport {
                kind,
                extracted_dir,
                output_dir,
            } => {
                let rep =
                    litunes_service::export_backup_data(&kind, &extracted_dir, &output_dir).await?;
                print_out("litunes.service.backup_export", &rep, cli.json)?;
            }
            ServiceCommand::BackupDiff {
                older_dir,
                newer_dir,
                max_entries,
                password_stdin,
            } => {
                let password = resolve_secret(
                    password_stdin,
                    "LITUNES_BACKUP_PASSWORD",
                    "Backup password: ",
                    false,
                )?;
                let rep = litunes_service::diff_backup_snapshots(
                    &older_dir,
                    &newer_dir,
                    password.as_deref(),
                    max_entries,
                )
                .await?;
                print_out("litunes.service.backup_diff", &rep, cli.json)?;
            }
            ServiceCommand::BackupSearch {
                export_dir,
                query,
                limit,
            } => {
                let rep = litunes_service::search_backup_export(&export_dir, &query, limit).await?;
                print_out("litunes.service.backup_search", &rep, cli.json)?;
            }
            ServiceCommand::BackupPeople { export_dir } => {
                let rep = litunes_service::list_backup_people(&export_dir).await?;
                print_out("litunes.service.backup_people", &rep, cli.json)?;
            }
            ServiceCommand::BackupPerson {
                export_dir,
                person,
                output_dir,
            } => {
                let rep =
                    litunes_service::export_backup_person(&export_dir, &person, &output_dir).await?;
                print_out("litunes.service.backup_person", &rep, cli.json)?;
            }
            ServiceCommand::BackupSnapshot {
                source,
                history_dir,
                label,
            } => {
                let rep = litunes_service::create_backup_snapshot(
                    &source,
                    &history_dir,
                    label.as_deref(),
                )?;
                print_out("litunes.service.backup_snapshot", &rep, cli.json)?;
            }
            ServiceCommand::BackupSchedule {
                backup_dir,
                history_dir,
                on_calendar,
                only,
                write,
            } => {
                let rep = litunes_service::generate_backup_systemd_units(
                    &backup_dir,
                    history_dir.as_deref(),
                    &on_calendar,
                    only.as_deref(),
                    write,
                )?;
                print_out("litunes.service.backup_schedule", &rep, cli.json)?;
            }
            ServiceCommand::BackupFiles {
                backup_dir,
                domain,
                path,
                largest,
                limit,
                password_stdin,
            } => {
                let password = resolve_secret(
                    password_stdin,
                    "LITUNES_BACKUP_PASSWORD",
                    "Backup password: ",
                    false,
                )?;
                let rep = litunes_service::search_backup_manifest_files(
                    &backup_dir,
                    password.as_deref(),
                    domain.as_deref(),
                    path.as_deref(),
                    largest,
                    limit,
                )
                .await?;
                print_out("litunes.service.backup_files", &rep, cli.json)?;
            }
            ServiceCommand::BackupReplace {
                backup_dir,
                target,
                new_file,
                password_stdin,
                yes,
            } => {
                anyhow::ensure!(yes, "pass --yes to confirm replacing a file inside the backup");
                let password = resolve_secret(
                    password_stdin,
                    "LITUNES_BACKUP_PASSWORD",
                    "Backup password: ",
                    false,
                )?;
                let rep = litunes_service::replace_backup_manifest_file(
                    &backup_dir,
                    password.as_deref(),
                    &target,
                    &new_file,
                    yes,
                )
                .await?;
                print_out("litunes.service.backup_replace", &rep, cli.json)?;
            }
            ServiceCommand::BackupDelete {
                backup_dir,
                target,
                password_stdin,
                yes,
            } => {
                anyhow::ensure!(yes, "pass --yes to confirm deleting a file from the backup");
                let password = resolve_secret(
                    password_stdin,
                    "LITUNES_BACKUP_PASSWORD",
                    "Backup password: ",
                    false,
                )?;
                let rep = litunes_service::delete_backup_manifest_file(
                    &backup_dir,
                    password.as_deref(),
                    &target,
                    yes,
                )
                .await?;
                print_out("litunes.service.backup_delete", &rep, cli.json)?;
            }
            ServiceCommand::BackupVerify {
                backup_dir,
                no_sha1,
                max_issues,
                password_stdin,
            } => {
                let password = resolve_secret(
                    password_stdin,
                    "LITUNES_BACKUP_PASSWORD",
                    "Backup password: ",
                    false,
                )?;
                let rep = litunes_service::verify_backup_dir(
                    &backup_dir,
                    password.as_deref(),
                    !no_sha1,
                    max_issues,
                )
                .await?;
                print_out("litunes.service.backup_verify", &rep, cli.json)?;
            }
            ServiceCommand::BackupRestore {
                backup_dir,
                password_stdin,
                yes,
            } => {
                anyhow::ensure!(yes, "pass --yes to confirm restoring backup to device");
                let password = resolve_secret(
                    password_stdin,
                    "LITUNES_BACKUP_PASSWORD",
                    "Backup password: ",
                    false,
                )?;
                let rep = litunes_service::run_backup_restore_streaming(
                    udid,
                    &backup_dir,
                    password.as_deref(),
                    true,
                    true,
                    |line| {
                        eprintln!("{line}");
                    },
                )
                .await?;
                print_out("litunes.service.backup_restore", &rep, cli.json)?;
            }
            ServiceCommand::Erase { yes } => {
                anyhow::ensure!(yes, "pass --yes to confirm factory reset (erase all data)");
                let rep = litunes_service::erase_device_factory_reset(udid, yes).await?;
                print_out("litunes.service.erase", &rep, cli.json)?;
            }
            ServiceCommand::FirmwareStatus => {
                let rep = litunes_service::firmware_status().await?;
                print_out("litunes.service.firmware_status", &rep, cli.json)?;
            }
            ServiceCommand::FirmwareDownload {
                version,
                output_dir,
            } => {
                let rep = litunes_service::firmware_download(&version, &output_dir).await?;
                print_out("litunes.service.firmware_download", &rep, cli.json)?;
            }
            ServiceCommand::FirmwareApply {
                ipsw,
                restore,
                all,
                yes,
            } => {
                anyhow::ensure!(yes, "pass --yes to confirm firmware update/restore");
                if all {
                    let rep = litunes_service::firmware_apply_multi(&ipsw, restore, yes).await?;
                    print_out("litunes.service.firmware_apply_multi", &rep, cli.json)?;
                } else {
                    let rep = litunes_service::firmware_apply(&ipsw, restore).await?;
                    print_out("litunes.service.firmware_apply", &rep, cli.json)?;
                }
            }
            ServiceCommand::Profiles => {
                let rep = litunes_service::list_profiles(udid).await?;
                print_out("litunes.service.profiles", &rep, cli.json)?;
            }
            ServiceCommand::Screenshot { output } => {
                let rep = litunes_service::dev_screenshot(udid, &output).await?;
                print_out("litunes.service.screenshot", &rep, cli.json)?;
            }
            ServiceCommand::SetLocation { lat, lon } => {
                let rep = litunes_service::dev_set_location(udid, lat, lon).await?;
                print_out("litunes.service.set_location", &rep, cli.json)?;
            }
            ServiceCommand::Pair => {
                let rep = litunes_service::pair_device(udid, false, true).await?;
                print_out("litunes.service.pair", &rep, cli.json)?;
            }
            ServiceCommand::Unpair { yes } => {
                let rep = litunes_service::pair_device(udid, true, yes).await?;
                print_out("litunes.service.unpair", &rep, cli.json)?;
            }
            ServiceCommand::PairingExport { output, remote } => {
                let rep = litunes_service::export_pairing_file(udid, &output, remote).await?;
                print_out("litunes.service.pairing_export", &rep, cli.json)?;
            }
            ServiceCommand::PairingApps => {
                let rep = litunes_service::list_pairing_target_apps(udid).await?;
                print_out("litunes.service.pairing_apps", &rep, cli.json)?;
            }
            ServiceCommand::PairingPush {
                bundle_id,
                path,
                remote,
            } => {
                let rep = litunes_service::push_pairing_file_to_app(
                    udid,
                    &bundle_id,
                    path.as_deref(),
                    remote,
                )
                .await?;
                print_out("litunes.service.pairing_push", &rep, cli.json)?;
            }
            ServiceCommand::BackupEncryption {
                state,
                password_stdin,
                backup_dir,
                yes,
            } => {
                let enable = match state.to_ascii_lowercase().as_str() {
                    "on" | "enable" | "true" | "1" => true,
                    "off" | "disable" | "false" | "0" => false,
                    _ => {
                        anyhow::bail!("Invalid encryption state '{state}': expected 'on' or 'off'")
                    }
                };
                let password = resolve_secret(
                    password_stdin,
                    "LITUNES_BACKUP_PASSWORD",
                    "Backup encryption password: ",
                    true,
                )?
                .unwrap_or_default();
                let rep = litunes_service::backup_encryption(
                    udid,
                    enable,
                    &password,
                    backup_dir.as_deref(),
                    yes,
                )
                .await?;
                print_out("litunes.service.backup_encryption", &rep, cli.json)?;
            }
            ServiceCommand::UdevRule => {
                let rep = litunes_service::udev_rule();
                print_out("litunes.service.udev_rule", &rep, cli.json)?;
            }
            ServiceCommand::Network => {
                let devs = litunes_service::discover_network_devices().await?;
                print_out("litunes.service.network", &devs, cli.json)?;
            }
            ServiceCommand::Airplay { name, port, player } => {
                let player = litunes_service::AirPlayPlayer::parse(&player)?;
                litunes_service::run_airplay_until_ctrl_c(litunes_service::AirPlayConfig {
                    name,
                    port,
                    player,
                })
                .await?;
            }
            ServiceCommand::JailbreakCheck => {
                let rep = litunes_service::check_jailbreak(udid).await?;
                print_out("litunes.service.jailbreak_check", &rep, cli.json)?;
            }
            ServiceCommand::RevealDevmode => {
                let rep = litunes_service::reveal_developer_mode_menu(udid).await?;
                print_out("litunes.service.reveal_devmode", &rep, cli.json)?;
            }
            ServiceCommand::WifiSync { enable } => match enable {
                Some(val) => {
                    let rep = litunes_service::set_wifi_connections(udid, val).await?;
                    print_out("litunes.service.wifi_sync", &rep, cli.json)?;
                }
                None => {
                    let enabled = litunes_service::get_wifi_connections(udid).await?;
                    #[derive(Debug, Serialize)]
                    struct WifiSyncStatus {
                        enabled: bool,
                    }
                    print_out(
                        "litunes.service.wifi_sync",
                        &WifiSyncStatus { enabled },
                        cli.json,
                    )?;
                }
            },
        },
        Command::Apps { action } => match action {
            AppsCommand::List { filter } => {
                let apps = litunes_apps::list_installed_apps(udid, filter.into()).await?;
                print_out("litunes.apps.list", &apps, cli.json)?;
            }
            AppsCommand::Install { ipa_path, upgrade } => {
                let rep = litunes_apps::install_ipa(udid, &ipa_path, upgrade).await?;
                print_out("litunes.apps.install", &rep, cli.json)?;
            }
            AppsCommand::Uninstall { bundle_id, yes } => {
                anyhow::ensure!(yes, "pass --yes to confirm uninstalling '{bundle_id}'");
                let rep = litunes_apps::uninstall_app(udid, &bundle_id).await?;
                print_out("litunes.apps.uninstall", &rep, cli.json)?;
            }
            AppsCommand::StoreSearch {
                term,
                country,
                limit,
            } => {
                let rep = litunes_apps::store_search(&term, &country, limit).await?;
                print_out("litunes.apps.store_search", &rep, cli.json)?;
            }
            AppsCommand::StoreAuthInfo => {
                let rep = litunes_apps::store_auth_info().await?;
                print_out("litunes.apps.store_auth", &rep, cli.json)?;
            }
            AppsCommand::StoreAuthLogin {
                email,
                password_stdin,
                auth_code,
            } => {
                let password = resolve_secret(
                    password_stdin,
                    "LITUNES_STORE_PASSWORD",
                    "App Store password: ",
                    false,
                )?;
                let rep = litunes_apps::store_auth_login(
                    email.as_deref(),
                    password.as_deref(),
                    auth_code.as_deref(),
                )
                .await?;
                print_out("litunes.apps.store_auth_login", &rep, cli.json)?;
            }
            AppsCommand::StoreAuthRevoke => {
                let rep = litunes_apps::store_auth_revoke().await?;
                print_out("litunes.apps.store_auth_revoke", &rep, cli.json)?;
            }
            AppsCommand::StoreDownload {
                bundle_id,
                output,
                purchase,
                install,
            } => {
                let rep =
                    litunes_apps::store_download(&bundle_id, &output, purchase, install, udid)
                        .await?;
                print_out("litunes.apps.store_download", &rep, cli.json)?;
            }
            AppsCommand::StorePurchases { limit, page } => {
                let rep = litunes_apps::store_list_purchases(limit, page).await?;
                print_out("litunes.apps.store_purchases", &rep, cli.json)?;
            }
        },
        Command::Icloud { action } => match action {
            IcloudCommand::Status => {
                let st = litunes_icloud::status();
                print_out("litunes.icloud.status", &st, cli.json)?;
            }
            IcloudCommand::Login {
                apple_id,
                save,
                no_save,
            } => {
                let save_opt = if save {
                    Some(true)
                } else if no_save {
                    Some(false)
                } else {
                    None
                };
                let st = litunes_icloud::login_interactive(apple_id.as_deref(), save_opt).await?;
                print_out("litunes.icloud.login", &st, cli.json)?;
            }
            IcloudCommand::Logout => {
                let rep = litunes_icloud::run_subcommand(None, "logout", &[]).await?;
                print_icloud_out("litunes.icloud.logout", &rep, cli.json)?;
            }
            IcloudCommand::Storage { apple_id } => {
                let st = litunes_icloud::storage_info(apple_id.as_deref()).await?;
                print_out("litunes.icloud.storage", &st, cli.json)?;
            }
            IcloudCommand::Devices { apple_id } => {
                let rep = litunes_icloud::run_subcommand(
                    apple_id.as_deref(),
                    "devices",
                    &["--json".to_string()],
                )
                .await?;
                print_icloud_out("litunes.icloud.devices", &rep, cli.json)?;
            }
            IcloudCommand::DriveLs { apple_id, path } => {
                let mut args = vec![path];
                if cli.json {
                    args.push("--json".to_string());
                }
                let rep =
                    litunes_icloud::run_subcommand(apple_id.as_deref(), "drive-ls", &args).await?;
                print_icloud_out("litunes.icloud.drive_ls", &rep, cli.json)?;
            }
            IcloudCommand::DrivePull {
                apple_id,
                remote_path,
                output,
            } => {
                let rep = litunes_icloud::run_subcommand(
                    apple_id.as_deref(),
                    "drive-pull",
                    &[remote_path, output.display().to_string()],
                )
                .await?;
                print_icloud_out("litunes.icloud.drive_pull", &rep, cli.json)?;
            }
            IcloudCommand::DrivePush {
                apple_id,
                local_file,
                remote_dir,
            } => {
                let rep = litunes_icloud::run_subcommand(
                    apple_id.as_deref(),
                    "drive-push",
                    &["--dir".into(), remote_dir, local_file.display().to_string()],
                )
                .await?;
                print_icloud_out("litunes.icloud.drive_push", &rep, cli.json)?;
            }
            IcloudCommand::Photos { apple_id, limit } => {
                let mut args = vec!["-n".to_string(), limit.to_string()];
                if cli.json {
                    args.push("--json".to_string());
                }
                let rep =
                    litunes_icloud::run_subcommand(apple_id.as_deref(), "photos", &args).await?;
                print_icloud_out("litunes.icloud.photos", &rep, cli.json)?;
            }
            IcloudCommand::PhotosPull {
                apple_id,
                output_dir,
                limit,
            } => {
                let rep = litunes_icloud::run_subcommand(
                    apple_id.as_deref(),
                    "photos-pull",
                    &[
                        output_dir.display().to_string(),
                        "-n".to_string(),
                        limit.to_string(),
                    ],
                )
                .await?;
                print_icloud_out("litunes.icloud.photos_pull", &rep, cli.json)?;
            }
            IcloudCommand::Contacts { apple_id, vcf } => {
                let mut args = Vec::new();
                if let Some(p) = vcf {
                    args.push("--vcf".to_string());
                    args.push(p.display().to_string());
                }
                if cli.json {
                    args.push("--json".to_string());
                }
                let rep =
                    litunes_icloud::run_subcommand(apple_id.as_deref(), "contacts", &args).await?;
                print_icloud_out("litunes.icloud.contacts", &rep, cli.json)?;
            }
            IcloudCommand::Calendar { apple_id, days } => {
                let mut args = vec!["--days".to_string(), days.to_string()];
                if cli.json {
                    args.push("--json".to_string());
                }
                let rep =
                    litunes_icloud::run_subcommand(apple_id.as_deref(), "calendar", &args).await?;
                print_icloud_out("litunes.icloud.calendar", &rep, cli.json)?;
            }
            IcloudCommand::Reminders { apple_id } => {
                let mut args = Vec::new();
                if cli.json {
                    args.push("--json".to_string());
                }
                let rep =
                    litunes_icloud::run_subcommand(apple_id.as_deref(), "reminders", &args).await?;
                print_icloud_out("litunes.icloud.reminders", &rep, cli.json)?;
            }
            IcloudCommand::ReverseGeocode { lat, lon } => {
                let addr = litunes_icloud::reverse_geocode(lat, lon).await?;
                print_out("litunes.icloud.reverse_geocode", &addr, cli.json)?;
            }
            IcloudCommand::Map {
                lat,
                lon,
                zoom,
                output,
            } => {
                let res = litunes_icloud::build_iphone_map(lat, lon, zoom, &output).await?;
                print_out("litunes.icloud.map", &res, cli.json)?;
            }
            IcloudCommand::Fetch {
                apple_id,
                force,
                map_output,
                zoom,
                cache_json,
            } => {
                let rep = litunes_icloud::fetch_icloud(
                    apple_id.as_deref(),
                    force,
                    map_output.as_deref(),
                    zoom,
                    cache_json.as_deref(),
                )
                .await?;
                print_out("litunes.icloud.fetch", &rep, cli.json)?;
            }
            IcloudCommand::PlaySound {
                apple_id,
                index,
                yes,
            } => {
                let rep =
                    litunes_icloud::play_findmy_sound(apple_id.as_deref(), index, yes).await?;
                print_out("litunes.icloud.play_sound", &rep, cli.json)?;
            }
            IcloudCommand::Run {
                apple_id,
                subcommand,
                args,
            } => {
                let rep =
                    litunes_icloud::run_subcommand(apple_id.as_deref(), &subcommand, &args).await?;
                print_icloud_out("litunes.icloud.run", &rep, cli.json)?;
            }
        },
        Command::Doctor => {
            let rep = run_doctor().await;
            print_out("litunes.doctor", &rep, cli.json)?;
        }
        Command::Logs { path, list, tail } => {
            let dir = litunes_core::report::logs_dir();
            if path {
                print_out(
                    "litunes.logs.path",
                    &serde_json::json!({ "logs_dir": dir.display().to_string() }),
                    cli.json,
                )?;
            } else if let Some(n) = tail {
                let files = litunes_core::report::list_log_files();
                if let Some(newest) = files.first() {
                    let content = litunes_core::report::read_log_tail(
                        std::path::Path::new(&newest.path),
                        n,
                    )?;
                    if cli.json {
                        print_out(
                            "litunes.logs.tail",
                            &serde_json::json!({
                                "file": newest.path,
                                "lines": content.lines().collect::<Vec<_>>(),
                            }),
                            true,
                        )?;
                    } else {
                        println!("=== {} (last {n} lines) ===\n{content}", newest.path);
                    }
                } else {
                    print_out(
                        "litunes.logs.tail",
                        &serde_json::json!({
                            "logs_dir": dir.display().to_string(),
                            "message": "No persistent log files found yet (run litunes-tui to record a session log).",
                        }),
                        cli.json,
                    )?;
                }
            } else {
                let _ = list;
                let files = litunes_core::report::list_log_files();
                print_out(
                    "litunes.logs.list",
                    &serde_json::json!({
                        "logs_dir": dir.display().to_string(),
                        "count": files.len(),
                        "files": files,
                    }),
                    cli.json,
                )?;
            }
        }
        Command::Report {
            note,
            logs,
            out,
            stdout,
        } => {
            let doc = run_doctor().await;
            let doc_json = serde_json::to_string_pretty(&doc)?;
            let mut bundle = String::new();
            bundle.push_str("# LiTunes Diagnostic Report (redacted)\n\n");
            bundle.push_str(&format!(
                "version: {}\n",
                env!("CARGO_PKG_VERSION")
            ));
            if let Some(n) = note
                && !n.trim().is_empty()
            {
                bundle.push_str(&format!("\n## User Note\n{}\n", n.trim()));
            }
            bundle.push_str("\n## Doctor\n```json\n");
            bundle.push_str(&doc_json);
            bundle.push_str("\n```\n");

            let files = litunes_core::report::list_log_files();
            let mut included = 0usize;
            for f in files.iter().take(logs) {
                if let Ok(tail) =
                    litunes_core::report::read_log_tail(std::path::Path::new(&f.path), 150)
                {
                    bundle.push_str(&format!("\n## Log: {}\n```\n", f.name));
                    bundle.push_str(&tail);
                    bundle.push_str("\n```\n");
                    included += 1;
                }
            }
            if included == 0 {
                bundle.push_str("\n## Logs\n(no persistent session logs found yet)\n");
            }

            let redacted = litunes_core::report::redact_text(&bundle);
            if stdout {
                if cli.json {
                    print_out(
                        "litunes.report",
                        &serde_json::json!({
                            "logs_included": included,
                            "report": redacted,
                        }),
                        true,
                    )?;
                } else {
                    print!("{redacted}");
                }
            } else {
                let saved = litunes_core::report::save_report(&redacted, out.as_deref())?;
                print_out(
                    "litunes.report",
                    &serde_json::json!({
                        "saved_path": saved.display().to_string(),
                        "logs_included": included,
                        "redacted": true,
                    }),
                    cli.json,
                )?;
            }
        }
        Command::Completions { shell } => {
            let mut cmd = Cli::command();
            let mut buf = Vec::new();
            clap_complete::generate(shell, &mut cmd, "litunes", &mut buf);
            if let Err(e) = std::io::stdout().write_all(&buf)
                && e.kind() != std::io::ErrorKind::BrokenPipe
            {
                return Err(e.into());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Cli {
        Cli::try_parse_from(args).expect("arguments must parse without a clap panic")
    }

    #[test]
    fn backup_export_accepts_kind_as_option() {
        // Regression for D1: `kind` used to be an optional positional placed
        // before two required positionals, which made clap panic on every
        // invocation (including `--help`).
        let cli = parse(&[
            "litunes",
            "service",
            "backup-export",
            "/tmp/extracted",
            "/tmp/out",
            "--kind",
            "contacts",
        ]);
        match cli.command {
            Command::Service {
                action:
                    ServiceCommand::BackupExport {
                        extracted_dir,
                        output_dir,
                        kind,
                    },
            } => {
                assert_eq!(kind, "contacts");
                assert_eq!(extracted_dir, std::path::PathBuf::from("/tmp/extracted"));
                assert_eq!(output_dir, std::path::PathBuf::from("/tmp/out"));
            }
            _ => panic!("expected service backup-export"),
        }
    }

    #[test]
    fn backup_export_kind_defaults_to_all() {
        let cli = parse(&[
            "litunes",
            "service",
            "backup-export",
            "/tmp/extracted",
            "/tmp/out",
        ]);
        match cli.command {
            Command::Service {
                action: ServiceCommand::BackupExport { kind, .. },
            } => assert_eq!(kind, "all"),
            _ => panic!("expected service backup-export"),
        }
    }

    #[test]
    fn backup_export_short_kind_flag_works() {
        let cli = parse(&[
            "litunes",
            "service",
            "backup-export",
            "/tmp/extracted",
            "/tmp/out",
            "-k",
            "calls",
        ]);
        match cli.command {
            Command::Service {
                action: ServiceCommand::BackupExport { kind, .. },
            } => assert_eq!(kind, "calls"),
            _ => panic!("expected service backup-export"),
        }
    }

    #[test]
    fn qr_import_parses_once_and_no_wait_flags() {
        let cli = parse(&[
            "litunes",
            "--json",
            "media",
            "qr-import",
            "--once",
            "--no-wait",
            "--port",
            "0",
            "/tmp/a.jpg",
        ]);
        assert!(cli.json);
        match cli.command {
            Command::Media {
                action:
                    MediaCommand::QrImport {
                        port,
                        once,
                        no_wait,
                        files,
                    },
            } => {
                assert_eq!(port, 0);
                assert!(once);
                assert!(no_wait);
                assert_eq!(files, vec![std::path::PathBuf::from("/tmp/a.jpg")]);
            }
            _ => panic!("expected media qr-import"),
        }
    }

    #[test]
    fn format_human_value_renders_clean_text_without_rust_debug() {
        let val = serde_json::json!({
            "name": "iPhone",
            "battery": 85,
            "missing": null,
            "tags": ["a", "b"],
        });
        let rendered = format_human_value(&val, 0);
        assert!(rendered.contains("name: iPhone"));
        assert!(rendered.contains("battery: 85"));
        assert!(rendered.contains("missing: —"));
        assert!(rendered.contains("tags: a, b"));
        assert!(!rendered.contains("Some("));
    }

    #[test]
    fn classify_error_code_maps_common_failures() {
        assert_eq!(
            classify_error_code(&anyhow::anyhow!("no iOS device connected via usbmuxd")),
            "device_not_found"
        );
        assert_eq!(
            classify_error_code(&anyhow::anyhow!("device is locked (passcode required)")),
            "device_locked"
        );
        assert_eq!(
            classify_error_code(&anyhow::anyhow!("refusing destructive action without --yes")),
            "confirmation_required"
        );
    }

    #[test]
    fn password_commands_reject_cli_password_and_accept_password_stdin() {
        let enc = parse(&[
            "litunes",
            "service",
            "backup-encryption",
            "on",
            "--password-stdin",
            "--yes",
        ]);
        assert!(matches!(
            enc.command,
            Command::Service {
                action: ServiceCommand::BackupEncryption {
                    password_stdin: true,
                    yes: true,
                    ..
                }
            }
        ));
        assert!(
            Cli::try_parse_from([
                "litunes",
                "service",
                "backup-encryption",
                "on",
                "secret",
                "--yes",
            ])
            .is_err()
        );
        assert!(
            Cli::try_parse_from([
                "litunes",
                "service",
                "backup-extract",
                "/tmp/bkp",
                "/tmp/out",
                "-p",
                "secret",
            ])
            .is_err()
        );
        assert!(
            Cli::try_parse_from([
                "litunes",
                "apps",
                "store-auth-login",
                "-p",
                "secret",
            ])
            .is_err()
        );
    }

    #[test]
    fn doctor_and_media_stats_parse_cleanly() {
        let doc = parse(&["litunes", "doctor", "--json"]);
        assert!(doc.json);
        assert!(matches!(doc.command, Command::Doctor));

        let st = parse(&["litunes", "media", "stats", "music", "--json"]);
        assert!(st.json);
        assert!(matches!(
            st.command,
            Command::Media {
                action: MediaCommand::Stats {
                    kind: CliMediaKind::Music
                }
            }
        ));
    }
}
