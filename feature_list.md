# LiTunes Feature List

Complete feature inventory derived from the `Litunes-rust` workspace (`crates/*` and `apps/*`).

> **Updated (2026-12-22, v0.3.2):** LiTunes has a **native Rust core** with **zero Python and zero Electron**. Built-in Rust crates replace `python-pyicloud` (`icloud-rs`), `libimobiledevice` & `idevicerestore` (`idevice` with `full` features), `usbmuxd` (automatic built-in `rusbmux/nusb` direct USB fallback when no daemon is running), `ifuse` (`vendor/ifuse`), `ipatool-bin` (`ipatool-core`), `imagemagick` (`image`), `mpv` (`gstreamer` default), `libirecovery` (Linux sysfs), and `scripts/litunes_backup*.py` (`vendor/crabapple` + `crates/litunes-backup`). Runtime OS helpers (`ffmpeg`, `gstreamer`, `fuse3`, `xdg-utils`, `avahi`, `icloud-rs-bin`) are listed in Section 8.

---

## 1. Core Device Discovery, Transport & Dashboard (`litunes-core`)

- **Multi-Device Discovery (`list_devices`)**: Enumerates all USB and Wi-Fi connected iOS devices via `usbmuxd` (or built-in `rusbmux/nusb` direct USB fallback when no daemon is running) + mDNS, reporting UDID, connection type, and basic device identity.
- **USB-Priority Transport, Direct USB (`rusbmux`), Direct Wi-Fi (`connect_provider`) & Wi-Fi Keep-Awake (`assertion.rs`)**: Prefers `usbmuxd` USB over Network when the daemon is active; falls back automatically to pure-Rust direct USB (`direct_usb.rs` / `RusbmuxProvider` with pairing-record persistence) when no `usbmuxd` daemon is running; falls back to Wi-Fi TCP (`62078`) with TLS (`EnableServiceSSL: true`), per-UDID serialized `com.apple.mobile.heartbeat`, and auto-renewing `com.apple.mobile.assertion_agent` (`AMDPowerAssertionTypeWirelessSync`, renewed every 10 minutes) during Wi-Fi backups and Wi-Fi media syncs.
- **Device Overview (`read_device_summary`)**:
  - Model identifier to marketing name mapping for **iPhone, iPad and iPod touch** (through iPhone 18 / iPad Pro M5), with Wi-Fi / Cellular variants.
  - `DeviceClass`, `ActivationState`, `HardwarePlatform` → Apple Silicon CPU name mapping (legacy `s5l*` SoCs and current `t81xx` chips; e.g. `t8160` → `Apple A20 Pro`), `CPUArchitecture`, iOS version, build version, serial number, capacity, and battery level.
  - `DeveloperModeStatus` inspection via `com.apple.security.mac.amfi`.
- **Unified Navigation Tree (`Section`, `SidebarItem`, `NavigationSection`)**:
  - 5 top-level sections shared across TUI, CLI (`litunes ui nav`), and future GUI frontends:
    - `0. Home`: `Device Overview`, `Storage Breakdown`
    - `1. Media`: `Music`, `Audiobooks`, `Books (EPUB / PDF)`, `Movies (Apple TV)`, `Podcasts`, `Ringtones`, `Synced Photos`, `Camera Roll (DCIM)`, `App Files (VLC, etc.)`, `Playlists`
    - `2. Service`: `Device Info & Battery`, `Storage & Diagnostics`, `SpringBoard & Lockwatch`, `Syslog & Crashlogs`, `Backup, Export & Restore`, `Firmware / IPSW / DFU`, `AirPlay Mirror`
    - `3. IPA / Apps`: `Installed Apps`, `IPA Install / Uninstall`, `App Store Search & Download`, `Purchased Apps`
    - `4. iCloud`: `Account & Storage`, `Find My / Locator`, `iCloud Drive`, `iCloud Photos`, `iCloud Mail`, `iCloud Notes`, `Contacts`, `Calendar`, `Reminders`, `Hide My Email`, `Apple Invites`, `Doctor & Session`

---

## 2. Media, Playlists, QR Import & App Documents (`litunes-media`)

- **Media Categories (`MediaKind`)**:
  - `Music`, `Audiobook`, `Book`, `Movie`, `Podcast`, `Ringtone`, `SyncedPhoto`, `CameraDcim`, `AppDocuments`.
