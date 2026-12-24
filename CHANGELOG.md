# Changelog

All notable changes to **LiTunes** are documented in this file.

## [0.3.3] - 2026-12-24

### Added
- **16th Backup Export Category — iWork (`crates/litunes-backup/src/export/iwork.rs`):** Extracts both iCloud Drive Mobile Documents (`com~apple~Pages/Numbers/Keynote`) and local App Documents (`Pages`, `Numbers`, `Keynote`), exports embedded `preview.jpg`, plist metadata, and pure-Rust `.iwa` text, and integrates `iwork` into `backup-search` and the TUI backup menu (`30` items).
- **Music Album & Track Artwork Lookup (`crates/litunes-media/src/library_db.rs`):** Queries `artwork_token JOIN artwork` in `MediaLibrary.sqlitedb` to populate `artwork_path` on `MediaItemEntry` and `AlbumGroup`.
- **EPUB Book Unpack & Automatic Re-Pack (`crates/litunes-media/src/books/session.rs`, `litunes media book-unpack`):** Added `litunes media book-unpack <id_or_name> --out-dir <dir>` and updated `litunes media pull /Books/...` to automatically re-pack unpacked iOS EPUB directories into valid `.epub` ZIP files.
- **CLI Backup Restore, Factory Erase & Streaming Progress (`apps/litunes-cli`, `crates/litunes-service/src/backup_firmware.rs`):** Added `litunes service backup-restore <dir> [--password-stdin] --yes` and `litunes service erase --yes`, plus live stderr streaming progress for `service backup` and `service firmware-download`.

## [0.3.2] - 2026-12-22

### Added
- **Camera Roll `Photos.sqlite` Albums (`crates/litunes-media/src/camera_gallery.rs`):** Browse iPhone Camera Roll by real iOS albums from `/PhotoData/Photos.sqlite` (+ WAL/SHM, with dynamic `ZASSET`/`ZGENERICASSET` and `Z_<N>ASSETS` schema detection across iOS 13–27+): **Recents**, **Favorites**, **Videos**, **Hidden**, **Recently Deleted**, and user/app albums (e.g. `WhatsApp`). Exposed via `litunes media camera-albums`, `litunes media list camera --album <id|name>`, and hierarchical TUI drill-down (`Camera Roll → Albums → Items`) with whole-album download and zero-copy Open on PC.
- **Unified Linux Mount Detection (`proc-mounts`, `crates/litunes-core/src/mounts.rs`):** Replaces manual `/proc/self/mounts` parsing with pure-Rust `proc-mounts` for `tmpfs` RAM-first preview selection (`openroot.rs`) and stale/disconnected FUSE mount detection (`is_mounted` catches `ENOTCONN` mounts in `mount.rs` and TUI cleanup).

### Changed
- **Camera Roll (`/DCIM`) Read-Only on Media Tab & Removed `gphoto2` Dependency:** Camera Roll on the Media tab is now cleanly read/open/download/QR-import only (avoiding iOS `Photos.sqlite` ghost thumbnails and `ICPE^1` `store_feedface` PTP lockouts). Photo deletion remains fully supported for **Synced Photos** (Media tab) and **iCloud Photos** (`4. iCloud → iCloud Photos` / `litunes icloud photo-delete`). Removed the external `gphoto2` runtime dependency from `PKGBUILD`, `litunes doctor`, and docs.

## [0.3.1] - 2026-12-22

