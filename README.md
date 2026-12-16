<p align="center">
  <img src="logo_github.png" alt="LiTunes Logo" width="420" />
</p>

<h3 align="center">LiTunes – Free. Open Source. Your Apple Device, Your Rules.</h3>

# LiTunes

A Rust workspace for managing iOS devices on **Linux** over USB/Wi-Fi (`usbmuxd` / `idevice`) and iCloud, featuring a Terminal UI (`litunes-tui`), a scriptable CLI (`litunes-cli`), and modular library crates ready for a future desktop GUI. *(Windows is unsupported / community-only.)*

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
  - Switch seamlessly between multiple connected USB/Wi-Fi iOS devices (`F2` device switcher in TUI, `--udid` in CLI).
  - Automatic USB-over-Wi-Fi transport priority, direct Wi-Fi mDNS discovery (`_apple-mobdev2._tcp` via `mdns-sd` + `avahi-browse` fallback) + TCP `62078` (`TcpProvider` using `/var/lib/lockdown` pairing records, working even when stock Linux `usbmuxd` 1.1.1 does not expose Wi-Fi devices), single-session `com.apple.mobile.heartbeat`, automatic USB ↔ Wi-Fi reconnect in TUI, and Wi-Fi Sync toggle (`EnableWifiConnections` via `litunes service wifi-sync` or TUI Service).
  - Rich device dashboard for iPhone, iPad and iPod touch: model lookup through iPhone 18 / iPad Pro M5, `DeviceClass`, `ActivationState`, `HardwarePlatform` → CPU name mapping (legacy `s5l*` SoCs included), CPU architecture, and `DeveloperModeStatus`.

- **Media & Storage (`litunes-media`)**
  - Detailed device storage breakdown: Apps, Photos & Camera, Music, Books, Audiobooks, Podcasts, Ringtones, System & Free space.
  - Browse, upload, download, **open directly on PC (`o`)**, edit tags (`ffmpeg`), and batch-delete (`x`/`Delete`) tracks, audiobooks, books (EPUB/PDF catalog sync), movies, podcasts, ringtones, synced photos (streaming ATC upload + `Photos.sqlite` pull), `/DCIM`, and App `/Documents` (HouseArrest).
  - **Open on PC (`o` in TUI Phone pane):** Open one or multiple selected items with your default desktop apps — zero-copy via auto-mounted USB `/tmp/iphone-afc`, or RAM-first `tmpfs` session cache (`litunes-open-<pid>`, auto-cleaned on exit + crash sweep on startup) on Wi-Fi / Books / App Documents; queues multiple audio/video tracks via `.m3u` playlist and opens multiple images/docs via `gio open` / `xdg-open`.
  - **1 Hz Local Folder Auto-Refresh:** Both Media and iCloud Local panes automatically detect external file additions/deletions every second while preserving cursor position and pruning deleted selections.
  - **App Documents `.Trash` Cleaner:** Scan `.Trash` / `.Trashes` sizes across file-sharing apps and empty them per-app or globally (`litunes media app-docs trash-scan` / `clean-trash`, or `t` / `T` in TUI App Documents).
  - **Music Playlists (`com.apple.atc`):** List, create (`insert_playlist`), update (`update_playlist`), and delete (`delete_playlist`) Music playlists (`litunes media playlist` CLI, `Shift+P` from Music or `n`/`e`/`x` in `Media -> Playlists` in TUI) without re-transferring audio files.
  - **Camera Roll QR Import (`qr_import`):** Local Wi-Fi HTTP server (`:8080`) + direct offline terminal half-block QR code (`litunes media qr-import <files...>` CLI or `i` in TUI Local pane) with per-session token authentication for saving photos/videos directly to the editable iOS Camera Roll (no internet required).
  - **Smart Send**: automatic category routing for mixed local media folders.
  - **Mount / Unmount**: automatic USB `ifuse` mount (`/tmp/iphone-afc`) on TUI start with clean lazy-unmount (`fusermount3 -uz`) on USB disconnect or exit.

- **App Management (`litunes-apps`)**
  - List installed user/system apps with sizes and file-sharing flags; uninstall apps.
  - Browse local `.ipa` folders and install `.ipa` packages directly to the device.
  - App Store search, authentication check, `.ipa` download, purchased apps list, and download + install via `ipatool`.

