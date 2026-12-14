# LiTunes Feature List

Complete feature inventory derived from the `Litunes-rust` workspace (`crates/*` and `apps/*`).

> **Maintenance note (2026-12-11):** the inventory now covers the 2026-12 media/backup work (first-sync `init`, cover normalization, read-back verification, TUI log bar, verified encryption, expanded backup export). It has grown large enough that the next step should be splitting it — e.g. `docs/features/` per crate, or an index plus one file per section — so §2 and §3 do not keep growing without bound.

---

## 1. Core Device Discovery, Transport & Dashboard (`litunes-core`)

- **Multi-Device Discovery (`list_devices`)**: Enumerates all USB and Wi-Fi connected iOS devices via `usbmuxd`, reporting UDID, connection type, and basic device identity.
- **USB-Priority Transport & Direct Wi-Fi (`connect_provider`)**: Prefers USB over Wi-Fi when the same device is reachable on both transports; falls back to Wi-Fi TCP (`62078`) with TLS (`EnableServiceSSL: true`) and `com.apple.mobile.heartbeat` (`run_wifi_heartbeat`).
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
    - `4. iCloud`: `Account & Storage (2FA)`, `Find My / Locator`, `iCloud Drive`, `iCloud Photos`, `Contacts / Calendar / Reminders`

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
  - Upload (`add_media_items`) and remove (`remove_media_items`) for Music, Audiobooks (`.m4b`, `.mp3` with `ffmpeg` conversion), Movies (`.mp4`, `.m4v`), Podcasts, and Ringtones (`.m4r`).
  - Uploads select/normalize cover art through `cover.rs`, reuse one cover ID for identical images, and report per item whether a cover was present, converted, or skipped (with the reason).
  - Metadata tag inspection (`inspect_local_media_tags`), metadata editing (`edit_media_item`), cover artwork updates, and category clearing (`clear_media_category`).
  - Progress callbacks (`add_media_items_with_progress`, `MediaAddProgress`) and an optional read-back verification (`add_media_items_with_options`) keep the CLI/TUI informed and honest about what the phone actually stored.
- **Read-Back Verification (`verify.rs`)**:
  - `verify_written_items` polls `MediaLibrary.sqlitedb` after `SyncFinished` (the phone may still be committing) and checks catalogue-row presence, AFC file presence, byte size and cover registration for each PID just sent; `audit_media_category` audits every item of an existing category once.
  - Exposed as `litunes media verify [category]`; `media add` verifies by default and exits with code `3` when an item is missing/mismatched, while `--no-verify` skips the read-back.
- **Music Playlists (`playlists.rs`)**:
  - List playlists and their ordered tracks (`list_playlists`) from `MediaLibrary.sqlitedb`.
  - Metadata-only ATC sync (`insert_playlist`, `update_playlist`, `delete_playlist`) to create, rename/reorder, or delete Music playlists without re-transferring audio files.
- **Apple Books (`books/`, `books_photos.rs`)**:
  - EPUB & PDF parsing (`epub.rs`, `pdf.rs`), `/Books/Books.plist` catalog management (`plist_catalog.rs`).
  - List, upload (`add_books` / `add_books_with_overrides`), export (`pull_book` — re-packs unpacked `/Books/<UUID>.epub/` directories with `mimetype` stored first), remove (`remove_books`), and clear (`clear_books`).
- **Synced Photos (`photos_sync.rs`, `books_photos.rs`)**:
  - List synced albums and assets (`list_photos`), pull photos (`pull_photo`), upload JPG/PNG into albums with `PhotoLibrary.plist` + `imth` v2 `.mthmb` (`+65 B` footer) wrapping (`add_photos`, `wrap_imth_v2`), remove (`remove_photos`), and clear (`clear_photos`).