- **First Sync / Library Adoption (`init.rs`, `prefs.rs`)**:
  - Prepare a phone that no computer has ever synced (no library identity, no `db_info` row, no Media anchor) with `litunes media init`: a read-only inspection and plan (`plan_init`) first, then a single ATC session that writes the `iTunesPrefs` / `iTunesPrefs.plist` identity pair and creates the hidden, empty library playlist (`run_init`).
  - `prefs.rs` generates and parses the 1232-byte Apple Devices-compatible prefs image (two 64-bit identity components whose XOR is the session `LibraryID`, reference-host-encoded on disk, plus user/host names and the empty lists next to `iPodPrefs`); the same identity is read back by `atc.rs` before uploads, so another computer’s library cannot silently adopt the phone.
  - The phone is written only after the ATC session reaches `ReadyForSync`; interrupted staging leftovers are removed, and `--dry-run` plus the `AlreadyInitialised` readiness state prevent accidental re-initialisation.
- **Cover Art Detection & Normalization (`cover.rs`)**:
  - Detects the real image format from magic bytes (JPEG/PNG/GIF/BMP/TIFF/WebP), independent of the tag’s MIME string (mis-tagged covers are common).
  - Multi-picture tags use the single `CoverFront` picture (or none); a tag with exactly one picture is always accepted.
  - Normalizes covers to a white-flattened baseline JPEG capped at `DEFAULT_MAX_PX` (1500 px) without upscaling — ffmpeg first, pure-Rust `image` crate fallback. A cover failure never drops the track.
- **Native AirTraffic / ATC Sync (`atc.rs`, `signing.rs`, `media_sync.rs`)**:
  - Pure-Rust ATC plist framing and Grappa `.cig` signing (`GrappaSigner`) for `Media` and `Ringtone` dataclasses.
  - Upload (`add_media_items`) and remove (`remove_media_items`) for Music, Audiobooks (`.m4b`, `.mp3` with `ffmpeg` conversion), Movies (`.mp4`, `.m4v` — with 3-tier `anything -> MP4` iOS Apple TV smart converter: passthrough/remux `-c copy -movflags +faststart` + `-tag:v hvc1`, audio-only AAC, or full H.264 `yuv420p` transcode), Podcasts, and Ringtones (`.m4r`).
  - Uploads select/normalize cover art natively in Rust via the `image` crate (`cover.rs`, `ffmpeg` fallback only), reuse one cover ID for identical images, and report per item whether a cover was present, converted, or skipped (with the reason).
  - Metadata tag inspection (`inspect_local_media_tags`), native Rust audio metadata & cover writing (`lofty` for MP3/M4A/M4B/FLAC/OGG, `ffmpeg` for video) with unified `item_store.sync_id` + `item.item_pid` lookup (`edit_media_item`), cover artwork updates, and category clearing (`clear_media_category`).
  - Progress callbacks (`add_media_items_with_progress`, `MediaAddProgress`) and an optional read-back verification (`add_media_items_with_options`) keep the CLI/TUI informed and honest about what the phone actually stored.
- **Read-Back Verification (`verify.rs`)**:
  - `verify_written_items` polls `MediaLibrary.sqlitedb` after `SyncFinished` (the phone may still be committing) and checks catalogue-row presence, AFC file presence, byte size and cover registration for each PID just sent; `audit_media_category` audits every item of an existing category once.
  - Exposed as `litunes media verify [category]`; `media add` verifies by default and exits with code `3` when an item is missing/mismatched, while `--no-verify` skips the read-back.
- **Music Playlists (`playlists.rs`)**:
  - List playlists and their ordered tracks (`list_playlists`) from `MediaLibrary.sqlitedb`.
  - Metadata-only ATC sync (`insert_playlist`, `update_playlist`, `delete_playlist`) to create, rename/reorder, or delete Music playlists without re-transferring audio files.
- **Apple Books (`books/`, `books_photos.rs`)**:
  - EPUB & PDF parsing (`epub.rs`, `pdf.rs`), automatic pure-Rust `ebook` conversion of DRM-free `MOBI`/`PRC`/`AZW`/`AZW3`/`FB2`/`CBZ`/`TXT` → `EPUB` on upload, and `/Books/Books.plist` catalog management (`plist_catalog.rs`).
  - List, upload (`add_books` / `add_books_with_overrides`), export (`pull_book` — re-packs unpacked `/Books/<UUID>.epub/` directories with `mimetype` stored first), remove (`remove_books`), and clear (`clear_books`).
- **Synced Photos (`photos_sync.rs`, `books_photos.rs`)**:
  - List synced albums and assets (`list_photos`), pull photos (`pull_photo`), upload JPG/PNG (plus automatic pure-Rust JPEG conversion for `WebP`/`BMP`/`GIF`/`TIFF`) into albums with `PhotoLibrary.plist` + `imth` v2 `.mthmb` (`+65 B` footer) wrapping (`add_photos`, `wrap_imth_v2`), remove (`remove_photos`), and clear (`clear_photos`).