- **Service, Backup & Firmware (`litunes-service`)**
  - Device info (`ideviceinfo` equivalent), battery health & cycle count, **USB cable/charger power negotiation** (signed `InstantAmperage` charge/discharge decoding, wattage/voltage, USB 2.0 vs 3.2 & MFi FastCharge indicator), live syslog stream, crash reports, provisioning profiles (pure-Rust `misagent`), screenshots (pure-Rust `screenshotr`), virtual GPS location, pairing/unpairing, Linux `udev-rule` generator, `Photos.sqlite` gallery summary, and AFC speed test.
  - **Security & Developer Tools:** 2-step **Jailbreak check** (`com.apple.afc2` + root `/bin` probe) and **Reveal Developer Mode Menu** (`com.apple.amfi.lockdown`) from both TUI and CLI (`jailbreak-check`, `reveal-devmode`).
  - **SpringBoard & Lockwatch:** Lockscreen/homescreen wallpaper preview PNG (`getWallpaperPreviewImage` without Developer Mode), live lock/unlock event watcher (`lockwatch`), SpringBoard icon layout, and app icon PNG export.
  - Incremental backups & restore (`com.apple.mobilebackup2`; uses `idevicebackup2` on USB and automatically switches to the built-in pure-Rust `mobilebackup2` client with live `%` + `MB` progress over Wi-Fi) with a verified encryption toggle (`backup-encryption` CLI or `e`/`E` in TUI; the device reply and `Manifest.plist.IsEncrypted` are checked), plus selective backup extraction (SMS/iMessage with attachments plus read/unread state and `attributedBody` decoding, Contacts + contact photos, Call History, Notes including `ZICNOTEDATA.ZDATA` gzip+protobuf decoding and image/audio attachments, Voice Memos, WhatsApp with media attachments, Safari bookmarks/history/open tabs, Calendar with recurrence/alarms/attendees/attachments, Health, Journal with photos/locations/reflections, Books annotations, and **Preview Documents** — Apple Preview PDFs/PNGs, iCloud Drive scanned documents & On My iPhone files) and readable export (VCF with embedded photo previews/CSV/JSON/TXT/ICS/HTML/XML/Markdown).
  - Full backup restore (`RESTORE` confirmation modal) and factory reset (`EraseDevice` with `ERASE` confirmation modal).
  - `ipsw.me` firmware lookup, cancellable IPSW download with SHA-1 verification, and `idevicerestore` Update / Clean Restore (`UPDATE` / `ERASE` confirmation modals).
  - **AirPlay Screen Mirroring (`rsplay`):** Pure-Rust AirPlay receiver (`Service -> AirPlay Mirror` in TUI or `litunes service airplay` in CLI) piping live H.264 video (including dynamic portrait/landscape rotation) and live audio (PCM / AAC-ELD / ALAC, Matroska-piped to `mpv` / `ffplay`) directly to `mpv` or `ffplay`. mDNS advertisement (`_airplay._tcp` & `_raop._tcp`) automatically selects `avahi-publish` (Linux), `dns-sd` (macOS or Windows with Bonjour), or the built-in pure-Rust `mdns-sd` fallback (zero external mDNS daemon required on Windows).

- **iCloud (`litunes-icloud`)**
  - Sign-in & 2FA session management (stored in a shared app-independent directory: `~/.local/share/pyicloud` on Linux or `%LOCALAPPDATA%\pyicloud` on Windows, overridable via `PYICLOUD_SESSION_DIR`).
  - Find My devices list, play sound, **OpenStreetMap Nominatim reverse geocoding** (street & house number), and 3×3 OSM street-level PNG map tile rendering (`imagemagick`).
  - iCloud Drive browsing, opening (`Enter` via `tmpfs` session cache), downloading (`d` → `~/Documents/iCloud_Drive/`), multi-select recursive upload (including custom target folder modal), and Trash deletion.
  - iCloud Photos browsing, opening (`Enter`), downloading (`d` → `~/Documents/iCloud_Photos/`), upload, and Trash deletion.
  - **iCloud PIM:** Browse Contacts (with `.vcf` export), Calendar events, and Reminders (`4. iCloud -> Contacts / Calendar / Reminders` in TUI or `litunes icloud contacts` / `calendar` / `reminders`).

### TUI Quick Keybindings