### Added
- **Wi-Fi Keep-Awake Power Assertion (`crates/litunes-core/src/assertion.rs`):** Acquires and auto-renews `com.apple.mobile.assertion_agent` (`AMDPowerAssertionTypeWirelessSync`, renewed every 10 minutes) during both Wi-Fi backups and Wi-Fi media syncs to prevent `early eof` drops on screen lock.
- **Deleted SMS/iMessage Recovery (`recovered_messages.json`/`.txt`/`.csv`/`.html`):** Extracts iOS 16+ recently deleted (`chat_recoverable_message_join`) and orphaned `message` rows from backup `sms.db` alongside regular messages, reporting DB errors as warnings.
- **Podcasts Backup Export (`podcasts`):** Extracts `MTLibrary.sqlite` and exports `Podcasts.opml`, `Podcasts.csv`, `Podcast_episodes.csv`, and `podcasts.json` (also wired into TUI `Service → Backup`).
- **Backup Integrity & Anomaly Verification (`backup-verify`):** Checks root plists (`Status.plist` `SnapshotState`), missing `<xx>/<fileID>` blobs, on-disk orphan blobs, and SHA-1 `Digest` verification across plain and encrypted backups (CLI + TUI).
- **Backup File Search, Largest Files, Replace & Delete (`backup-files`, `backup-replace`, `backup-delete`):** Search `Manifest.db` with SQLite `LIKE` wildcards (`%`/`_`) and `--largest` size sorting, or replace/delete individual files inside both plain and encrypted backups (re-encrypts payload with original `ProtectionClass` + `EncryptionKey`, updates `Size` + SHA-1 `Digest`, and atomically re-encrypts `Manifest.db` with `ManifestKey`; also wired into TUI `Service → Backup`).
- **Backup Diff, Unified Search & People Timeline (`backup-diff`, `backup-search`, `backup-people`, `backup-person`):** Compare two `Manifest.db` snapshots, search across all exported backup categories, list merged People across SMS/iMessage + WhatsApp + Calls, and export one person's chronological timeline as HTML, CSV, and JSON.
- **Hardlink-Safe Backup History & `systemd --user` Scheduler (`backup-snapshot`, `backup-schedule`):** Hardlinks immutable `00/`..`ff/` payload blobs (with cross-device copy fallback) while always copying root SQLite/plist metadata (`Manifest.db*`, `*.plist`) so historical snapshots cannot be corrupted by subsequent incremental backups; generates `systemd --user` `.service` + `.timer` units with optional non-fatal `notify-send`.
- **Custom Backup Extraction & Parallel Decryption (`--file`, `--domain`, `--relative`, `--workers`):** Filter any arbitrary file or domain from an encrypted or plain backup and decrypt large media sets in parallel using `std::thread::scope`.
- **Pairing File Manager (`pairing-export`, `pairing-apps`, `pairing-push`):** Export Lockdown or iOS 17.4+ Remote Pairing (`--remote`, `RPPairing`) files atomically with `0600` permissions (refusing symlinks), list installed sideload/debug apps (`SideStore`, `LiveContainer`, `StikDebug`, `Feather`, `Protokolle`, `KSign`, `SparseBox`, etc.), and push pairing records straight into `/Documents` via HouseArrest AFC.
- **Parallel Multi-Device IPSW Flash (`firmware-apply --all --yes`):** Flashes all connected USB iOS devices in parallel using the same IPSW.
- **Atomic Incremental `/DCIM` Pull (`pull-camera`):** Streams to `.part` + `sync_all` + atomic `rename`, cleans up stale `.part` files, skips identical-size files, saves size mismatches non-destructively as `<stem>_new.<ext>`, and strips invisible iOS Unicode bidi control characters (`\u{200E}`, `\u{200F}`, `\u{202A}..=\u{202E}`, `\u{2066}..=\u{2069}`).
- **`.prc` (Mobipocket PRC → EPUB) Auto-Conversion:** Added `.prc` support in Apple Books upload and Smart Send.
- **CSV Formula-Injection Protection (`sanitize_csv_cell`):** Prefixes dangerous leading formula characters (`=`, `+`, `-`, `@`, `\t`, `\r`) with `'` in all CSV exports while preserving signed numeric values.
- **Shell Completions (`litunes completions bash|zsh|fish|elvish|powershell`):** Built-in `clap_complete` generator (also installed by `PKGBUILD`).
- **Size-Optimized Release Profile (`[profile.release]` + `[profile.release-fast]`):** `opt-level = "s"`, `lto = true`, `codegen-units = 1`, `strip = "symbols"` shrinks `litunes` from ~45 MB to ~20 MB.

## [0.3.0] - 2026-12-20