- **Camera Roll (`/DCIM`) & Photos.sqlite Albums (`afc_io.rs`, `camera_gallery.rs`)**:
  - Browse Camera Roll by real iOS albums from `/PhotoData/Photos.sqlite` (+ WAL/SHM, dynamic `ZASSET`/`ZGENERICASSET` and `Z_<N>ASSETS` schema detection across iOS 13–27+): **Recents**, **Favorites**, **Videos**, **Hidden**, **Recently Deleted**, and user/app albums (e.g. `WhatsApp`), via `litunes media camera-albums`, `litunes media list camera --album <id|name>`, and hierarchical TUI drill-down (`Camera Roll → Albums → Items`, with whole-album download and zero-copy Open on PC).
  - List `/DCIM` files (`list_dcim`, reporting `icloud_photos_active` via `/PhotoData/cpl_enabled_marker`), pull individual files (`pull_afc_file`) or incrementally bulk-download Camera Roll / Synced Photos (`pull_dcim_all`) with atomic `.part` → `sync_all` → `rename`, stale `.part` cleanup, identical-size skip, non-destructive `<stem>_new.<ext>` conflict handling, and invisible Unicode bidi control stripping (`\u{200E}`, `\u{200F}`, `\u{202A}..=\u{202E}`, `\u{2066}..=\u{2069}`). Camera Roll is read-only from the Media tab (delete photos on the iPhone or via `4. iCloud → iCloud Photos` / `litunes icloud photo-delete`).
- **Camera Roll Wi-Fi QR Import (`qr_import.rs`)**:
  - Local LAN IP detection (`detect_lan_ip`), half-block terminal QR renderer (`render_qr_halfblocks`), and built-in HTTP server on `:8080` (`start_qr_import_server`).
  - Serves selected photos/videos with `?v=<timestamp>` cache-busting and JSON manifest support for 1-tap batch saving via the `LiTunes Import` Apple Shortcut (editable Camera Roll).
- **App Documents & `.Trash` Cleaner (`app_docs.rs`)**:
  - List apps with `UIFileSharingEnabled=true` (`list_file_sharing_apps`).
  - Browse (`list_app_documents`), upload (`push_app_document`, `push_app_documents_batch`), download (`pull_app_document`), and delete (`remove_app_document`) files inside `/Documents` via `com.apple.mobile.house_arrest`.
  - Inspect per-app `/Documents/.Trash` and `.Trashes` sizes (`inspect_app_trash`, `scan_all_apps_trash`) and empty `.Trash` per app or across all apps (`clean_app_trash`, `clean_all_apps_trash`).
- **Smart Send & Unified Browser (`smart_send.rs`, `browser.rs`)**:
  - Group local files by extension, inspect audio ID3 tags, and route mixed folders to native `sync:*` categories or `app:<bundle_id>` (`plan_smart_send`, `execute_smart_send`).
  - `execute_smart_send_with_progress` reports `SmartSendProgress { done, total, phase }` across all expanded files, including per-target ATC upload progress, so the TUI can render a single overall progress bar.
  - Unified device browser (`browse_phone_category`, `browse_app_documents`) with per-item edit/artwork/pull/remove capability flags.
- **Virtual Filesystem Mount (`mount.rs`, `vendor/ifuse`)**:
  - Built-in pure-Rust FUSE3 (`ifuse-rs`) mount/unmount with symlinks organized by Music, Audiobooks, Podcasts, Movies, Ringtones, Books, Camera, and SyncedPhotos on Linux (`mount_media`, `unmount_media`, `mount_afc_embedded`, `stop_embedded_mount`) — no external `ifuse` binary required.
  - Audio copied into the mount gets its cover normalized/embedded as an attached picture, with a `cover.<ext>` sidecar where only an artwork file exists, and unique symlinks avoid collisions between same-named tracks.
  - Voice Memos are backup-only on iOS 26+ (`backup-extract -c voicememos`); the old AFC `/Recordings` path is no longer mounted because it produced an empty, misleading folder.

---

## 3. Service, Diagnostics, AirPlay, Backup & Firmware (`litunes-service`)

- **Storage & Battery (`lib.rs`)**:
  - `read_storage` (`com.apple.disk_usage`) and `read_detailed_storage` (`AssetMetrics` + `com.apple.disk_usage`: Apps, Photos & Camera, Music, Books, Audiobooks, Podcasts, Ringtones, System, Free).
  - `read_battery`: battery level, cycle count, design/nominal/raw capacity, temperature, charging state.
