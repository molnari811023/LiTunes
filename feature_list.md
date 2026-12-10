# LiTunes Feature List

Complete feature inventory derived from the `Litunes-rust` workspace (`crates/*` and `apps/*`).

---

## 1. Core Device Discovery, Transport & Dashboard (`litunes-core`)

- **Multi-Device Discovery (`list_devices`)**: Enumerates all USB and Wi-Fi connected iOS devices via `usbmuxd`, reporting UDID, connection type, and basic device identity.
- **USB-Priority Transport & Direct Wi-Fi (`connect_provider`)**: Prefers USB over Wi-Fi when the same device is reachable on both transports; falls back to Wi-Fi TCP (`62078`) with TLS (`EnableServiceSSL: true`) and `com.apple.mobile.heartbeat` (`run_wifi_heartbeat`).
- **Device Overview (`read_device_summary`)**:
  - Model identifier to marketing name mapping up to **iPhone 17 Air** (`IPHONE_MODELS`).
  - `DeviceClass`, `ActivationState`, `HardwarePlatform` → Apple Silicon CPU name mapping (e.g. `t8130` → `Apple A17 Pro`), `CPUArchitecture`, iOS version, build version, serial number, capacity, and battery level.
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
- **Native AirTraffic / ATC Sync (`atc.rs`, `signing.rs`, `media_sync.rs`)**:
  - Pure-Rust ATC plist framing and Grappa `.cig` signing (`GrappaSigner`) for `Media` and `Ringtone` dataclasses.
  - Upload (`add_media_items`) and remove (`remove_media_items`) for Music, Audiobooks (`.m4b`, `.mp3` with `ffmpeg` conversion), Movies (`.mp4`, `.m4v`), Podcasts, and Ringtones (`.m4r`).
  - Metadata tag inspection (`inspect_local_media_tags`), metadata editing (`edit_media_item`), cover artwork updates, and category clearing (`clear_media_category`).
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
  - Unified device browser (`browse_phone_category`, `browse_app_documents`) with per-item edit/artwork/pull/remove capability flags.
- **Virtual Filesystem Mount (`mount.rs`)**:
  - `ifuse` mount/unmount with symlinks organized by Music, Audiobooks, Podcasts, Movies, Ringtones, Books, Camera, SyncedPhotos, and VoiceMemos on Linux/macOS (`mount_media`, `unmount_media`).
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
- **Pure-Rust Backup, Restore & Selective Export (`backup_firmware.rs`)**:
  - Streaming incremental/full backup (`run_backup_streaming`, `run_backup`) and full restore (`run_backup_restore_streaming`) using pure-Rust `MobileBackup2Client` (`com.apple.mobilebackup2`).
  - Backup encryption toggle (`backup_encryption` on/off with password), backup directory inspection (`inspect_backup_dir`), and factory reset (`erase_device_factory_reset` / `EraseDevice`).
  - Backup file extraction (`extract_backup`, supports encrypted backups) and selective category export (`export_backup_data` via `scripts/litunes_backup_export.py` for SMS/iMessage, Contacts, Call History, Calendar, Safari History, Notes with `ZICNOTEDATA.ZDATA` gzip+protobuf decoding, WhatsApp, Voice Memos).
- **Firmware / IPSW / DFU (`backup_firmware.rs`)**:
  - `api.ipsw.me` device catalog search (`search_ipsw_device_catalog`), signed/all firmware listing (`list_ipsw_firmwares`), firmware status (`firmware_status`), resumable cancellable IPSW download with SHA-1 verification (`download_ipsw_url_cancellable`, `firmware_download`), and `idevicerestore` Update / Clean Restore (`run_idevicerestore_streaming`, `firmware_apply`).
- **Provisioning, Developer Tools & Pairing (`backup_firmware.rs`)**:
  - Provisioning profiles listing via pure-Rust `MisagentClient` (`list_profiles`).
  - Developer Mode screenshot via pure-Rust `ScreenshotService` (`dev_screenshot`).
  - Virtual GPS location simulation (`dev_set_location`, requires Developer Mode).
  - Lockdown `pair` / `unpair` (`pair_device`) and Linux `udev` rules generator (`udev_rule`).