- **Camera Roll (`/DCIM`) (`afc_io.rs`)**:
  - List `/DCIM` files (`list_dcim`), pull individual files (`pull_afc_file`) or bulk-download all Camera Roll / Synced Photos (`pull_dcim_all`), and delete Camera Roll items via `gphoto2` PTP (`remove_dcim_gphoto2`, Linux/macOS).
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
- **Virtual Filesystem Mount (`mount.rs`)**:
  - `ifuse` mount/unmount with symlinks organized by Music, Audiobooks, Podcasts, Movies, Ringtones, Books, Camera, and SyncedPhotos on Linux/macOS (`mount_media`, `unmount_media`).
  - Audio copied into the mount gets its cover normalized/embedded as an attached picture, with a `cover.<ext>` sidecar where only an artwork file exists, and unique symlinks avoid collisions between same-named tracks.
  - Voice Memos are backup-only on iOS 26+ (`backup-extract -c voicememos`); the old AFC `/Recordings` path is no longer mounted because it produced an empty, misleading folder.
  - Cleanly guarded on Windows (`ifuse 0.1.1` pins `idevice = "=0.1.65"`, incompatible with `idevice = "=0.1.68"`).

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
- **Backup, Restore & Selective Export (`backup_firmware.rs`)**:
  - Streaming incremental/full backup (`run_backup_streaming`, `run_backup`) and full restore (`run_backup_restore_streaming`). Backup prefers `idevicebackup2` in a child process (the reference implementation, needed for the locked-device passcode prompt) and falls back to the pure-Rust `MobileBackup2Client` (`com.apple.mobilebackup2`) when the tool is not installed.
  - Backup encryption toggle (`backup_encryption` on/off with password) driven through `idevicebackup2` (its exit code reflects the device reply, unlike the fire-and-forget `idevice` helper) and additionally verified against `Manifest.plist.IsEncrypted`; backup directory inspection (`inspect_backup_dir`) and factory reset (`erase_device_factory_reset` / `EraseDevice`).
  - Backup file extraction (`extract_backup`, supports encrypted backups) with a structured `--json` manifest (`categories[]` → `present`, `files[]` with size/SHA-256, `records`, `warnings`) and selective category export (`export_backup_data` via `scripts/litunes_backup_export.py` for SMS/iMessage with attachments, read/unread state (`is_read`/`date_read`, `[unread]` marker) and `attributedBody` decoding, Contacts with photos, Call History, Notes with `ZICNOTEDATA.ZDATA` gzip+protobuf decoding **and image/audio attachments** (resolved via `ZMEDIA → ZIDENTIFIER` under `Accounts/*/Media/`), Voice Memos, WhatsApp, Safari bookmarks/history/open tabs, Calendar (`.ics` + `events.json/csv`, with `RRULE`, `VALARM`, `EXDATE`, URLs, notes, attendees and file attachments), Health (CSV + Apple Health XML), Journal (with photo attachments, GPS/place locations, and reflection prompts), and Books highlights).
  - **Encrypted incremental backup works on a locked phone (2026-12-12, real device):** `run_backup_streaming` now runs libimobiledevice's `idevicebackup2 [-u UDID] backup [--full] <dir>` as a child process when the tool is on `PATH`, because the reference implementation handles the locked-device passcode prompt correctly. Verified with the phone locked at start: `ok: true`, `exit=0`, `Backup Successful.`, `SnapshotState=finished`, `IsFullBackup=false` — iOS shows the normal device passcode prompt (no Face ID) and the run continues after the passcode is entered. The earlier `MBErrorDomain/102` → `/104` (`Error saving/uploading properties to snapshot … Operation not permitted`) and `MBErrorDomain/208` (`Cannot fetch BackupAgent:BackupPassword from keychain while device is locked`) failures came from the pure-Rust `mobilebackup2` client, which remains as a fallback for hosts without libimobiledevice (it works with the phone unlocked; locked start is still to be solved there). Also note: iOS backups **exclude synced music** (`MediaDomain` has no `iTunes_Control/Music` objects), so music is never part of the backup and must be re-synced from the host library.
- **Firmware / IPSW / DFU (`backup_firmware.rs`)**:
  - `api.ipsw.me` device catalog search (`search_ipsw_device_catalog`), signed/all firmware listing (`list_ipsw_firmwares`), firmware status (`firmware_status`), resumable cancellable IPSW download with SHA-1 verification (`download_ipsw_url_cancellable`, `firmware_download`), and `idevicerestore` Update / Clean Restore (`run_idevicerestore_streaming`, `firmware_apply`).