### Added
- **Pure-Rust Direct USB Fallback (`rusbmux/nusb`, `crates/litunes-core/src/direct_usb.rs`):** Automatically falls back to built-in direct USB multiplexing (`RusbmuxProvider`) with pairing-record persistence when no `usbmuxd` daemon is running (daemonless Linux / Windows), while continuing to use `usbmuxd.service` without USB conflicts whenever the daemon is active.
- **Full `idevice` Feature Set & Native IPSW Restore (`idevice = "0.1.68"`, `features = ["full", "ring"]`):** Replaced the external `idevicerestore` binary invocation with built-in pure-Rust `idevice::services::restore` (`Ipsw`, `RestoredClient`, `TSSRequest`, `run_restore`), eliminating the last optional AUR dependency.
- **Selective Streaming Backup (CLI `--only` & TUI Modal):** Streams `mobilebackup2` backups while discarding non-selected iOS 10+ files in-flight via a zero-disk-space `CountingSink` and an in-memory virtual `DLContentsOfDirectory` directory view (`MBErrorDomain/104` and `205` safe, verified on iOS 27.3), keeping backup metadata (`Info.plist`, `Manifest.plist`, `Status.plist`, `Manifest.db`) and only the requested categories (`sms`, `contacts`, `calls`, `notes`, `calendar`, `safari`, `voicemail`, `whatsapp`).
- **Multi-Format Ebook Auto-Conversion (`ebook` crate):** Uploading DRM-free `MOBI`, `AZW`, `AZW3`, `FB2`, `CBZ`, or `TXT` files to Apple Books automatically converts them to `EPUB` in pure Rust before catalog sync.
- **Smart Send Expansions:** Added `MKV`/`MOV`/`AVI`/`WebM` → Apple TV MP4 transcode (`sync:movie`) and `WebP`/`BMP`/`GIF`/`TIFF` → Synced Photos pure-Rust JPEG conversion (`sync:photo`) directly in Smart Send.
- **More Pure-Rust Replacements:** `image` crate primary cover normalization (`cover.rs`, `ffmpeg` fallback only); `lofty` native audio tag & cover writing (`edit_media.rs`, `mount.rs`) for MP3/M4A/M4B/FLAC/OGG; `arboard` native clipboard in TUI (`wl-copy`/`xclip`/`xsel` fallback); pure-Rust `PATH` lookup replacing `which`.
- **TUI Account Login/Logout & Auto-Connect:** Added interactive in-TUI Login (`L`) / Logout (`O`) for both **iCloud** (HSA2 push & SMS 2FA) and **App Store** (Apple SAP `X-Apple-ActionSignature` signing + 2FA), automatic device loading when plugging in an iPhone after TUI startup (no `F2` required), and local-timezone log timestamps (`chrono::Local`).
- **AirPlay GStreamer Default & Pure-Rust mDNS Fallback:** Removed `mpv` dependency; AirPlay now defaults to **GStreamer (`gst-launch-1.0`)** with `ffplay` fallback, and verifies active `avahi-daemon` socket/liveness before using `avahi-publish` so systems without `avahi-daemon` seamlessly fall back to built-in pure-Rust `mdns-sd`.
- **`litunes doctor` Updates:** Reports built-in `restore` (`idevice::services::restore`) and `usbmux` (`usbmuxd socket + rusbmux/nusb` fallback) directly.

### Fixed
- **App Store SAP Request Signing (`crates/litunes-apps`):** Wired `ipatool_core::sap::new_default_signer` into both CLI (`store_auth_login`) and TUI (`store_auth_login_step`), fixing Apple's empty HTTP 200/403 rejection on unsigned `MZFinance/authenticate` requests.
- **Unified `sync_id` + `item_pid` Media Lookup (`edit_media.rs`, `verify.rs`):** Joined `item_store` so `media metadata`, `media artwork`, and post-upload `media verify` match both `sync_id` and `item_pid` cleanly.
- **Panic-Free Embedded `ifuse` Mount/Unmount (`mount.rs`):** Avoided calling `rt.block_on()` directly inside an active Tokio runtime on TUI exit (`block_in_place` / dedicated thread fallback).
- **Verified Live on iOS 27.3 (`iPhone16,2`):** Full USB + Wi-Fi CLI & TUI verification covering diagnostics (`10/10`), media upload/verify/edit/artwork/pull/remove, Smart Send, App Store SAP login + purchases, iCloud HSA2 2FA, full + selective streaming backup, 14-category encrypted backup export, and AirPlay mirroring.