- **Diagnostics & Device Controls (`diagnostics.rs`, `extra_diag.rs`)**:
  - Full `lockdownd` properties (`read_full_lockdown_info`), device clock & timezone (`read_device_date`), AFC write/read throughput speedtest (`afc_speedtest`), `Photos.sqlite` album summary (`read_gallery_summary`), and pairing validation (`pair_check`).
  - Live syslog stream (`capture_syslog` via `com.apple.syslog_relay`) and crash log listing/export (`crashlogs`).
  - Power actions (`power_action`: `Restart`, `Shutdown`, `Sleep`, `EnterRecovery`).
  - **USB Cable / Charger Negotiation (`read_cable_info`)**: `AppleSmartBattery` IORegistry voltage, wattage, signed `InstantAmperage` (`decode_signed_ma` distinguishing charging vs discharging), USB 2.0 vs 3.2 speed hint, and MFi FastCharge detection.
  - **Security & Developer Mode**:
    - 2-step Jailbreak check (`check_jailbreak`: `com.apple.afc2` + `../../../..//bin` probe).
    - Reveal hidden Developer Mode menu in iOS Settings (`reveal_developer_mode_menu` via `com.apple.amfi.lockdown` `{"action": 0}`).
  - **Wi-Fi Sync & Network Discovery**:
    - Read/toggle `EnableWifiConnections` (`get_wifi_connections`, `set_wifi_connections` via `com.apple.mobile.wireless_lockdown`).
    - Pure-Rust Wi-Fi paired device discovery (`discover_network_devices`).
  - Safe read-only diagnostic suite (`run_test_all`).
- **SpringBoard & Lockwatch (`springboard.rs`, `extra_diag.rs`)**:
  - Export lockscreen/homescreen wallpaper preview PNG (`preview_wallpaper` via `com.apple.springboardservices` — works without Developer Mode).
  - Export app icon PNG (`export_app_icon`) and read SpringBoard home screen pages/icon layout (`read_icon_layout`).
  - Live lock/unlock event watcher (`lockwatch` via `com.apple.mobile.notification_proxy`).
- **Pure-Rust Backup, Selective Streaming Backup, Decryption, Diff/Search/People, History & 15-Category Export (`backup_firmware.rs`, `backup_history.rs`, `litunes-backup`, `vendor/crabapple`)**:
  - Pure-Rust streaming incremental/full backup (`run_backup_streaming`, `run_backup`) and **selective streaming backup (`run_backup_streaming_filtered`, `--only sms,contacts,calls,notes,calendar,safari,voicemail,whatsapp`)** over both USB and Wi-Fi via `MobileBackup2Client` (`com.apple.mobilebackup2`), with auto-renewing Wi-Fi `assertion_agent` keep-awake, generating iTunes-compatible `Info.plist` (`LockdownClient` + `InstallationProxyClient`), discarding unmatched files in-flight via a zero-disk-space `CountingSink` with an in-memory virtual `DLContentsOfDirectory` directory view (verified on iOS 27.3 with zero `MBErrorDomain/104` or `205` errors), handling `syncCancelRequest`, and verifying `Status.plist` (`SnapshotState == "finished"`).
  - Pure-Rust backup encryption toggle (`backup_encryption` on/off/changepw via `MobileBackup2Client::change_password_from_path`, verified against lockdown `WillEncrypt`); backup directory inspection (`inspect_backup_dir`) and factory reset (`erase_device_factory_reset` / `EraseDevice`).
  - Pure-Rust encrypted & plain backup extraction (`litunes_backup::extract_backup`, `extract_backup_filtered`, powered by `vendor/crabapple` — PBKDF2-HMAC-SHA256/SHA1 + RFC 3394 AES Key Wrap + AES-256-CBC) with custom `--file`/`--domain`/`--relative` filters, multi-threaded `--workers` parallel decryption (`std::thread::scope`), structured `--json` manifest (`categories[]` → `present`, `files[]` with size/SHA-256, `warnings`), CSV formula-injection protection (`sanitize_csv_cell`), and **15-category offline exporter (`litunes_backup::export_backup`)**: SMS/iMessage (attachments, read/unread state, `attributedBody` decoding with `\u{FFFC}`/`\u{FFFD}` cleanup + **deleted/orphaned message recovery** from `chat_recoverable_message_join` as JSON/TXT/CSV/HTML), Contacts + photos, Call History, Notes (`ZICNOTEDATA.ZDATA` gzip+protobuf + image/audio attachments), Voice Memos, WhatsApp + media, Safari bookmarks/history/open tabs, Calendar (`.ics` + `events.json/csv`, `RRULE`, `VALARM`, `EXDATE`, attendees & attachments), Health (CSV + Apple Health XML), Journal (RTF decoding, photos, GPS/place locations, reflections), **Podcasts** (`MTLibrary.sqlite` → `Podcasts.opml`, `Podcasts.csv`, `Podcast_episodes.csv`, `podcasts.json`), Books annotations, and Preview Documents.
  - **Backup Diff, Unified Search, People Timeline & Encrypted File Editor (`diff.rs`, `search.rs`, `people.rs`, `files.rs`)**: `Manifest.db` snapshot comparison (`backup-diff`), full-export unified search (`backup-search`), merged People list + single-person chronological HTML/CSV/JSON timeline (`backup-people`, `backup-person`), SQLite `LIKE` file search + largest-files view (`backup-files`), and plain/encrypted backup file replace & delete with automatic `Size`/SHA-1 `Digest` update and `Manifest.db` re-encryption (`backup-replace`, `backup-delete`).
  - **Hardlink-Safe Backup History & `systemd --user` Scheduler (`backup_history.rs`)**: `backup-snapshot` hardlinks immutable `00/`..`ff/` payload blobs (with cross-device copy fallback) while always copying root SQLite/plist metadata (`Manifest.db*`, `*.plist`); `backup-schedule` generates/installs `systemd --user` `.service` + `.timer` units with optional post-backup snapshots and non-fatal `notify-send`.