- **Provisioning, Developer Tools & Pairing (`backup_firmware.rs`)**:
  - Provisioning profiles listing via pure-Rust `MisagentClient` (`list_profiles`).
  - Developer Mode screenshot via pure-Rust `ScreenshotService` (`dev_screenshot`).
  - Virtual GPS location simulation (`dev_set_location`, requires Developer Mode).
  - Lockdown `pair` / `unpair` (`pair_device`) and Linux `udev` rules generator (`udev_rule`).
- **AirPlay Screen Mirroring (`airplay.rs`, vendored `rsplay`)**:
  - Pure-Rust `rsplay` AirPlay receiver (`start_airplay_receiver`, `run_airplay_until_ctrl_c`) on TCP `7000`, built from the in-tree `vendor/rsplay` path dependency.
  - Pipes live H.264 video (including dynamic portrait/landscape resolution changes) directly to `mpv` or `ffplay`.
  - Audio covers all three iOS codecs: `f32le` PCM goes straight to the player, while **AAC-ELD** (the codec iOS Screen Mirroring actually sends) and **ALAC** are wrapped in a minimal streaming Matroska container (one cluster per packet) by the built-in muxer — no extra crates, and both `mpv` and `ffplay` decode it. This fixes the previous silent-audio bug where every non-PCM packet was dropped.
  - Advertises `_airplay._tcp` and `_raop._tcp` via `avahi-publish` (Linux), `dns-sd` (macOS/Bonjour), or built-in pure-Rust `mdns-sd`.

---

## 4. App & App Store Management (`litunes-apps`)

- **Device App Management**:
  - List installed apps (`list_installed_apps`: `User`, `System`, `Removable`, `All`) with sizes and `UIFileSharingEnabled` flags.
  - Install/upgrade local `.ipa` files (`install_ipa`) and uninstall apps by bundle ID (`uninstall_app`).
- **App Store Integration (`ipatool`)**:
  - Search the iOS App Store (`store_search`), check/login/revoke Apple App Store auth (`store_auth_info`, `store_auth_login`, `store_auth_revoke`), list purchased apps (`store_list_purchases`), and download (optionally auto-install) `.ipa` packages (`store_download`).

---

## 5. iCloud Integration (`litunes-icloud`)

- **Session & Auth (`lib.rs`, `scripts/litunes_icloud.py`)**:
  - Interactive sign-in with 2FA prompt (`login_interactive`), status check, and logout.
  - Cross-platform shared session storage (`~/.local/share/pyicloud` on Linux, `%LOCALAPPDATA%\pyicloud` on Windows, overridable via `PYICLOUD_SESSION_DIR`).
- **Storage & Find My (`lib.rs`, `location_map.rs`)**:
  - Account storage quota and per-media breakdown (`storage_info`, `fetch_icloud`).
  - Find My devices list, battery/location status, and remote Play Sound (`play_findmy_sound`).
  - **OpenStreetMap Reverse Geocoding & Map Rendering (`location_map.rs`)**: OSM Nominatim street & house-number lookup (`reverse_geocode`) and 3×3 OSM street-level PNG map generation (`build_iphone_map` using `imagemagick`).
- **iCloud Drive & iCloud Photos**:
  - iCloud Drive directory listing (`drive_list`), download (`drive_download`), recursive/multi-path upload (`drive_push_paths`), and Trash deletion (`drive_delete`).
  - iCloud Photos listing (`photos_list`), download (`photo_download`), upload (`photos_push_paths`), and Trash deletion (`photo_delete`).
- **iCloud PIM (`run_subcommand`)**:
  - Contacts listing (with `.vcf` export), upcoming Calendar events, and Reminders.

---

## 6. CLI Frontend (`apps/litunes-cli`, binary `litunes`)

Global flags: `--udid <UDID>`, `--json` (machine-readable JSON envelope on stdout).

