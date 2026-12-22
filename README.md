<p align="center">
  <img src="logo_github.png" alt="LiTunes Logo" width="420" />
</p>

<h3 align="center">LiTunes – Free. Open Source. Your Apple Device, Your Rules.</h3>

# LiTunes

A Rust workspace for managing iOS devices on **Linux** over USB/Wi-Fi (`usbmuxd` / built-in `rusbmux` / `idevice`) and iCloud, featuring a Terminal UI (`litunes-tui`), a scriptable CLI (`litunes-cli`), and modular library crates ready for a future desktop GUI. *(Windows is unsupported / community-only.)*

---

## Disclaimer & Affiliation

- **No Affiliation with Apple:** LiTunes is a completely independent open-source project. It is **not** affiliated with, endorsed by, sponsored by, or connected to Apple Inc. in any way. *iPhone*, *iOS*, *Apple Books*, *Apple TV*, and *iTunes* are trademarks of Apple Inc.
- **Work in Progress — Use at Your Own Risk:** This software is under active development and interacts with low-level USB/Wi-Fi device protocols. It is provided **"AS IS"**, without warranty or liability of any kind. The authors accept **no responsibility** for data loss, device issues, or unexpected behavior. Always keep a verified backup of important data before testing.
- **Platform Support — Linux Only (Windows: Unsupported / Community):** LiTunes is officially developed and tested on **Linux** by a single maintainer on a single test device. Windows `#[cfg(windows)]` code remains in the tree for community contributors, but Windows is **unsupported and untested** (no guarantees). Community issues and pull requests are welcome.

---

## Preview

<p align="center">
  <img src="demo.gif" alt="LiTunes TUI Demo" width="900" />
</p>

---

## Features

- **Multi-Device & Transport (`litunes-core`)**
  - Switch seamlessly between multiple connected USB/Wi-Fi iOS devices (`F2` device switcher in TUI, `--device` in CLI).
  - **Pure-Rust Direct USB Fallback (`rusbmux/nusb`):** Uses `usbmuxd.service` when running (avoiding USB conflicts), and automatically falls back to built-in direct USB (`rusbmux` library mode) with automatic pairing-record management when no `usbmuxd` daemon is running.
  - Automatic USB-over-Wi-Fi transport priority, direct Wi-Fi mDNS discovery (`_apple-mobdev2._tcp` via `mdns-sd` + `avahi-browse` fallback) + TCP `62078` (`TcpProvider` using `/var/lib/lockdown` pairing records, working even when stock Linux `usbmuxd` 1.1.1 does not expose Wi-Fi devices), single-session `com.apple.mobile.heartbeat`, automatic USB ↔ Wi-Fi reconnect in TUI, and Wi-Fi Sync toggle (`EnableWifiConnections` via `litunes service wifi-sync` or TUI Service).
  - Rich device dashboard for iPhone, iPad and iPod touch: model lookup through iPhone 18 / iPad Pro M5, `DeviceClass`, `ActivationState`, `HardwarePlatform` → CPU name mapping (legacy `s5l*` SoCs included), CPU architecture, and `DeveloperModeStatus`.