- **Firmware / IPSW / DFU (`backup_firmware.rs`)**:
  - Pure-Rust Linux `/sys/bus/usb/devices` Apple Recovery/DFU/WTF detection (`05ac:1281/1227/1222/1280`), `api.ipsw.me` device catalog search (`search_ipsw_device_catalog`), signed/all firmware listing (`list_ipsw_firmwares`), resumable cancellable IPSW download with SHA-1 verification (`download_ipsw_url_cancellable`, `firmware_download`), and **built-in pure-Rust IPSW Update / Clean Restore** (`run_idevicerestore_streaming`, `firmware_apply`, and parallel multi-device `firmware_apply_multi` / `--all` via `idevice::services::restore` — `Ipsw`, `RestoredClient`, `TSSRequest`, `run_restore`, no external `idevicerestore` binary required).
- **Provisioning, Developer Tools & Pairing File Manager (`backup_firmware.rs`, `pairing_files.rs`)**:
  - Provisioning profiles listing via pure-Rust `MisagentClient` (`list_profiles`).
  - Developer Mode screenshot via pure-Rust `ScreenshotService` (`dev_screenshot`).
  - Pure-Rust virtual GPS location simulation via `LocationSimulationService` (`dev_set_location`, requires Developer Mode).
  - Pure-Rust Lockdown `pair` / `unpair` via `LockdownClient` + `UsbmuxdConnection` (`pair_device`), **Pairing File Manager** (`export_pairing_file` atomic `0600` Lockdown + `--remote` iOS 17.4+ `RPPairing`, `list_pairing_target_apps`, `push_pairing_file_to_app` via HouseArrest `/Documents` for SideStore/LiveContainer/StikDebug/Feather/Protokolle/KSign/SparseBox), and Linux `udev` rules generator (`udev_rule`).
- **AirPlay Screen Mirroring (`airplay.rs`, vendored `rsplay`)**:
  - Pure-Rust `rsplay` AirPlay receiver (`start_airplay_receiver`, `run_airplay_until_ctrl_c`) on TCP `7000`, built from `vendor/rsplay`.
  - Pipes live H.264 video (including dynamic portrait/landscape rotation) and live audio (PCM / AAC-ELD / ALAC via built-in streaming Matroska muxer) to **GStreamer (`gst-launch-1.0`, default)** with `ffplay` fallback.
  - Advertises `_airplay._tcp` and `_raop._tcp` via `avahi-publish` (when `avahi-daemon` is active on Linux), `dns-sd` (macOS/Bonjour), or automatic built-in pure-Rust `mdns-sd` fallback.

---

## 4. App & App Store Management (`litunes-apps`)

- **Device App Management**:
  - List installed apps (`list_installed_apps`: `User`, `System`, `Removable`, `All`) with sizes and `UIFileSharingEnabled` flags.
  - Install/upgrade local `.ipa` files (`install_ipa`) and uninstall apps by bundle ID (`uninstall_app`).