- `ui nav`
- `doctor` (anonymized OS/arch, `usbmuxd`, device count, `/var/lib/lockdown` status, pairing record count, mDNS Wi-Fi count, `pyicloud` & tool versions)
- `logs` (`--list`, `--path`, `--tail N`)
- `report` (`--note`, `--logs N`, `--out`, `--stdout` — privacy-redacted diagnostic bundle)
- `device`: `list`, `info`
- `media`: `categories`, `stats [kind]`, `init` (`--dry-run` / `--yes`, prepare a never-synced phone), `verify [category]` (read-back catalogue/file/size/cover audit), `list`, `pull`, `add` (verifies by default; `--no-verify` skips), `remove`, `app-docs` (`apps`, `ls`, `push`, `pull`, `rm`, `trash-scan`, `clean-trash`), `mount`, `pull-camera`, `metadata`, `artwork`, `clear`, `smart-plan`, `smart-send`, `browse`, `playlist` (`list`, `create`, `update`, `delete`), `qr-import`
- `service`: `battery`, `storage`, `full-info`, `date`, `springboard-preview`, `springboard-icon`, `springboard-layout`, `crashlogs`, `syslog`, `speedtest`, `power`, `firmware-list`, `backup-info`, `pair-check`, `cable`, `gallery`, `lockwatch`, `test-all`, `backup` (USB `idevicebackup2` + Wi-Fi pure-Rust `mobilebackup2` with live `%` + `MB` progress), `backup-extract` (16 concrete categories including `whatsapp` media attachments and `preview-documents` + `all`), `backup-export` (`-k/--kind <KIND>`, default `all`), `firmware-status`, `firmware-download`, `firmware-apply`, `profiles`, `screenshot`, `set-location`, `pair`, `unpair`, `backup-encryption`, `udev-rule`, `network` (mDNS + `avahi-browse` + TCP 62078 probe), `airplay`, `jailbreak-check`, `reveal-devmode`, `wifi-sync`
- `apps`: `list`, `install`, `uninstall`, `store-search`, `store-auth-info`, `store-auth-login`, `store-auth-revoke`, `store-download`, `store-purchases`
- `icloud`: `status`, `login`, `logout`, `storage`, `devices`, `drive-ls`, `drive-pull`, `drive-push`, `photos`, `photos-pull`, `contacts`, `calendar`, `reminders`, `reverse-geocode`, `map`, `fetch`, `play-sound`, `run`

---

## 7. Terminal UI Frontend (`apps/litunes-tui`, binary `litunes-tui`)

- **5-Tab Interactive Ratatui Workspace**: `0. Home`, `1. Media`, `2. Service`, `3. IPA / Apps`, `4. iCloud`.
- **Multi-Device & Direct Wi-Fi Sync (`litunes-core/src/wifi.rs`)**:
  - `F2` modal to switch active USB/Wi-Fi device live; 6-second periodic poll automatically switches USB ↔ Wi-Fi on cable plug/unplug.
  - Pure-Rust mDNS discovery (`_apple-mobdev2._tcp` via `mdns-sd` + Linux `avahi-browse` fallback), TCP `62078` `TcpProvider` with `/var/lib/lockdown` MAC/UDID matching and `InvalidHostID` fallback, and single-session process-wide `com.apple.mobile.heartbeat`.
- **Media Dual-Pane Manager (`media_manager.rs`)**:
  - Local filesystem browser (with **1 Hz auto-refresh**, 2 s copy-settle window, path-preserving cursor, and deleted-selection pruning) + device category browser, Smart Send routing with live overall progress (`SmartSendProgress`), metadata/artwork editor, bulk Camera Roll pull, and automatic USB `ifuse` mount (`/tmp/iphone-afc`) on start with lazy-unmount (`fusermount3 -uz`) on USB disconnect/exit.
  - **Open on PC (`o`):** Opens single or multiple selected Phone items directly with the user's default apps — zero-copy from `/tmp/iphone-afc` on USB, or RAM-first `tmpfs` session cache (`crates/litunes-core/src/openroot.rs`, `litunes-open-<pid>`, auto-cleaned on exit + crash stale sweep on startup) for Wi-Fi, EPUB books, Synced Photos (`Photos.sqlite` + WAL lookup), and App Documents. Queues multiple audio/video tracks via `.m3u` playlist and opens multiple images/docs via `gio open` / `xdg-open`.
  - **Multi-Select Batch Delete (`x` / `Delete`):** Deletes all selected items in one batch across Books, Synced Photos, Music, Audiobooks, Movies, Podcasts, Ringtones, App Documents, and Camera Roll.
  - Interactive offline `QR Import` modal (`i` in Local pane) displaying a half-block terminal QR code pointing directly to the local LAN HTTP server.
  - `Playlists` view & `PlaylistEdit` modal (`Shift+P` in Music, `n` / `e` / `x` in Playlists).
  - App Documents `.Trash` size display and `t` / `T` clean actions.