- **Media & Storage (`litunes-media`)**
  - Detailed device storage breakdown: Apps, Photos & Camera, Music, Books, Audiobooks, Podcasts, Ringtones, System & Free space.
  - Browse, upload, download, **open directly on PC (`o`)**, edit audio tags & cover art natively in Rust (`lofty` for MP3/M4A/M4B/FLAC/OGG + `image` cover normalization; `ffmpeg` for video), and batch-delete (`x`/`Delete`) tracks, audiobooks, books (EPUB/PDF + automatic pure-Rust `ebook` conversion from DRM-free `MOBI`/`AZW`/`AZW3`/`FB2`/`CBZ`/`TXT` → `EPUB`), movies, podcasts, ringtones, synced photos (streaming ATC upload with automatic pure-Rust JPEG conversion for `WebP`/`BMP`/`GIF`/`TIFF` + `Photos.sqlite` pull), `/DCIM`, and App `/Documents` (HouseArrest).
  - **Open on PC (`o` in TUI Phone pane):** Open one or multiple selected items with your default desktop apps — zero-copy via auto-mounted USB `/tmp/iphone-afc`, or RAM-first `tmpfs` session cache (`litunes-open-<pid>`, auto-cleaned on exit + crash sweep on startup) on Wi-Fi / Books / App Documents; queues multiple audio/video tracks via `.m3u` playlist and opens multiple images/docs via `gio open` / `xdg-open`.
  - **1 Hz Local Folder Auto-Refresh:** Both Media and iCloud Local panes automatically detect external file additions/deletions every second while preserving cursor position and pruning deleted selections.
  - **App Documents `.Trash` Cleaner:** Scan `.Trash` / `.Trashes` sizes across file-sharing apps and empty them per-app or globally (`litunes media app-docs trash-scan` / `clean-trash`, or `t` / `T` in TUI App Documents).
  - **Music Playlists (`com.apple.atc`):** List, create (`insert_playlist`), update (`update_playlist`), and delete (`delete_playlist`) Music playlists (`litunes media playlist` CLI, `Shift+P` from Music or `n`/`e`/`x` in `Media -> Playlists` in TUI) without re-transferring audio files.
  - **Camera Roll QR Import (`qr_import`):** Local Wi-Fi HTTP server (`:8080`) + direct offline terminal half-block QR code (`litunes media qr-import <files...>` CLI or `i` in TUI Local pane) with per-session token authentication for saving photos/videos directly to the editable iOS Camera Roll (no internet required).
  - **Smart Send**: automatic category routing for mixed local media folders, including MKV/MOV/AVI/WebM → Apple TV MP4 conversion, WebP/BMP/GIF/TIFF → Synced Photos (pure-Rust JPEG), and MOBI/AZW/AZW3/FB2/CBZ/TXT → Apple Books EPUB.
  - **Mount / Unmount**: built-in pure-Rust FUSE3 (`ifuse` library) USB mount (`/tmp/iphone-afc`) on TUI start with clean unmount on USB disconnect or exit (no external `ifuse` binary required).
  - **iOS Apple TV Smart Video Converter (`anything -> MP4`)**: 3-tier `ffprobe`/`ffmpeg` pipeline on upload (instant passthrough/remux with `-c copy -movflags +faststart` + `-tag:v hvc1` for H.264/HEVC, audio-only AAC transcode, or full H.264 `yuv420p` transcode).

- **App Management (`litunes-apps`)**
  - List installed user/system apps with sizes and file-sharing flags; uninstall apps.
  - Browse local `.ipa` folders and install `.ipa` packages directly to the device.
  - App Store search, authentication (with Apple SAP `X-Apple-ActionSignature` signing + 2FA, directly in TUI via `L` / `O` and CLI), purchased apps list, `.ipa` download, and download + install via **built-in `ipatool-core`** (no external `ipatool` binary required).