- **Built-in App Store Integration (`ipatool-core`)**:
  - Pure-Rust App Store search (`store_search`), authentication check/login/revoke with Apple SAP (`X-Apple-ActionSignature`) signing + 2FA (`store_auth_info`, `store_auth_login`, `store_auth_login_step`, `store_auth_revoke`), purchased apps list (`store_list_purchases`), and `.ipa` download + sinf patching (`store_download`) via `ipatool-core` — no external `ipatool` binary required.

---

## 5. iCloud Integration (`litunes-icloud`, powered by native Rust `icloud-rs`)

- **Session & Auth (`lib.rs`, `icloud-rs`)**:
  - Native Rust Apple SRP-6a + HSA2 WebSocket push 2FA bridge (automatic 2FA popup on iPhone over Wi-Fi) + SMS fallback (`login_interactive`), status check, doctor, and logout.
  - Shared private session storage (`~/.local/share/icloud-rs/sessions`, `0600`, overridable via `ICLOUD_SESSION_DIR`) — zero Python, zero `pyicloud`.
- **Storage & Find My (`lib.rs`, `location_map.rs`)**:
  - Account storage quota and per-media breakdown (`storage_info`, `fetch_icloud`).
  - Find My devices list with auto-poll for fresh battery + GPS, and remote Play Sound (`play_findmy_sound`).
  - **OpenStreetMap Reverse Geocoding & Pure-Rust Map Rendering (`location_map.rs`)**: OSM Nominatim street & house-number lookup (`reverse_geocode`) and in-memory 3×3 OSM street-level PNG map generation using the Rust `image` crate (no `imagemagick`, no temp files).
- **12 iCloud Services**:
  - Account & Storage, Find My, iCloud Drive (browse, open, download, multi-path upload, Trash delete), iCloud Photos (browse, open, download, upload, Trash delete), **Mail** (folders + messages with automatic folder ID resolution), **Notes**, Contacts (`.vcf` export), Calendar, Reminders, **Hide My Email**, **Apple Invites**, and **Doctor & Session**.

---

## 6. CLI Frontend (`apps/litunes-cli`, binary `litunes`)

Global flags: `--device <UDID>`, `--json` (machine-readable JSON envelope on stdout).

- `ui nav`
- `completions <bash|zsh|fish|elvish|powershell>` (built-in `clap_complete` shell completion generator)
- `doctor` (anonymized OS/arch, `usbmuxd`, device count, `/var/lib/lockdown` status, pairing record count, mDNS Wi-Fi count, `icloud-rs` & tool versions)
- `logs` (`--list`, `--path`, `--tail N`)
- `report` (`--note`, `--logs N`, `--out`, `--stdout` — privacy-redacted diagnostic bundle)
- `device`: `list`, `info`
- `media`: `categories`, `stats [kind]`, `init` (`--dry-run` / `--yes`, prepare a never-synced phone), `verify [category]` (read-back catalogue/file/size/cover audit), `list`, `pull`, `add` (verifies by default; `--no-verify` skips), `remove`, `app-docs` (`apps`, `ls`, `push`, `pull`, `rm`, `trash-scan`, `clean-trash`), `mount`, `pull-camera`, `metadata`, `artwork`, `clear`, `smart-plan`, `smart-send`, `browse`, `playlist` (`list`, `create`, `update`, `delete`), `qr-import`
- `service`: `battery`, `storage`, `full-info`, `date`, `springboard-preview`, `springboard-icon`, `springboard-layout`, `crashlogs`, `syslog`, `speedtest`, `power`, `firmware-list`, `backup-info`, `pair-check`, `cable`, `gallery`, `lockwatch`, `test-all`, `backup` (pure-Rust USB/Wi-Fi `mobilebackup2` with live `%` + `MB` progress and `--only <categories>` selective streaming filter), `backup-extract` (17 concrete categories including `podcasts`, `whatsapp` media attachments, and `preview-documents` + `all`, plus `--file`/`--domain`/`--relative`/`--workers`), `backup-export` (`-k/--kind <KIND>`, default `all`), `backup-diff`, `backup-search`, `backup-people`, `backup-person`, `backup-snapshot`, `backup-schedule`, `backup-files`, `backup-replace`, `backup-delete`, `backup-verify`, `firmware-status`, `firmware-download`, `firmware-apply` (built-in pure-Rust `idevice::services::restore`, `--all` parallel multi-device flash), `profiles`, `screenshot`, `set-location`, `pair`, `unpair`, `pairing-export` (`--remote`), `pairing-apps`, `pairing-push` (`--remote`), `backup-encryption`, `udev-rule`, `network` (mDNS + `avahi-browse` + TCP 62078 probe), `airplay`, `jailbreak-check`, `reveal-devmode`, `wifi-sync`
- `apps`: `list`, `install`, `uninstall`, `store-search`, `store-auth-info`, `store-auth-login`, `store-auth-revoke`, `store-download`, `store-purchases`
- `icloud`: `status`, `login`, `logout`, `storage`, `devices`, `drive-ls`, `drive-pull`, `drive-push`, `photos`, `photos-pull`, `contacts`, `calendar`, `reminders`, `reverse-geocode`, `map`, `fetch`, `play-sound`, `run`