| Key | Scope | Action |
|---|---|---|
| `F2` | Global | Switch between multiple connected USB/Wi-Fi devices |
| `F12` / `Ctrl+L` | Global | Toggle full-screen wrapped log viewer (`f` follow, `l` level filter, `y` copy, `c` clear) |
| `Ctrl+Y` | Global | Copy entire session log to clipboard (`wl-copy` / `xclip` / `xsel`) |
| `Tab` / `1`–`5` | Global | Switch panels / top sections (`Home`, `Media`, `Service`, `Apps`, `iCloud`) |
| `o` | Media (Phone pane) | Open selected item(s)/album on PC (zero-copy USB mount or `tmpfs` cache; `.m3u` playlist for multiple tracks) |
| `d` | Media (Phone) / iCloud | Download selected item(s) to `~/Documents/iPhone_*` or `~/Documents/iCloud_*` |
| `x` / `Delete` | Media (Phone) / iCloud | Batch-delete selected item(s) with confirmation |
| `i` | Media (Local pane) | Start Camera Roll QR Import server & display terminal QR code |
| `Shift+P` | Media (Music) | Add selected tracks/albums/artists to a Music playlist |
| `n` / `e` / `x` | Media (Playlists) | Create, rename, or delete a Music playlist |
| `t` / `T` | Media (App Docs) | Scan `.Trash` sizes per app / empty `.Trash` across all apps |
| `e` / `E` | Service (Backup) | Enable or disable encrypted iOS backups |
| `s` / `p` | Service (AirPlay) | Start/stop AirPlay Screen Mirroring / toggle `mpv` vs `ffplay` |
| `q` / `Esc` / `F10` | Global | Close modal or quit TUI |

---

## Workspace Architecture & Future GUI Integration

The project is split into UI-independent backend crates (`crates/*`) and frontend binaries (`apps/*`):

```text
LiTunes/
├── crates/
│   ├── litunes-core/      # Shared types, device discovery, navigation sections/sidebar metadata
│   ├── litunes-media/     # AFC, iTunesDB/SQLite, Playlists, Books, Photos sync, QR Import, App .Trash, Smart Send, ffmpeg, ifuse
│   ├── litunes-service/   # Storage metrics, diagnostics, AirPlay (rsplay), syslog, backup/export/restore/erase, IPSW
│   ├── litunes-apps/      # Installation proxy, IPA install, ipatool integration
│   └── litunes-icloud/    # iCloud auth/2FA, Drive, Photos, PIM, Find My & OSM geocoding/map tile rendering
├── apps/
│   ├── litunes-cli/       # CLI frontend (JSON/human output)
│   └── litunes-tui/       # Ratatui Terminal UI (English-only UI)
├── scripts/               # Bundled Python helpers (iCloud, backup, backup export, firmware)
├── python-pyicloud/       # Custom Arch Linux PKGBUILD & prebuilt package for pyicloud
├── iphone_frida_test/     # USB protocol reverse-engineering captures & INDEX.md
├── PKGBUILD               # Arch Linux package recipe (installs litunes-tui, litunes, scripts)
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

### System Packages (Official Arch Repos)

Install the required native tools and services from the official Arch Linux repositories:

```bash
sudo pacman -S --needed \
  rust usbmuxd libimobiledevice libirecovery \
  ifuse ffmpeg imagemagick gphoto2 xdg-utils python \
  avahi mpv