- **Service, Backup & Firmware (`litunes-service` & `litunes-backup`)**
  - Device info (`ideviceinfo` equivalent), battery health & cycle count, **USB cable/charger power negotiation** (signed `InstantAmperage` charge/discharge decoding, wattage/voltage, USB 2.0 vs 3.2 & MFi FastCharge indicator), live syslog stream, crash reports, provisioning profiles (pure-Rust `misagent`), screenshots (pure-Rust `screenshotr`), virtual GPS location (pure-Rust `LocationSimulationService`), pure-Rust Lockdown pairing/unpairing, Linux `udev-rule` generator, `Photos.sqlite` gallery summary, and AFC speed test.
  - **Security & Developer Tools:** 2-step **Jailbreak check** (`com.apple.afc2` + root `/bin` probe) and **Reveal Developer Mode Menu** (`com.apple.amfi.lockdown`) from both TUI and CLI (`jailbreak-check`, `reveal-devmode`).
  - **SpringBoard & Lockwatch:** Lockscreen/homescreen wallpaper preview PNG (`getWallpaperPreviewImage` without Developer Mode), live lock/unlock event watcher (`lockwatch`), SpringBoard icon layout, and app icon PNG export.
  - **Pure-Rust Incremental & Selective Streaming Backups, Decryption, Diff/Search/People, History & 15-Category Export (`crabapple` + `litunes-backup`):** USB & Wi-Fi `com.apple.mobilebackup2` (with auto-renewing Wi-Fi `assertion_agent` keep-awake, iTunes `Info.plist` generation, live `%` + `MB` progress, `syncCancelRequest` handling, verified encryption toggle), **selective streaming backup** (`--only sms,contacts,calls,notes,calendar,safari,voicemail,whatsapp`), hardlink-safe point-in-time snapshots (`backup-snapshot`) & `systemd --user` scheduler (`backup-schedule`), `Manifest.db` diff (`backup-diff`), unified search (`backup-search`), merged People timelines (`backup-people`/`backup-person`), custom `--file`/`--domain`/`--relative` + multi-threaded `--workers` extraction, CSV formula-injection protection, and offline readable export (VCF with embedded photo previews, CSV, JSON, TXT, ICS, HTML, XML, OPML, Markdown) for SMS/iMessage (with `attributedBody` decoding, attachments & deleted/orphaned message recovery), Contacts + photos, Call History, Notes (`NoteStoreProto` + image/audio attachments), Voice Memos, WhatsApp + media, Safari bookmarks/history/open tabs, Calendar (recurrence/alarms/attendees/attachments), Health, Journal (photos/locations/reflections), Podcasts (OPML + CSV + JSON), Books annotations, and Preview Documents — zero Python.
  - Full backup restore (`RESTORE` confirmation modal) and factory reset (`EraseDevice` with `ERASE` confirmation modal).
  - **Pairing File Manager:** Atomic `0600` Lockdown & iOS 17.4+ Remote Pairing (`--remote` `RPPairing`) export (`pairing-export`), installed sideload/debug app discovery (`pairing-apps`), and 1-command HouseArrest `/Documents` delivery (`pairing-push`).
  - Pure-Rust Linux sysfs Recovery/DFU/WTF detection, `ipsw.me` firmware lookup, cancellable IPSW download with SHA-1 verification, and **built-in pure-Rust IPSW Update / Clean Restore** via `idevice::services::restore` (`full` feature set, no external `idevicerestore` binary needed; supports `--all` parallel multi-device flash and TUI `UPDATE` / `ERASE` confirmation modals).
  - **AirPlay Screen Mirroring (`rsplay`):** Pure-Rust AirPlay receiver (`Service -> AirPlay Mirror` in TUI or `litunes service airplay` in CLI) piping live H.264 video (including dynamic portrait/landscape rotation) and live audio (PCM / AAC-ELD / ALAC) directly to **GStreamer (`gst-launch-1.0`, default)** with `ffplay` fallback. mDNS advertisement (`_airplay._tcp` & `_raop._tcp`) automatically checks for an active `avahi-daemon` (Linux) or `dns-sd` (macOS/Windows) and seamlessly falls back to the built-in pure-Rust `mdns-sd` daemon when inactive.