### Security & Concurrency Fixes
- **Path Traversal & Memory Bounds:** Hardened `afc_io.rs::pull_dcim_all` (component validation + 4 MiB streamed chunked reads with per-file and cumulative byte limits), `app_docs.rs::normalize_docs_path` (rejects `..`/absolute escapes), and `litunes-backup/src/util.rs::resolve_attachment_path` (`canonicalize()` + `starts_with()`).
- **Permissions & Platform Hardening:** Restricted generated `udev` rules from `MODE="0666"` to `MODE="0660", GROUP="plugdev", TAG+="uaccess"`; atomic `0600` creation with symlink check for `~/.config/litunes/icloud.json`; replaced Windows `cmd /C start` with `explorer.exe`; replaced `stty` password prompting in `litunes-cli` with RAII `rpassword`.
- **Concurrency & HTTP:** Fixed `qr_import.rs` `Content-Disposition` header sanitization, `Notify` lost-wakeup race (`AtomicBool` + `Notify`), and full HTTP header read loop with timeout; serialized Wi-Fi heartbeat startup per UDID (`wifi.rs`); serialized TUI AFC mount/unmount with a generation counter (`apps/litunes-tui`); isolated `Photos.sqlite` cache per process (`photos_sync.rs`); moved blocking `ffmpeg`/`ffprobe` media prep into `spawn_blocking` (`media_sync.rs`).

## [0.2.1] - 2026-12-17

### Fixed & Hardened
- **`openroot.rs`:** Added `symlink_metadata` guard to the `LITUNES_OPEN_DIR` override path (matching the default tmpfs session path).
- **`wifi.rs`:** Prune finished Wi-Fi heartbeat handles from the process registry (`retain`) and abort duplicate concurrent spawns.
- **CI & Repo Hygiene:** Removed obsolete Python backup test job from `.github/workflows/ci.yml`, removed legacy `litunes-0.1.0-11` and `python-pyicloud/` artifacts from git.

## [0.2.0] - 2026-12-17

### Added & Changed (100% Native Rust — Zero Python, Zero AUR Required Deps)
- **Native Rust iCloud (`icloud-rs v0.1.2`):** Replaced `python-pyicloud` and `scripts/litunes_icloud.py` with direct `icloud_rs::IcloudClient` calls (Apple SRP-6a + HSA2 WebSocket push 2FA bridge, shared private `~/.local/share/icloud-rs/sessions` store) and expanded TUI `4. iCloud` to 12 dedicated sidebar panels (Account & Storage, Find My, Drive, Photos, Mail, Notes, Contacts, Calendar, Reminders, Hide My Email, Apple Invites, Doctor & Session).
- **Pure-Rust Backup Extractor & 14-Category Exporter (`crates/litunes-backup` + `vendor/crabapple`):** Replaced `scripts/litunes_backup.py` and `scripts/litunes_backup_export.py` with native Rust encrypted/plain backup decryption (PBKDF2-HMAC-SHA256/SHA1 + RFC 3394 AES-KW + AES-256-CBC) and all 14 offline exporters (Contacts, Messages with `attributedBody` & placeholder cleanup, Calls, Notes, Voice Memos, WhatsApp, Safari bookmarks/history/tabs, Calendar ICS/JSON/CSV, Health, Journal, Books annotations, Preview Documents).
- **Pure-Rust `libimobiledevice` Replacement (`idevice`):** Replaced `idevicebackup2`, `idevicepair`, and `idevicesetlocation` with pure-Rust `MobileBackup2Client` (USB + Wi-Fi with `Info.plist` generation and `syncCancelRequest` handling), `LockdownClient::pair/unpair`, and `LocationSimulationService`.
- **Embedded FUSE3 Mount (`vendor/ifuse`):** Vendored `uncor3/ifuse-rs` so USB AFC mounting works without an external `ifuse` binary (requires only `fuse3`).
- **Built-in App Store Client (`ipatool-core`):** Replaced `ipatool-bin` (AUR) with native Rust App Store auth, search, purchases, and `.ipa` downloads.
- **iOS Apple TV Smart Video Converter (`anything -> MP4`):** 3-tier `ffprobe`/`ffmpeg` pipeline on movie upload (instant passthrough/remux with `-tag:v hvc1`, audio-only AAC, or full H.264 `yuv420p` transcode).
- **Pure-Rust OSM Map Tiles (`image` crate) & Linux Sysfs Recovery/DFU Detection:** Replaced `imagemagick`, `libirecovery`, `scripts/litunes_firmware.py`, and `mpv` (AirPlay now defaults to `gstreamer` via `gst-launch-1.0`, with `ffplay` fallback).
- **Wi-Fi Heartbeat Polish:** Skipped redundant TCP 62078 standby probes while connected over USB and cleaned finished heartbeat handles in the registry.
- **Arch Packaging (`PKGBUILD`):** Reduced runtime dependencies to 4 base OS packages (`usbmuxd`, `fuse3`, `ffmpeg`, `xdg-utils`); removed `python`, `python-pyicloud/`, and `scripts/`.

