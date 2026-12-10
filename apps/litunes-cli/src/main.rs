//! Unified LiTunes CLI with `--json` output on every command for TUI/GUI frontends.

use anyhow::Result;
use clap::{Parser, Subcommand, ValueEnum};
use litunes_apps::AppFilter;
use litunes_core::{JsonEnvelope, list_devices, navigation_tree, read_device_summary};
use serde::Serialize;

#[derive(Parser)]
#[command(name = "litunes", version, about = "LiTunes Rust Engine & JSON API")]
struct Cli {
    /// Target device UDID (defaults to first connected iPhone).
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
    /// 1. Media module.
    Media {
        #[command(subcommand)]
        action: MediaCommand,
    },
    /// 2. Service, diagnostics, backup & firmware module.
    Service {
        #[command(subcommand)]
        action: ServiceCommand,
    },
    /// 3. IPA / Apps & App Store module.
    Apps {
        #[command(subcommand)]
        action: AppsCommand,
    },
    /// 4. iCloud module.
    Icloud {
        #[command(subcommand)]
        action: IcloudCommand,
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
    /// List media items of the selected category on the iPhone.
    List {
        #[arg(value_enum)]
        kind: CliMediaKind,
    },
    /// Download any AFC media file to local disk.
    Pull {
        remote_path: String,
        #[arg(short, long)]
        output: std::path::PathBuf,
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
        #[arg(long, default_value = "litunes")]
        host_name: String,
    },
    /// Remove items by PID (Music/Audiobook/Movie/Podcast/Ringtone), UUID (Book/Photo), or gphoto2 range (Camera).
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
    /// Mount all playable & browsable iPhone media (Music, Audiobooks, Podcasts, Movies, Ringtones, Books, Camera, SyncedPhotos, VoiceMemos) via ifuse, or export with embedded cover art.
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
        /// Local image/video files to share.
        #[arg(required = true)]
        files: Vec<std::path::PathBuf>,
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
    /// Run incremental or full idevicebackup2 backup.
    Backup {
        dir: std::path::PathBuf,
        #[arg(long)]
        full: bool,
    },
    /// Extract files/databases from a local backup (supports encrypted backups).
    BackupExtract {
        backup_dir: std::path::PathBuf,
        output_dir: std::path::PathBuf,
        #[arg(short, long)]
        category: Option<String>,
        #[arg(short, long)]
        password: Option<String>,
    },
    /// Export contacts/messages/calls/notes from an extracted backup.
    BackupExport {
        #[arg(default_value = "all")]
        kind: String,
        extracted_dir: std::path::PathBuf,
        output_dir: std::path::PathBuf,
    },
    /// Detect Normal / Recovery / DFU mode + marketing device name.
    FirmwareStatus,
    /// Download IPSW firmware with resume + SHA-1 verification.
    FirmwareDownload {
        version: String,
        output_dir: std::path::PathBuf,
    },
    /// Update or clean-restore iOS from an IPSW (requires --yes).
    FirmwareApply {
        ipsw: std::path::PathBuf,
        #[arg(long)]
        restore: bool,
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
    /// Pair this host with the connected iPhone via Lockdown.
    Pair,
    /// Unpair this host from the connected iPhone (requires --yes).
    Unpair {
        #[arg(long)]
        yes: bool,
    },
    /// Enable or disable encrypted iOS backups (requires --yes).
    BackupEncryption {
        /// "on" or "off"
        state: String,
        /// Encryption password (or existing password when disabling).
        password: String,
        #[arg(long)]
        backup_dir: Option<std::path::PathBuf>,
        #[arg(long)]
        yes: bool,
    },
    /// Print Linux udev rules for non-root Apple Normal/Recovery/DFU access.
    UdevRule,
    /// Discover Wi-Fi (Network) paired Apple devices.
    Network,
    /// Start AirPlay Screen Mirroring receiver (pipes video to mpv or ffplay).
    Airplay {
        /// Advertised AirPlay receiver name.
        #[arg(long, default_value = "LiTunes-AirPlay")]
        name: String,
        /// TCP port to listen on.
        #[arg(long, default_value_t = 7000)]
        port: u16,
        /// Video player binary (`mpv` or `ffplay`).
        #[arg(long, default_value = "mpv")]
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
    /// Install or upgrade a local .ipa file on the iPhone.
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
    /// Check ipatool App Store authentication info.
    StoreAuthInfo,
    /// Authenticate with Apple App Store via ipatool.
    StoreAuthLogin {
        #[arg(short, long)]
        email: Option<String>,
        #[arg(short, long)]
        password: Option<String>,
        #[arg(long)]
        auth_code: Option<String>,
    },
    /// Revoke saved App Store credentials via ipatool.
    StoreAuthRevoke,
    /// Download an .ipa from the App Store via ipatool (optionally installing it immediately).
    StoreDownload {
        bundle_id: String,
        #[arg(short, long)]
        output: std::path::PathBuf,
        #[arg(long)]
        purchase: bool,
        #[arg(long)]
        install: bool,
    },
    /// List already-owned / purchased App Store apps via ipatool.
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
    /// Run an iCloud action (storage, devices, drive-ls, photos, contacts, calendar, reminders, ...).
    Run {
        #[arg(long)]
        apple_id: Option<String>,
        subcommand: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

fn print_out<T: Serialize + std::fmt::Debug>(schema: &'static str, data: &T, json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(&JsonEnvelope::ok(schema, data))?);
    } else {
        println!("{data:#?}");
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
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
            MediaCommand::Categories => {
                let cats = litunes_media::supported_categories();
                print_out("litunes.media.categories", &cats, cli.json)?;
            }
            MediaCommand::List { kind } => match kind {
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
                    let data = litunes_media::list_dcim(udid).await?;
                    print_out("litunes.media.camera", &data, cli.json)?;
                }
            },
            MediaCommand::Pull {
                remote_path,
                output,
            } => {
                let bytes = litunes_media::pull_afc_file(udid, &remote_path, &output).await?;
                #[derive(Debug, Serialize)]
                struct PullReport {
                    remote_path: String,
                    output: String,
                    bytes: usize,
                }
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
            MediaCommand::Add {
                kind,
                files,
                album,
                artist,
                host_name,
            } => {
                let refs: Vec<&std::path::Path> = files.iter().map(|p| p.as_path()).collect();
                match kind {
                    CliMediaKind::Book => {
                        let (_dev, provider) = litunes_core::connect_provider(udid).await?;
                        let trace_dir = std::env::temp_dir().join(format!("litunes-books-{}", std::process::id()));
                        let _ = std::fs::create_dir_all(&trace_dir);
                        let rep = litunes_media::books::add_books(&*provider, &refs, &host_name, &trace_dir).await?;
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
                        let trace_dir = std::env::temp_dir().join(format!("litunes-photos-{}", std::process::id()));
                        let _ = std::fs::create_dir_all(&trace_dir);
                        let rep = litunes_media::photos_sync::add_photos(&*provider, album_name, &refs, &host_name, &trace_dir).await?;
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
                        anyhow::bail!("Camera Roll (/DCIM) does not support USB add; use Photo synced albums instead");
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
                        let rep = litunes_media::add_media_items(
                            udid,
                            mk,
                            &refs,
                            album.as_deref(),
                            artist.as_deref(),
                            &host_name,
                        )
                        .await?;
                        print_out("litunes.media.add", &rep, cli.json)?;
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
                    let trace_dir = std::env::temp_dir().join(format!("litunes-books-rm-{}", std::process::id()));
                    let _ = std::fs::create_dir_all(&trace_dir);
                    let rep = litunes_media::books::remove_books(&*provider, &ids, &host_name, &trace_dir).await?;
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
                    let trace_dir = std::env::temp_dir().join(format!("litunes-photos-rm-{}", std::process::id()));
                    let _ = std::fs::create_dir_all(&trace_dir);
                    let rep = litunes_media::photos_sync::remove_photos(&*provider, &ids, &host_name, &trace_dir).await?;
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
                    let range = ids.join(",");
                    let msg = litunes_media::remove_dcim_gphoto2(&range).await?;
                    #[derive(Debug, Serialize)]
                    struct DcimRmOut {
                        range: String,
                        output: String,
                    }
                    print_out(
                        "litunes.media.camera.remove",
                        &DcimRmOut { range, output: msg },
                        cli.json,
                    )?;
                }
                _ => {
                    let pids: Vec<i64> = ids
                        .iter()
                        .map(|s| {
                            s.parse::<i64>()
                                .map_err(|_| anyhow::anyhow!("expected signed 64-bit PID, got '{s}'"))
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
                    let rep = litunes_media::remove_media_items(udid, mk, &pids, &host_name).await?;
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
                let rep =
                    litunes_media::execute_smart_send(udid, &assignments, &host_name).await?;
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
                    let ls = litunes_media::list_app_documents(udid, &bundle_id, dir.as_deref()).await?;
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
                    let rep =
                        litunes_media::create_playlist(udid, &name, &track_pids, &host_name).await?;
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
            MediaCommand::QrImport { port, files } => {
                let srv = litunes_media::start_qr_import_server(files, port).await?;
                println!("Camera Roll QR Import ({} file(s))", srv.file_count);
                println!("URL: {}", srv.url);
                println!("Scan with iPhone Camera (Ctrl+C to stop):\n");
                for line in &srv.qr_lines {
                    println!("\x1b[30;47m{line}\x1b[0m");
                }
                tokio::signal::ctrl_c().await?;
                srv.stop();
            }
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
                let snap =
                    litunes_service::capture_syslog(udid, lines, filter.as_deref()).await?;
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
                if !once || !cli.json {
                    print_out("litunes.service.lockwatch", &events, cli.json)?;
                }
            }
            ServiceCommand::TestAll => {
                let rep = litunes_service::run_test_all(udid).await;
                print_out("litunes.service.test_all", &rep, cli.json)?;
            }
            ServiceCommand::Backup { dir, full } => {
                let rep = litunes_service::run_backup(udid, &dir, full).await?;
                print_out("litunes.service.backup", &rep, cli.json)?;
            }
            ServiceCommand::BackupExtract {
                backup_dir,
                output_dir,
                category,
                password,
            } => {
                let rep = litunes_service::extract_backup(
                    &backup_dir,
                    &output_dir,
                    category.as_deref(),
                    password.as_deref(),
                )
                .await?;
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
            ServiceCommand::FirmwareApply { ipsw, restore, yes } => {
                anyhow::ensure!(yes, "pass --yes to confirm firmware update/restore");
                let rep = litunes_service::firmware_apply(&ipsw, restore).await?;
                print_out("litunes.service.firmware_apply", &rep, cli.json)?;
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
            ServiceCommand::BackupEncryption {
                state,
                password,
                backup_dir,
                yes,
            } => {
                let enable = match state.to_ascii_lowercase().as_str() {
                    "on" | "enable" | "true" | "1" => true,
                    "off" | "disable" | "false" | "0" => false,
                    _ => anyhow::bail!("Invalid encryption state '{state}': expected 'on' or 'off'"),
                };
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
                    print_out("litunes.service.wifi_sync", &WifiSyncStatus { enabled }, cli.json)?;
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
                password,
                auth_code,
            } => {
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
                print_out("litunes.icloud.logout", &rep, cli.json)?;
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
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(&rep.output) {
                    print_out("litunes.icloud.devices", &val, cli.json)?;
                } else {
                    print_out("litunes.icloud.devices", &rep, cli.json)?;
                }
            }
            IcloudCommand::DriveLs { apple_id, path } => {
                let rep =
                    litunes_icloud::run_subcommand(apple_id.as_deref(), "drive-ls", &[path])
                        .await?;
                print_out("litunes.icloud.drive_ls", &rep, cli.json)?;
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
                print_out("litunes.icloud.drive_pull", &rep, cli.json)?;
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
                print_out("litunes.icloud.drive_push", &rep, cli.json)?;
            }
            IcloudCommand::Photos { apple_id, limit } => {
                let rep = litunes_icloud::run_subcommand(
                    apple_id.as_deref(),
                    "photos",
                    &["-n".to_string(), limit.to_string()],
                )
                .await?;
                print_out("litunes.icloud.photos", &rep, cli.json)?;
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
                print_out("litunes.icloud.photos_pull", &rep, cli.json)?;
            }
            IcloudCommand::Contacts { apple_id, vcf } => {
                let mut args = Vec::new();
                if let Some(p) = vcf {
                    args.push("--vcf".to_string());
                    args.push(p.display().to_string());
                }
                let rep =
                    litunes_icloud::run_subcommand(apple_id.as_deref(), "contacts", &args).await?;
                print_out("litunes.icloud.contacts", &rep, cli.json)?;
            }
            IcloudCommand::Calendar { apple_id, days } => {
                let rep = litunes_icloud::run_subcommand(
                    apple_id.as_deref(),
                    "calendar",
                    &["--days".to_string(), days.to_string()],
                )
                .await?;
                print_out("litunes.icloud.calendar", &rep, cli.json)?;
            }
            IcloudCommand::Reminders { apple_id } => {
                let rep =
                    litunes_icloud::run_subcommand(apple_id.as_deref(), "reminders", &[]).await?;
                print_out("litunes.icloud.reminders", &rep, cli.json)?;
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
                let rep = litunes_icloud::play_findmy_sound(apple_id.as_deref(), index, yes).await?;
                print_out("litunes.icloud.play_sound", &rep, cli.json)?;
            }
            IcloudCommand::Run {
                apple_id,
                subcommand,
                args,
            } => {
                let rep =
                    litunes_icloud::run_subcommand(apple_id.as_deref(), &subcommand, &args).await?;
                print_out("litunes.icloud.run", &rep, cli.json)?;
            }
        },
    }
    Ok(())
}