```

### AUR Packages (`yay` / `paru`)

Install the iOS firmware, app installer, and App Store helpers from the AUR:

```bash
yay -S --needed idevicerestore ideviceinstaller ipatool-bin
```

- `idevicerestore` — iOS IPSW firmware updates and clean restores (`Service -> Firmware / IPSW / DFU`)
- `ideviceinstaller` — iOS `.ipa` install / uninstall / list CLI companion
- `ipatool-bin` (or `ipatool`) — App Store search, auth & `.ipa` downloads (`IPA / Apps`)

Ensure `usbmuxd` is running when connecting an iPhone via USB:

```bash
sudo systemctl enable --now usbmuxd
```

### Important: `python-pyicloud` (Do NOT Use the AUR `pyicloud` Package)

> **WARNING:** The `pyicloud` / `python-pyicloud` package currently in the AUR is outdated/incompatible and **does not work** with LiTunes (it lacks the required SRP6a + 2FA + Find My + CloudKit support from `timlaing/pyicloud` `2026.12.0` and compatible `srp`/`tinyhtml` builds).

You **must** use the Arch package provided in this repository under [`python-pyicloud/`](python-pyicloud/):

**Option A — Install the included prebuilt Arch package:**

```bash
sudo pacman -U python-pyicloud/python-pyicloud-2026.12.3-1-any.pkg.tar.zst
```

**Option B — Build and install from [`python-pyicloud/PKGBUILD`](python-pyicloud/PKGBUILD):**

```bash
cd python-pyicloud
makepkg -si
```

Runtime Python dependencies declared by `python-pyicloud/PKGBUILD`:
`python`, `python-certifi`, `python-click`, `python-cryptography`, `python-fido2`, `python-keyring`, `python-keyrings-alt`, `python-protobuf`, `python-pydantic`, `python-requests`, `python-rich`, `python-six`, `python-typer`, `python-typing_extensions`, `python-tzlocal`.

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
  - Optional helpers on Windows: `mpv` (for AirPlay Screen Mirroring), `python` + `pyicloud` (for iCloud), `ffmpeg`, and `ipatool`.
- **Release builds:** Do **not** compile published Windows/Linux release binaries with `-C target-cpu=native` (to avoid AVX-512 crashes on non-AVX-512 CPUs).
- **Virtual Drive on Windows (WinFsp note):** `ifuse 0.1.1` on crates.io currently pins `idevice = "=0.1.65"` (incompatible with `LiTunes`'s `idevice = "=0.1.68"`), so `ifuse` virtual mount and `gphoto2` Camera Roll PTP delete are cleanly guarded on Windows (use AFC browsing/download or QR Import instead). See [`iphone_frida_test/17_windows_apple_drivers/NOTES.md`](iphone_frida_test/17_windows_apple_drivers/NOTES.md) and [`iphone_frida_test/19_idescriptor_windows/NOTES.md`](iphone_frida_test/19_idescriptor_windows/NOTES.md) for driver/setup details and Windows service pitfalls.

---

## Bundled Python Helper Scripts (`scripts/`)

The repository bundles Python helper scripts directly inside [`scripts/`](scripts/):
- `scripts/litunes_icloud.py` — `pyicloud` bridge for iCloud Drive, Photos, Find My, Contacts, Calendar, and Reminders
- `scripts/litunes_backup_export.py` — selective SQLite/protobuf export from local backups (Contacts with photos, Messages with attachments + read/unread state + `attributedBody` decoding, Call History, Notes with image/audio attachments, Voice Memos, WhatsApp, Safari bookmarks/history/tabs, Calendar with `RRULE`/`VALARM`/attendees/attachments, Health, Journal with photos/locations/reflections, Books highlights)
- `scripts/litunes_backup.py` & `scripts/litunes_firmware.py` — legacy fallback helpers (device info, `mobilebackup2`, `misagent`, `screenshotr`, and IPSW catalog/download now run in pure Rust)

`litunes-icloud` and `litunes-service` automatically resolve scripts in the following order:
1. `LITUNES_ICLOUD_PY` (for `litunes_icloud.py` specifically) / `LITUNES_SCRIPTS_DIR` environment variable
2. `scripts/<name>` or `share/litunes/scripts/<name>` relative to the running executable's ancestor directories
3. `./scripts/<name>` in the current working directory
4. Workspace `scripts/<name>` (`CARGO_MANIFEST_DIR/../../scripts/<name>`)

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

### Option A — Arch Linux / Manjaro via `[molnar-repo]` (Easiest, no compilation)

Add [`molnar-repo`](https://github.com/molnari811023/arch-repo) to `/etc/pacman.conf`:

```ini
[molnar-repo]
SigLevel = Optional TrustAll
Server = https://molnari811023.github.io/arch-repo/$arch
```

Then install `litunes` and the patched `python-pyicloud` package directly with `pacman`:

```bash
sudo pacman -Sy
sudo pacman -S litunes python-pyicloud
sudo systemctl enable --now usbmuxd
litunes-tui
```

### Option B — Arch Linux Package (Prebuilt or `PKGBUILD`)

```bash
# 1. Clone the repository
git clone https://github.com/molnari811023/LiTunes.git
cd LiTunes

# 2. Install the bundled python-pyicloud package first (not the AUR one!)
sudo pacman -U python-pyicloud/python-pyicloud-2026.12.3-1-any.pkg.tar.zst

# 3a. Install the included prebuilt Arch package directly:
sudo pacman -U litunes-0.1.0-11-x86_64.pkg.tar.zst

# OR 3b. Build & install from PKGBUILD (clean build):
makepkg -Csi

# 4. Enable USB device daemon & launch
sudo systemctl enable --now usbmuxd
litunes-tui
```

### Option C — Run Directly from Source (`git clone` + `cargo`)

```bash
# 1. Clone the repository
git clone https://github.com/molnari811023/LiTunes.git
cd LiTunes

# 2. Install Arch Linux system dependencies (official repos + AUR) and the bundled python-pyicloud package
sudo pacman -S --needed rust usbmuxd libimobiledevice libirecovery ifuse ffmpeg imagemagick gphoto2 xdg-utils python avahi mpv
yay -S --needed idevicerestore ideviceinstaller ipatool-bin
sudo pacman -U python-pyicloud/python-pyicloud-2026.12.3-1-any.pkg.tar.zst
sudo systemctl enable --now usbmuxd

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
| `~/.local/share/pyicloud/` | Trusted iCloud session cookies (shared with `conky-nextgen`) | `0700` / `0600` |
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