## [0.1.0-11] - 2026-12-15

### Added
- **TUI Pair & Unpair (`p` / `u` in Service → Diagnostics):** Added live device pairing (`p`) and unpairing (`u`, with quick `y`/`Enter` confirmation) directly inside the TUI, automatically refreshing the pairing status afterwards.

## [0.1.0-10] - 2026-12-14

### Added & Improved
- **Preview Documents Backup Export (`preview-documents`):** New backup extract & export category in `litunes_backup.py`, `litunes_backup_export.py`, and TUI (`Service -> Backup`) covering Apple Preview (`com.apple.Preview`) documents (`Library/Mobile Documents/com~apple~Preview/Documents/`), scanned PDFs saved to iCloud Drive (`com~apple~CloudDocs/`), and On My iPhone FileProvider files (`File Provider Storage/`), skipping `.Trash` and 0-byte iCloud stubs, with `index.csv` + `index.json` manifests.
- **TUI iCloud Drive & Photos Download (`d`):** Added `d` (Download) in TUI iCloud Drive (`~/Documents/iCloud_Drive/`) and iCloud Photos (`~/Documents/iCloud_Photos/`), and moved `Enter` (Open) previews to the RAM-first `tmpfs` session directory (`litunes-open-<pid>`) so temporary files auto-clean on exit.

## [0.1.0-9] - 2026-12-14