- **Service, Backup, Firmware & AirPlay Manager (`service_icloud_manager.rs`)**:
  - Live `test-all`, `speedtest`, `cable`, `gallery`, `syslog`, `crashlogs`, `jailbreak-check`, `reveal-devmode`, `wifi-sync` toggle, `lockwatch`, wallpaper/icon preview, virtual GPS modal.
  - 18-row backup menu: Messages, Contacts (with photos), Call History, Notes, Voice Memos, WhatsApp (with media attachments), Safari bookmarks/history/open tabs, Calendar, Health, Journal, Books highlights, **Preview Documents** (PDF/PNG/Files), plus All Categories, restore and factory reset. Auto-prompts for backup password on first category export in a session.
  - Streaming backup & restore (USB `idevicebackup2` + Wi-Fi pure-Rust `mobilebackup2` with live `%` + `MB` progress) with `RESTORE` / `ERASE` / `UPDATE` safety confirmation modals and an `e` / `E` backup encryption toggle that surfaces the verified device/`Manifest.plist` result.
  - Live AirPlay Mirror tab (`s` start/stop, `p` switch `mpv` / `ffplay`).
- **Persistent Session Log, Wrapped Viewer & Clipboard Copy (`log.rs`, `report.rs`)**:
  - Bounded ring buffer (2000 lines) mirrored to rotated private (`0600`) files in `~/.local/share/litunes/logs/` (last 30 runs), with `Debug` / `Info` / `Warn` / `Error` levels and source-tagged, timestamped lines.
  - `F12` / `Ctrl+L` opens the pre-wrapped full-screen log viewer (`f` follow, `l` level filter, `y` copy, `c` clear, `PgUp`/`PgDn`/`j`/`k`/`Home`/`End` scroll); global `Ctrl+Y` copies the entire log to clipboard (`wl-copy` / `xclip` / `xsel`).
- **Apps Manager (`apps_manager.rs`)**:
  - Installed apps filter, local `.ipa` browser & installer, App Store search/auth/download/install, purchased apps list.
- **iCloud Manager (`service_icloud_manager.rs`)**:
  - 2FA login flow, Find My locator + Play Sound + OSM map preview, iCloud Drive & Photos open (`Enter` via `tmpfs` cache), direct download (`d` → `~/Documents/iCloud_Drive/` & `~/Documents/iCloud_Photos/`), upload (with 1 Hz local folder auto-refresh), and Trash deletion, plus Contacts / Calendar / Reminders viewer.

---

## 8. Packaging & Cross-Platform Support

- **Arch Linux (`PKGBUILD`, `litunes.install`, `python-pyicloud/`)**: Installs `litunes-tui`, `litunes`, bundled `scripts/*.py`, and documents the required local `python-pyicloud` package.
- **Windows (Experimental, planned)**: Pure-Rust `idevice` over `127.0.0.1:27015` (`Apple Devices` or `AppleMobileDeviceSupport64.msi` + `Bonjour64.msi`); `ifuse` virtual mount and `gphoto2` PTP delete are guarded cleanly on Windows. **Windows support is planned but not fully tested:** LiTunes is maintained by a single developer and real-device testing has so far been done on Linux, so some Windows paths may be untested or rough. **Linux is the recommended platform for now**; Windows users should verify every result and keep a backup. **Windows testers are welcome — issues, bug reports and pull requests are appreciated.**
- **Vendored dependencies & license**: `vendor/rsplay` is an in-tree path dependency, license-compatible with the project’s `GPL-3.0-or-later`; the only extra media dependency is the pure-Rust `image` crate (JPEG/PNG/GIF/BMP/TIFF) used as the cover-normalization fallback when `ffmpeg` is absent.
- **Offline regression tests (`scripts/test_litunes_backup_export.py`)**: Synthetic SQLite fixtures exercise both the extractor and the exporter without a device — real iOS 27 Safari `bookmarks` tabs schema (plus the legacy `tabs` table), Books annotation joins, Journal photos/locations/reflections, contact photos (HEIC + embedded JPEG), SMS/iMessage attachment copying, path-traversal protection, and Notes image/audio attachment resolution. Run with `python3 -m unittest discover -s scripts -p 'test_*.py'`.