---

## 7. Terminal UI Frontend (`apps/litunes-tui`, binary `litunes-tui`)

- **5-Tab Interactive Ratatui Workspace**: `0. Home`, `1. Media`, `2. Service`, `3. IPA / Apps`, `4. iCloud`.
- **Multi-Device & Direct Wi-Fi Sync (`litunes-core/src/wifi.rs`)**:
  - `F2` modal to switch active USB/Wi-Fi device live; automatic device loading when plugging in a phone after TUI startup (no `F2` needed) and 6-second periodic poll automatically switches USB ↔ Wi-Fi on cable plug/unplug.
  - Pure-Rust mDNS discovery (`_apple-mobdev2._tcp` via `mdns-sd` + Linux `avahi-browse` fallback), TCP `62078` `TcpProvider` with `/var/lib/lockdown` MAC/UDID matching and `InvalidHostID` fallback, and single-session process-wide `com.apple.mobile.heartbeat`.
- **Media Dual-Pane Manager (`media_manager.rs`)**:
  - Local filesystem browser (with **1 Hz auto-refresh**, 2 s copy-settle window, path-preserving cursor, and deleted-selection pruning) + device category browser, Smart Send routing with live overall progress (`SmartSendProgress`), metadata/artwork editor, bulk Camera Roll pull, and automatic USB `ifuse` mount (`/tmp/iphone-afc`) on start with lazy-unmount (`fusermount3 -uz`) on USB disconnect/exit.
  - **Open on PC (`o`):** Opens single or multiple selected Phone items directly with the user's default apps — zero-copy from `/tmp/iphone-afc` on USB, or RAM-first `tmpfs` session cache (`crates/litunes-core/src/openroot.rs`, `litunes-open-<pid>`, auto-cleaned on exit + crash stale sweep on startup) for Wi-Fi, EPUB books, Synced Photos (`Photos.sqlite` + WAL lookup), and App Documents. Queues multiple audio/video tracks via `.m3u` playlist and opens multiple images/docs via `gio open` / `xdg-open`.
  - **Multi-Select Batch Delete (`x` / `Delete`):** Deletes all selected items in one batch across Books, Synced Photos, Music, Audiobooks, Movies, Podcasts, Ringtones, and App Documents (Camera Roll is read-only from Media; delete via `4. iCloud → iCloud Photos` or on the iPhone).
  - Interactive offline `QR Import` modal (`i` in Local pane) displaying a half-block terminal QR code pointing directly to the local LAN HTTP server.
  - `Playlists` view & `PlaylistEdit` modal (`Shift+P` in Music, `n` / `e` / `x` in Playlists).
  - App Documents `.Trash` size display and `t` / `T` clean actions.
- **Service, Backup, Firmware & AirPlay Manager (`service_icloud_manager.rs`)**:
  - Live `test-all`, `speedtest`, `cable`, `gallery`, `syslog`, `crashlogs`, `jailbreak-check`, `reveal-devmode`, `wifi-sync` toggle, `lockwatch`, wallpaper/icon preview, virtual GPS modal.
  - 28-row backup menu including **🎯 Selective Streaming Backup** modal (`sms,contacts,calls,notes,calendar,safari,voicemail,whatsapp`), Messages (+ Recovered deleted SMS), Contacts (with photos), Call History, Notes, Voice Memos, WhatsApp (with media attachments), Safari bookmarks/history/open tabs, Calendar, Health, Journal, **Podcasts** (OPML/CSV/JSON), Books highlights, **Preview Documents** (PDF/PNG/Files), All Categories, **Largest Backup Files & LIKE Search**, **Replace / Delete File in Backup**, **Backup Search**, **People List**, **Person Timeline Export**, **Backup Diff**, **Hardlink-Safe Snapshot**, **systemd --user Daily Timer**, plus restore and factory reset. Auto-prompts for backup password on first category export in a session.
  - Service Device Info & Firmware shortcuts: full lockdown info + date + profiles (`f`), Lockdown/`RPPairing` export (`x`), pairing apps & HouseArrest push (`P`), Restart/Shutdown/Recovery (`R`/`S`/`B`), environment Doctor (`D`), redacted Report (`G`), and parallel multi-device IPSW flash (`A`).
  - Media Phone shortcuts: native metadata editor (`e`), cover artwork replacement (`c`), read-back verify (`V`), clear category (`C`), and first-sync library init (`I`).
  - Streaming backup & restore (pure-Rust USB & Wi-Fi `mobilebackup2` with live `%` + `MB` progress) with `RESTORE` / `ERASE` / `UPDATE` safety confirmation modals and an `e` / `E` backup encryption toggle that surfaces the verified device/`Manifest.plist` result.
  - Live AirPlay Mirror tab (`s` start/stop, `p` switch `gstreamer` / `ffplay`).