### Added & Fixed
- **Direct Wi-Fi Sync & Backup (Linux):** Added `crates/litunes-core/src/wifi.rs` with pure-Rust mDNS discovery (`_apple-mobdev2._tcp` via `mdns-sd` + Linux `avahi-browse` fallback), unpaired TCP `62078` `lockdownd` probing, `/var/lib/lockdown` MAC/UDID pairing record matching with `InvalidHostID` fallback, `TcpProvider` support (working even when stock Linux `usbmuxd` 1.1.1 does not list Wi-Fi devices), single-session process-wide `com.apple.mobile.heartbeat`, TUI 6-second USB ↔ Wi-Fi auto-reconnect, and native Rust `mobilebackup2` Wi-Fi backups with live `%` + `MB` progress (`ProgressFsBackupDelegate`).
- **TUI Open on PC (`o`):** Open single or multiple selected iPhone items directly on your PC using your default desktop apps (zero-copy from auto-mounted USB `/tmp/iphone-afc` when available, or RAM-first `tmpfs` session cache via `crates/litunes-core/src/openroot.rs` with startup stale-PID crash sweep; `.m3u` playlist for multiple audio/video tracks, `gio open` / `xdg-open` for photos, books, and documents).
- **TUI Multi-Select Batch Delete & 1 Hz Local Folder Auto-Refresh:** Fixed `x`/`Delete` to delete all selected items in one batch across Books, Synced Photos, Music, Audiobooks, Movies, Podcasts, Ringtones, App Documents, and Camera Roll (with `gvfs-gphoto2-volume-monitor` busy-interface hint); added 1 Hz local folder auto-refresh with path-preserving cursor and 2 s settle window in both Media and iCloud Local panes.
- **Synced Photos Improvements (`photos_sync.rs`):** Streaming ATC upload (reads images on demand during `AssetManifest`), real file `mtime` timestamps, `Ping`/`Pong` handling in the manifest loop, 256 MiB `pull_photo` limit, and `/PhotoData/Photos.sqlite` (+ WAL) path resolution for modern iOS.
- **Diagnostics, Persistent Logs & Redacted Bug Reports (`report.rs`):** Automatic rotated TUI session logs (`~/.local/share/litunes/logs/`, `0600`, max 30 files), `litunes logs` (`--list`/`--path`/`--tail`), privacy-redacted `litunes report` (`--note`/`--stdout`/`--out`), extended `litunes doctor` Wi-Fi fields, and simplified `.github/ISSUE_TEMPLATE/bug.yml`.
- **Clean Unmount & UI Polish:** Auto-mount USB `/tmp/iphone-afc` on TUI start and auto-unmount on USB disconnect/exit with lazy FUSE fallback (`fusermount3 -uz` / `umount -l`), removing empty mountpoints cleanly; English download folder names (`iPhone_Music`, `iPhone_Books`, etc.).

## [0.1.0-8] - 2026-12-13

### Added & Fixed
- **TUI Full-Screen Log Wrapping & Copy (`Ctrl+Y` / `y`):** Pre-wrapped visual log rendering (`LogLine::render_wrapped`) so scrolling always reaches the newest line at the bottom with no right-edge truncation, split multiline log messages onto separate rows, and added global `Ctrl+Y` (and `y` inside `F12`) to copy the entire log to the clipboard (`wl-copy` / `xclip` / `xsel`, with `/tmp/litunes-tui.log` fallback).
- **TUI Auto Backup Password Prompt & Menu Index Fix:** Pressing `Enter` on any backup category export automatically prompts for the backup password on first use in a session and runs the export immediately on `Enter`; matched `Restore Backup` and `Factory Reset` by label instead of hardcoded indices.
- **Arch / Manjaro `[molnar-repo]` Quick Start:** Added direct `pacman` installation instructions via `molnar-repo` in `README.md`.

## [0.1.0-7] - 2026-12-13

### Added & Fixed
- **WhatsApp Media Attachment Extraction & Export:** `litunes_backup.py extract -c whatsapp` now extracts decrypted WhatsApp attachments (`Message/Media/*`, skipping `.thumb`/`.mmsthumb` thumbnails, with path-traversal protection) alongside `ChatStorage.sqlite`. `litunes_backup_export.py` copies real attachments (`.jpg`, `.mp4`, `.opus`, etc.) into `whatsapp/attachments/`, links them in `media.csv` (`exported_file`), `messages.csv`, and `messages.json` (`attachment`), and filters out empty `ZWAMEDIAITEM` placeholder rows.

## [0.1.0-6] - 2026-12-13

### Fixed
- **Clean CLI Signal & Error Handling in Python Helpers:** Handled `KeyboardInterrupt` (Ctrl+C, exit `130`), `EOFError`, and runtime/API exceptions cleanly across `litunes_icloud.py`, `litunes_backup.py`, `litunes_backup_export.py`, and `litunes_firmware.py` so interactive interruptions and login errors print concise messages instead of raw Python tracebacks.
- **iCloud Login Cancellation:** `litunes-icloud` now reports `iCloud login cancelled` on exit code `130`.

## [0.1.0-5] - 2026-12-13