- **AirPlay Screen Mirroring (`airplay.rs`)**:
  - Pure-Rust `rsplay` AirPlay receiver (`start_airplay_receiver`, `run_airplay_until_ctrl_c`) on TCP `7000`.
  - Pipes live H.264 video (including dynamic portrait/landscape resolution changes) and live `f32le` PCM audio (`PipeAudioSession`) directly to `mpv` or `ffplay`.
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
  - Cross-platform session storage (`~/.local/share/litunes/pyicloud` on Linux, `%LOCALAPPDATA%\LiTunes\pyicloud` on Windows, with legacy `conky-nextgen/pyicloud` fallback).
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
- `device`: `list`, `info`
- `media`: `categories`, `list`, `pull`, `add`, `remove`, `app-docs` (`apps`, `ls`, `push`, `pull`, `rm`, `trash-scan`, `clean-trash`), `mount`, `pull-camera`, `metadata`, `artwork`, `clear`, `smart-plan`, `smart-send`, `browse`, `playlist` (`list`, `create`, `update`, `delete`), `qr-import`
- `service`: `battery`, `storage`, `full-info`, `date`, `springboard-preview`, `springboard-icon`, `springboard-layout`, `crashlogs`, `syslog`, `speedtest`, `power`, `firmware-list`, `backup-info`, `pair-check`, `cable`, `gallery`, `lockwatch`, `test-all`, `backup`, `backup-extract`, `backup-export`, `firmware-status`, `firmware-download`, `firmware-apply`, `profiles`, `screenshot`, `set-location`, `pair`, `unpair`, `backup-encryption`, `udev-rule`, `network`, `airplay`, `jailbreak-check`, `reveal-devmode`, `wifi-sync`
- `apps`: `list`, `install`, `uninstall`, `store-search`, `store-auth-info`, `store-auth-login`, `store-auth-revoke`, `store-download`, `store-purchases`
- `icloud`: `status`, `login`, `logout`, `storage`, `devices`, `drive-ls`, `drive-pull`, `drive-push`, `photos`, `photos-pull`, `contacts`, `calendar`, `reminders`, `reverse-geocode`, `map`, `fetch`, `play-sound`, `run`

---

## 7. Terminal UI Frontend (`apps/litunes-tui`, binary `litunes-tui`)

- **5-Tab Interactive Ratatui Workspace**: `0. Home`, `1. Media`, `2. Service`, `3. IPA / Apps`, `4. iCloud`.
- **Multi-Device Switcher**: `F2` modal to switch active USB/Wi-Fi device live.
- **Media Dual-Pane Manager (`media_manager.rs`)**:
  - Local filesystem browser + device category browser, Smart Send routing, metadata/artwork editor, bulk Camera Roll pull, `ifuse` mount/unmount.
  - Interactive `QR Import` modal (`i` in Local pane) displaying a half-block terminal QR code.
  - `Playlists` view & `PlaylistEdit` modal (`Shift+P` in Music, `n` / `e` / `x` in Playlists).
  - App Documents `.Trash` size display and `t` / `T` clean actions.
- **Service, Backup, Firmware & AirPlay Manager (`service_icloud_manager.rs`)**:
  - Live `test-all`, `speedtest`, `cable`, `gallery`, `syslog`, `crashlogs`, `jailbreak-check`, `reveal-devmode`, `wifi-sync` toggle, `lockwatch`, wallpaper/icon preview, virtual GPS modal.
  - Streaming backup & restore with `RESTORE` / `ERASE` / `UPDATE` safety confirmation modals and `e` / `E` backup encryption toggle.
  - Live AirPlay Mirror tab (`s` start/stop, `p` switch `mpv` / `ffplay`).
- **Apps Manager (`apps_manager.rs`)**:
  - Installed apps filter, local `.ipa` browser & installer, App Store search/auth/download/install, purchased apps list.
- **iCloud Manager (`service_icloud_manager.rs`)**:
  - 2FA login flow, Find My locator + Play Sound + OSM map preview, iCloud Drive & Photos upload/download/Trash, Contacts / Calendar / Reminders viewer.

---

## 8. Packaging & Cross-Platform Support

- **Arch Linux (`PKGBUILD`, `litunes.install`, `python-pyicloud/`)**: Installs `litunes-tui`, `litunes`, bundled `scripts/*.py`, and documents the required local `python-pyicloud` package.
- **Windows (Experimental)**: Pure-Rust `idevice` over `127.0.0.1:27015` (`Apple Devices` or `AppleMobileDeviceSupport64.msi` + `Bonjour64.msi`); `ifuse` virtual mount and `gphoto2` PTP delete are guarded cleanly on Windows.