- **iCloud (`litunes-icloud`, powered by native Rust [`icloud-rs`](https://github.com/molnari811023/icloud-rs))**
  - **Zero Python / zero `pyicloud`:** Built-in Apple SRP-6a + HSA2 WebSocket push 2FA bridge (automatic 2FA popup on iPhone over Wi-Fi) + SMS fallback. Shared trusted session storage in `~/.local/share/icloud-rs/sessions` (`0600`, overridable via `ICLOUD_SESSION_DIR`).
  - **12 dedicated TUI panels:** Account & Storage, Find My, Drive, Photos, Mail, Notes, Contacts, Calendar, Reminders, Hide My Email, Apple Invites, and Doctor & Session.
  - Find My devices list (auto-poll for fresh battery + GPS), play sound, **OpenStreetMap Nominatim reverse geocoding** (street & house number), and pure-Rust 3×3 OSM street-level PNG map tile rendering (`image` crate, no `imagemagick`).
  - iCloud Drive browsing, opening (`Enter` via `tmpfs` session cache), downloading (`d` → `~/Documents/iCloud_Drive/`), multi-select recursive upload, and Trash deletion.
  - iCloud Photos browsing, opening (`Enter`), downloading (`d` → `~/Documents/iCloud_Photos/`), upload, and Trash deletion.
  - Full Mail, Notes, Contacts (`.vcf` export), Calendar, Reminders, Hide My Email, and Apple Invites integration.

### TUI Quick Keybindings

| Key | Scope | Action |
|---|---|---|
| `F2` | Global | Switch between multiple connected USB/Wi-Fi devices |
| `F12` / `Ctrl+L` / `` ` `` | Global | Toggle full-screen wrapped log viewer (`f` follow, `l` level filter, `y` copy, `c` clear) |
| `Ctrl+Y` | Global | Copy entire session log to clipboard (built-in pure-Rust `arboard`, with CLI fallback) |
| `Tab` / `0`–`4` | Global | Switch panels / top sections (`0` Home, `1` Media, `2` Service, `3` Apps, `4` iCloud) |
| `v` / `[` / `]` | Media / iCloud | Switch Local ↔ Phone/iCloud pane / switch Sidebar ↔ Content focus |
| `Space` / `a` | Media / iCloud | Toggle item selection / select all |
| `s` | Media (Local pane) | Start Smart Send for selected local files/folders |
| `o` | Media (Phone pane) | Open selected item(s)/album on PC (zero-copy USB mount or `tmpfs` cache; `.m3u` playlist for multiple tracks) |
| `e` / `c` | Media (Phone pane) | Edit media metadata tags (`e`) or replace cover artwork (`c`) |
| `V` / `C` / `I` | Media | Read-back verify (`V`), clear category (`C`), or first-sync library init (`I`) |
| `d` | Media (Phone) / iCloud | Download selected item(s) to `~/Documents/iPhone_*` or `~/Documents/iCloud_*` |
| `u` / `s` | iCloud (Local pane) | Upload selected local files/folders to iCloud Drive or iCloud Photos |
| `x` / `Delete` | Media / Apps / iCloud | Batch-delete selected item(s) or uninstall app with confirmation |
| `i` | Media (Local pane) | Start Camera Roll QR Import server & display terminal QR code |
| `Shift+P` | Media (Music) | Add selected tracks/albums/artists to a Music playlist |
| `n` / `e` / `x` | Media (Playlists) | Create, rename, or delete a Music playlist |
| `t` / `T` | Media (App Docs) | Scan `.Trash` sizes per app / empty `.Trash` across all apps |
| `p` / `u` / `w` / `d` | Service (Device Info) | Pair / Unpair / Toggle Wi-Fi Sync / Reveal Developer Mode |
| `f` / `x` / `P` | Service (Device Info) | Full Lockdown info+date+profiles (`f`) / export pairing file (`x`) / pairing apps & push (`P`) |
| `R` / `S` / `B` | Service (Device Info) | Restart (`R`), Shutdown (`S`), or Enter Recovery (`B`) with confirmation |
| `D` / `G` | Service | Run environment Doctor (`D`) / save redacted diagnostic Report (`G`) |
| `p` / `e` / `E` / `m` | Service (Backup) | Set backup password / enable or disable encrypted backups / quick backup (28-item menu incl. Largest Files, Replace/Delete, Search, People, Diff, Snapshot, Schedule) |
| `f` / `d` / `y` / `u` / `e` / `A` | Service (Firmware) | Search model / download IPSW / copy URL (`y`) / Update, Erase restore, or Multi-Device parallel flash (`A`) |
| `s` / `p` | Service (AirPlay) | Start/stop AirPlay Screen Mirroring / toggle `gstreamer` vs `ffplay` |
| `/` / `d` / `i` / `f` | Apps (Store / Installed) | Search App Store / download / download+install `.ipa` / filter installed apps |
| `p` | iCloud (Find My) | Play Find My sound on selected device |
| `L` / `O` (or `l` / `o`) | Apps / iCloud | Sign in (SAP / HSA2 push & SMS 2FA) or sign out directly inside TUI |
| `q` / `Esc` / `F10` | Global | Close modal or quit TUI |

---

## Workspace Architecture & Future GUI Integration

The project is split into UI-independent backend crates (`crates/*`) and frontend binaries (`apps/*`):

```text
LiTunes/
├── crates/
│   ├── litunes-core/      # Shared types, device discovery, navigation sections/sidebar metadata
│   ├── litunes-media/     # AFC, iTunesDB/SQLite, Playlists, Books, Photos sync, QR Import, App .Trash, Smart Send, ffmpeg, built-in ifuse
│   ├── litunes-service/   # Storage metrics, diagnostics, AirPlay (rsplay), syslog, pure-Rust backup/pair/location/IPSW
│   ├── litunes-backup/    # Pure-Rust encrypted/plain backup extractor (crabapple), diff/search/people & 15-category exporter
│   ├── litunes-apps/      # Installation proxy, IPA install, built-in ipatool-core App Store integration
│   └── litunes-icloud/    # Native Rust iCloud client (icloud-rs), 12 services & pure-Rust OSM map tile rendering
├── apps/
│   ├── litunes-cli/       # CLI frontend (JSON/human output)
│   └── litunes-tui/       # Ratatui Terminal UI (English-only UI)
├── vendor/
│   ├── crabapple/         # Pure-Rust encrypted iOS backup decryption (GPL-3.0-or-later)
│   ├── ifuse/             # Embedded FUSE3 AFC mounting (GPL-3.0-or-later)
│   └── rsplay/            # Pure-Rust AirPlay Screen Mirroring receiver
├── iphone_frida_test/     # USB protocol reverse-engineering captures & INDEX.md
├── PKGBUILD               # Arch Linux package recipe (installs litunes-tui, litunes & shell completions; 0 Python)
└── litunes.install        # Post-install notice (Disclaimer & usbmuxd reminder)
```

### Adding a GUI Frontend (`apps/litunes-gui`)

The core engine powering `litunes-tui` and `litunes-cli` is **already GUI-ready**:
- The main backend APIs return structured, `serde`-serializable Rust types, and `litunes-cli` exposes clean human output by default plus machine-readable **JSON envelopes** (`--json`), making it straightforward to connect either a native Rust GUI or a web-based desktop shell (such as Tauri). Prefer `--json` for IPC.
- To add a native Rust GUI:
  1. Create a new crate under `apps/litunes-gui` (e.g. using `egui`, `iced`, `slint`, `gtk4-rs`, or `tauri`) and add it to `[workspace].members` in `Cargo.toml`.
  2. Call the exact same async functions in `litunes-media`, `litunes-service`, `litunes-apps`, `litunes-icloud`, and `litunes-core` that `litunes-tui` and `litunes-cli` use (or invoke `litunes-cli --json` for IPC-based frontends).
  3. All background progress/streaming functions accept `tokio` channels or atomic cancellation flags (`Arc<AtomicBool>`), making them straightforward to bind to GUI event loops.

### Localization (`i18n`) Strategy

- `litunes-tui` is intentionally **English-only** to keep terminal rendering clean, compact, and consistent.
- To support translations cleanly in the future GUI without coupling backend crates to UI languages:
  - Keep `crates/litunes-*` returning **structured data, typed enums, and error variants** rather than hardcoded UI prose wherever possible.
  - Introduce a lightweight `litunes-i18n` crate (or module inside `apps/litunes-gui`) using typed message keys (for example `fluent` / `fluent-templates` or `rust-i18n`).
  - Map `litunes_core::Section` and `SidebarItem` IDs (`SidebarItem.id`) to translated labels in the GUI layer while leaving `Section::label()` / `SidebarItem.label` as the canonical English fallback for TUI/CLI.

---

## Arch Linux Dependencies

LiTunes has a **native Rust core** with **zero Python and zero Electron** (`libimobiledevice`, `libirecovery`, `idevicerestore`, `ifuse`, `ipatool-bin`, `ideviceinstaller`, `python`, `python-pyicloud`, `imagemagick`, and `mpv` are all replaced by built-in Rust crates, and `usbmuxd` itself has a built-in pure-Rust `rusbmux` direct-USB fallback). Standard OS media/system helpers (`ffmpeg`, `gstreamer`, `fuse3`, `xdg-utils`, `avahi`, `gphoto2`) are used at runtime where appropriate.

### Runtime Dependencies (installed automatically by `litunes-bin` / `PKGBUILD`)

```bash
sudo pacman -S --needed usbmuxd fuse3 ffmpeg xdg-utils \
  gstreamer gst-libav gst-plugins-base gst-plugins-good gst-plugins-bad-libs \
  avahi gphoto2
```

- `icloud-rs-bin` (AUR) — standalone native Rust iCloud CLI (`icloud-rs`, pulled automatically as a dependency of `litunes-bin` and used by `litunes icloud run` passthrough)
- `usbmuxd` — Linux USB daemon for shared multi-process iOS access (if not running, LiTunes automatically uses its built-in pure-Rust `rusbmux/nusb` direct USB backend)
- `fuse3` — kernel FUSE support for built-in `ifuse` mounting
- `ffmpeg` — audio/video transcoding (`anything -> MP4` for Apple TV, ringtones) and `ffplay` fallback for AirPlay Mirroring
- `xdg-utils` — open files on PC with default desktop applications
- `gstreamer`, `gst-libav`, `gst-plugins-base`, `gst-plugins-good`, `gst-plugins-bad-libs` — default AirPlay Screen Mirroring player (`gst-launch-1.0`, including `h264parse` from `gst-plugins-bad-libs`)
- `avahi` — system mDNS advertisement for AirPlay (pure-Rust `mdns-sd` fallback is built-in when `avahi-daemon` is inactive)
- `gphoto2` — Camera Roll (`/DCIM`) PTP deletion

If you use the system `usbmuxd` daemon (it is udev/socket-activated and has no `[Install]` section), start it with:

```bash
sudo systemctl start usbmuxd.service
```

---

## Windows Support (Unsupported / Community)

> **Status — Unsupported / Community:** LiTunes is officially **Linux-only**.
> Windows `#[cfg(windows)]` compatibility paths remain in the repository so
> community contributors can build and test on Windows, but I develop and test
> solo on Linux with a single test device — Windows is **not supported or tested**.
> Community pull requests and test reports are always welcome.

Because `LiTunes` uses the pure-Rust `idevice` crate, it **does not** depend on Apple's proprietary `MobileDevice.dll` or `AirTrafficHost.dll` on Windows. It only needs the signed Apple USB driver (`usbaapl64.sys`) and an active `usbmuxd` service on `127.0.0.1:27015` (choose **either** Option A **or** Option B — installing both causes a port `27015` conflict until reboot):

- **Option A — USB-only (Microsoft Store):**
  ```powershell
  winget install 9NP83LWLPZ9K   # Apple Devices (usbaapl64.sys + AppleMobileDeviceProcess.exe on 27015)
  ```
- **Option B — USB + Wi-Fi + Bonjour (`dns-sd`):**
  - Extract & install `AppleMobileDeviceSupport64.msi` from `iTunes64Setup.exe`, plus `Bonjour64.msi` (optional `dns-sd` mDNS responder).
- **AirPlay mDNS on Windows (No `avahi`):**
  - Windows does not have `avahi-publish`; `LiTunes` automatically falls back to `dns-sd` (if `Bonjour64.msi` is installed) or its **built-in pure-Rust `mdns-sd` daemon** (`_airplay._tcp` & `_raop._tcp`), so AirPlay Screen Mirroring works even with Option A (without Bonjour).
- **Windows Firewall & Helpers:**
  - If your Wi-Fi / Hotspot network is set to `Public`, allow incoming TCP `7000` (AirPlay Mirroring), UDP `5353` (mDNS for `mdns-sd`), and TCP `8080` (Camera Roll QR Import), or switch the network profile to `Private`.
  - Optional helpers on Windows: `gstreamer` (for AirPlay Screen Mirroring) and `ffmpeg`.
- **Release builds:** Do **not** compile published Windows/Linux release binaries with `-C target-cpu=native` (to avoid AVX-512 crashes on non-AVX-512 CPUs).
- **Virtual Drive on Windows (WinFsp note):** `ifuse 0.1.1` on crates.io currently pins `idevice = "=0.1.65"` (incompatible with `LiTunes`'s `idevice = "=0.1.68"`), so `ifuse` virtual mount and `gphoto2` Camera Roll PTP delete are cleanly guarded on Windows (use AFC browsing/download or QR Import instead). See [`iphone_frida_test/17_windows_apple_drivers/NOTES.md`](iphone_frida_test/17_windows_apple_drivers/NOTES.md) and [`iphone_frida_test/19_idescriptor_windows/NOTES.md`](iphone_frida_test/19_idescriptor_windows/NOTES.md) for driver/setup details and Windows service pitfalls.

---

## Protocol Reverse Engineering & Foundation (`rustunes` + `iphone_frida_test/`)

The core Apple AirTraffic/ATC media sync foundation (Grappa `.cig` signing, ATC plist framing, and `iTunes_Control` / `MediaLibrary` sync primitives) builds directly upon the protocol documentation and reference implementation of [**rustunes**](https://github.com/fbiba/rustunes) (see [`THIRD_PARTY_LICENSES.txt`](THIRD_PARTY_LICENSES.txt)).

Building on that foundation, the [`iphone_frida_test/`](iphone_frida_test/) directory preserves the complete USB protocol reverse-engineering notes and captures that enabled Linux-native support for Apple Books, Audiobooks, Photos sync (`.mthmb` / `PhotoLibrary.plist`), Apple TV videos, Ringtones, Podcasts, incremental `mobilebackup2`, Contacts, Wallpaper Preview, and Diagnostics, plus follow-up research notes for playlists, Windows drivers/services, AirPlay, and `0.2.0` planning:

- [`iphone_frida_test/INDEX.md`](iphone_frida_test/INDEX.md) — master index of capture sessions (`00`–`16`, including `03b`) and follow-up research notes (`17`–`21`), protocol discoveries, and `NOTES.md` specifications inside each folder.
- [`iphone_frida_test/raw_frida_captures.tar.zst`](iphone_frida_test/raw_frida_captures.tar.zst) — archived raw Frida captures (`readable.log`, `events.jsonl`, `raw_plists/`, `afc_written_files/`), extractable with:
  ```bash
  tar --zstd -xf iphone_frida_test/raw_frida_captures.tar.zst
  ```

---

## Quick Start (Install, Build & Run)

### Option A — Arch Linux / Manjaro via AUR (Easiest, prebuilt, no compilation)

Install [`litunes-bin`](https://aur.archlinux.org/packages/litunes-bin) directly from the AUR (automatically pulls [`icloud-rs-bin`](https://aur.archlinux.org/packages/icloud-rs-bin) and all runtime packages):

```bash
yay -S litunes-bin      # or: paru -S litunes-bin
sudo systemctl start usbmuxd.service   # optional; built-in rusbmux works without a daemon too
litunes-tui
```

### Option B — Arch Linux Package (Build locally from `PKGBUILD`)

```bash
# 1. Clone the repository
git clone https://github.com/molnari811023/LiTunes.git
cd LiTunes

# 2. Build & install from PKGBUILD (clean build)
makepkg -Csi

# 3. Start USB device daemon (optional; built-in rusbmux works daemonless too) & launch
sudo systemctl start usbmuxd.service
litunes-tui
```

### Option C — Run Directly from Source (`git clone` + `cargo`)

```bash
# 1. Clone the repository
git clone https://github.com/molnari811023/LiTunes.git
cd LiTunes

# 2. Install Arch Linux system dependencies (+ rust)
sudo pacman -S --needed rust usbmuxd fuse3 ffmpeg xdg-utils \
  gstreamer gst-libav gst-plugins-base gst-plugins-good gst-plugins-bad-libs \
  avahi gphoto2
# And install icloud-rs-bin from AUR if you also want the standalone `icloud-rs` CLI:
yay -S --needed icloud-rs-bin
sudo systemctl start usbmuxd.service   # optional; built-in rusbmux works without a daemon too

# 3. Build all crates and apps (or run directly)
cargo build --workspace --release

# 4. Launch the Terminal UI (connect your iPhone via USB & tap "Trust" if prompted)
cargo run --release -p litunes-tui

# Or use the CLI
cargo run --release -p litunes-cli -- --help

# Run unit tests
cargo test --workspace
```

> Note: `litunes-service` includes a live network test (`live_ipsw_start_and_immediate_cancel`) marked `#[ignore]`; run `cargo test -p litunes-service -- --ignored` only when online.

---

## Call for Testers & Contributors

So far, I develop and test LiTunes solo with only **one test device**. Earlier iOS / iPadOS versions are likely to work thanks to the shared `usbmuxd`, `libimobiledevice`, ATC, and `mobilebackup2` protocols, though untested models and iOS versions may have quirks.

We are actively looking for **Linux + iOS users, testers, UI/UX designers, and contributors** to help test and grow LiTunes across:
- **Graphical UI (`apps/litunes-gui`):** A UI/UX designer or frontend developer to design and build the desktop GUI on top of the existing JSON / Rust backend engine
- Different **iPhone / iPad** models
- Different **iOS / iPadOS** versions
- Different **Linux distributions** (Arch, Debian/Ubuntu, Fedora, NixOS, etc.)

Feedback, compatibility reports, bug reports (**Issues**), and **Pull Requests** are always welcome! If something breaks or behaves differently on your device/iOS version, please open an issue with your device model, iOS version, distro, and command/TUI output.

---

## Where LiTunes Stores Data

| Path | Purpose | Permissions |
|------|---------|-------------|
| `~/.local/share/litunes/logs/` | Rotated TUI session logs (last 30 runs) | `0700` / `0600` |
| `~/.local/share/litunes/reports/` | Privacy-redacted diagnostic reports (`litunes report`) | `0700` / `0600` |
| `~/.config/litunes/icloud.json` | Saved Apple ID (no plaintext password) | `0600` |
| `~/.local/share/icloud-rs/sessions/` | Trusted native Rust iCloud sessions (`icloud-rs`) | `0700` / `0600` |
| `~/Dokumentumok/iPhone_Backup/` (or `~/Documents/iPhone_Backup/`) | Local iOS device backups | user default |
| `/var/lib/lockdown/<UDID>.plist` | System `usbmuxd` pairing records (read-only by LiTunes for Wi-Fi Sync) | system |

## Reporting a Problem

Run one command to generate a privacy-redacted bug report (automatically strips `$HOME`, username, hostname, email, UDID, MAC, non-loopback IP, and serial number):

```bash
litunes report --note "Short description of what happened"
# or print directly to copy into a GitHub issue:
litunes report --stdout
```

You can also inspect persistent session logs directly:

```bash
litunes logs --list
litunes logs --tail 80
```

---

## Known Issues / Quirks

- **QR Camera Roll Import browser tab caching (e.g. Brave / Safari on iOS):** When sending multiple photo/video batches consecutively over Wi-Fi, some iOS browsers (such as Brave) may reactivate the previously opened tab instead of reloading it immediately. If you still see images from a previous batch, pull/tap **Reload** in the browser (or scan the newly generated `/?v=<timestamp>` QR URL).

---

## License

Licensed under the **GNU General Public License v3.0 or later (`GPL-3.0-or-later`)** — see [`LICENSE`](LICENSE).