### Fixed & Improved
- **TUI Full-Screen Log (`F12` / `Ctrl+L`):** Fixed full-screen log rendering so it cleanly replaces the body pane below the header instead of bleeding over underlying panes, clamped scroll bounds accurately, added line count / scroll offset indicator, `l` level filter cycle (`ALL`/`INFO+`/`WARN+`/`ERROR`), and `c` clear.
- **Offline Camera Roll QR Import:** `qr_import.rs` now encodes the direct local LAN URL (`http://<LAN-IP>:<port>/?t=<token>&v=<ts>`) without external GitHub Pages redirects, working 100% offline on local Wi-Fi / hotspots without leaking LAN IP or session tokens externally.
- **CI & Packaging:** Installed `cryptography` in the Python backup regression CI job, pinned `python-pyicloud>=2026.12.0` and `arch=('x86_64')` in `PKGBUILD`, excluded unit test scripts from `/usr/share/litunes/scripts`, replaced `SKIP` with the verified SHA-256 in `python-pyicloud/PKGBUILD`, and added `.github/ISSUE_TEMPLATE/bug.yml` + `SECURITY.md`.

## [0.1.0-4] - 2026-12-13

### Security & Hardening
- **No plaintext CLI passwords:** Removed password CLI arguments from `service backup-encryption`, `service backup-extract`, and `apps store-auth-login`; replaced with `--password-stdin`, `LITUNES_BACKUP_PASSWORD` / `LITUNES_STORE_PASSWORD`, and hidden interactive prompts. `extract_backup` now passes `BACKUP_PASSWORD` via environment variable to `litunes_backup.py`.
- **QR Import token authentication & HTTPS launcher:** `qr_import.rs` generates a 96-bit random session token (`?t=<token>`) verified in constant time on all HTTP endpoints (`403 Forbidden` when missing/invalid), and ships a GitHub Pages HTTPS launcher (`docs/import/index.html`).
- **Subprocess timeouts & watchdog:** Added `kill_on_drop(true)` + `tokio::time::timeout` (`300s` default / `1800s` export, overridable via `LITUNES_CMD_TIMEOUT_SECS`) and a `600s` inactivity watchdog for streaming backup/restore/firmware commands.
- **iCloud session hardening & shared store:** Enforced `0600` permissions on synced cookie/session files, moved persistent storage to the app-independent `~/.local/share/pyicloud` (`PYICLOUD_SESSION_DIR` override), and improved 2FA/EOF error hints.
- **Backup extractor path-traversal guard & RO SQLite:** `_safe_dest()` rejects `..` and absolute paths in `litunes_backup.py`; all `litunes_backup_export.py` SQLite connections open read-only (`mode=ro`).
- **TUI panic-guard & visible errors:** Installed `TerminalGuard` (`Drop`) + `std::panic::set_hook` to always restore terminal state, and wired `unmount_media` and `DevicesList`/`Battery`/`Storage` errors to the TUI log bar.

### Added
- **Environment Diagnostics (`litunes doctor`, `--json`):** Anonymized check of OS/arch, `usbmuxd`, connected device count, `pyicloud` version, and external tool versions (no device required).
- **Per-Category Media Stats (`litunes media stats <kind>`, `--json`):** Aggregate counts (`tracks`, `albums`, `artists`, `duration_ms`, `total_bytes`, `epub_count`/`pdf_count`, `photos`/`videos`) without full item listings.
- **Apple Journal Asset Export:** `export_journal()` now exports `ZJOURNALENTRYASSETMO` / `ZJOURNALENTRYASSETFILEATTACHMENTMO` photos (`attachments/`), GPS/place locations, and RTF reflection prompts.

## [0.1.0-3] - 2026-12-12