- **Persistent Session Log, Wrapped Viewer & Clipboard Copy (`log.rs`, `report.rs`)**:
  - Bounded ring buffer (2000 lines) mirrored to rotated private (`0600`) files in `~/.local/share/litunes/logs/` (last 30 runs), with `Debug` / `Info` / `Warn` / `Error` levels and source-tagged, timestamped lines.
  - `F12` / `Ctrl+L` opens the pre-wrapped full-screen log viewer (`f` follow, `l` level filter, `y` copy, `c` clear, `PgUp`/`PgDn`/`j`/`k`/`Home`/`End` scroll) with local-timezone timestamps; global `Ctrl+Y` copies the entire log to clipboard via pure-Rust `arboard` (`wl-copy` / `xclip` / `xsel` fallback).
- **Apps Manager (`apps_manager.rs`)**:
  - Installed apps filter, local `.ipa` browser & installer, in-TUI App Store Login (`L`, SAP + 2FA) / Logout (`O`), App Store search/download/install, and purchased apps list.
- **iCloud Manager (`service_icloud_manager.rs`)**:
  - In-TUI Login (`L`, SRP-6a + HSA2 push & SMS 2FA) / Logout (`O`), Find My locator + Play Sound + OSM map preview, iCloud Drive & Photos open (`Enter` via `tmpfs` cache), direct download (`d` → `~/Documents/iCloud_Drive/` & `~/Documents/iCloud_Photos/`), upload (with 1 Hz local folder auto-refresh), and Trash deletion, plus Contacts / Calendar / Reminders viewer.

---

## 8. Packaging & Cross-Platform Support

- **Arch Linux / AUR (`litunes-bin`, `icloud-rs-bin`, `PKGBUILD`, `litunes.install`)**:
  - Prebuilt AUR packages: [`litunes-bin`](https://aur.archlinux.org/packages/litunes-bin) (`yay -S litunes-bin`, pulls [`icloud-rs-bin`](https://aur.archlinux.org/packages/icloud-rs-bin) and all runtime dependencies automatically: `usbmuxd`, `fuse3`, `ffmpeg`, `xdg-utils`, `gstreamer`, `gst-libav`, `gst-plugins-base`, `gst-plugins-good`, `gst-plugins-bad-libs`, `avahi`) — zero compilation required.
  - Local source build (`PKGBUILD`): installs `litunes-tui`, `litunes`, and `bash`/`zsh`/`fish` shell completions with zero Python and size-optimized release builds (`[profile.release]`: `opt-level = "s"`, `lto = true`, `codegen-units = 1`, `strip = "symbols"`).
- **Windows (Unsupported / Community)**: Pure-Rust `idevice` over `127.0.0.1:27015` (`Apple Devices` or `AppleMobileDeviceSupport64.msi` + `Bonjour64.msi`), with built-in pure-Rust `rusbmux`/`nusb` direct USB (`usbmuxd`-free) planned/experimental as a daemonless alternative (WinUSB driver); FUSE mount is guarded cleanly on Windows. Linux is the officially developed and tested platform.
- **Vendored dependencies & license**: `vendor/rsplay`, `vendor/ifuse` (`uncor3/ifuse-rs`), and `vendor/crabapple` (`ReagentX/crabapple`) are in-tree path dependencies, all license-compatible with `GPL-3.0-or-later`; `ipatool-core` (`MIT`) and `icloud-rs` (`GPL-3.0-or-later`) are linked directly in Cargo.
- **Unit & Offline Tests**: Run `cargo test --workspace` — exercises all `litunes-*` crates, `crabapple` (23 unit + 35 doctests), `ifuse` (10 tests), and `litunes-backup` extractor/exporter helpers completely offline.