### Added
- **First-Sync Library Init (`litunes media init`):** Native `prefs.rs` (`1232`-byte `iTunesPrefs` + `iTunesPrefs.plist`) and `init.rs` (`plan_init`, `run_init`, `--dry-run`, `--yes`, `--host-name`) to initialize never-synced iPhones without external `rustunes` runtime dependencies.
- **Media Read-Back Verification (`litunes media verify`):** `verify.rs` verifies SQLite catalogue rows, AFC files, byte sizes, and artwork after `media add` (opt-out with `--no-verify`).
- **Cover Art Normalization (`cover.rs`):** Magic-byte sniffing (JPEG, PNG, GIF, BMP, TIFF, WebP), multi-picture selection, and baseline JPEG normalization (`<= 1500 px`, white-flattened alpha) via `ffmpeg` with pure-Rust `image` fallback.
- **TUI Log Bar & Progress (`apps/litunes-tui/src/log.rs`):** Bounded ring buffer (`LogBuffer`), level filtering, scrolling, and live progress/spinner updates.
- **Expanded Backup Categories & Exporters:** Voice Memos (`AppDomainGroup-group.com.apple.VoiceMemos.shared` with legacy `MediaDomain` fallback), Apple Journal (`moments.sqlite`), Safari Bookmarks/Reading List/History/Open Tabs, Calendar (`RRULE`/`VALARM`/`EXDATE`/attendees/attachments), Health, Books Highlights & Annotations, Contact photos, SMS/iMessage attachments & `attributedBody` decoding, Notes media attachments, and `--json` manifests.
- **Offline Backup Regression Suite:** `scripts/test_litunes_backup_export.py` covering synthetic SQLite extraction and export.
- **CLI JSON & Human Output Improvements:**
  - Unified `litunes.error` JSON error envelope when `--json` is active.
  - `litunes media qr-import --json --once --no-wait`.
  - Unwrapped JSON payloads for `litunes --json icloud *` commands (no double-encoded JSON strings).
  - Clean human-readable formatting in `print_out` instead of `{:#?}` Rust Debug dumps.
- **Vendored `rsplay` (`vendor/rsplay/`):** Self-contained workspace build from a fresh clone.
- **Updated `python-pyicloud` Arch Package (`2026.12.0-2`):** Includes `fix-contacts-and-reminders-cli.patch` (upstream PRs `timlaing/pyicloud#611` & `#612`).
- **CI Workflow (`.github/workflows/ci.yml`):** Automated Linux/Windows Rust builds + tests and Python offline backup tests.

### Fixed
- `litunes service backup-export`: changed `kind` from optional positional to `-k/--kind <KIND>` (fixes clap debug-assert panic).
- `litunes service backup-encryption`: switched to `idevicebackup2 encryption on|off` with `Manifest.plist` `IsEncrypted` verification (fixes silent-success bug).
- `litunes media mount`: removed empty `VoiceMemos/` folder creation and broken AFC `/Recordings` mount.
- Replaced `.unwrap()` calls in `crates/litunes-media/src/books/{epub,pdf,plist_catalog}.rs` tests with explicit `.expect(...)`.

## [0.1.0-2] - 2026-12-09

### Added
- Music Playlists (`com.apple.atc` metadata-only sync) in CLI and TUI (`Shift+P`, `Media -> Playlists`).
- Camera Roll Wi-Fi QR Import (`qr_import.rs`, `:8080`, half-block terminal QR, Apple Shortcut manifest).
- AirPlay Screen Mirroring (`rsplay`) with H.264 video, dynamic rotation, AAC-ELD/ALAC/PCM audio piping (`mpv`/`ffplay`), and `avahi-publish` / `dns-sd` / pure-Rust `mdns-sd` mDNS advertisement.
- App Documents `.Trash` / `.Trashes` scanner and cleaner (`trash-scan`, `clean-trash`, TUI `t`/`T`).
- Multi-device switcher (`F2`), USB-over-Wi-Fi priority, Wi-Fi Sync toggle (`EnableWifiConnections`), 2-step Jailbreak check, Reveal Developer Mode Menu, and USB cable/charger negotiation diagnostics.
- Pure-Rust `mobilebackup2`, `misagent`, and `screenshotr` support, plus Windows portability fixes (`plist_catalog.rs` UUID v4).

## [0.1.0] - 2026-12-07

### Added
- Initial Rust workspace (`litunes-core`, `litunes-media`, `litunes-service`, `litunes-apps`, `litunes-icloud`, `litunes-cli`, `litunes-tui`), Arch `PKGBUILD`, bundled `scripts/`, and Frida protocol reverse-engineering archive (`iphone_frida_test/`).
