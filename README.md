<p align="center">
  <img src="logo_github.png" alt="LiTunes Logo" width="420" />
</p>

# LiTunes

A Rust workspace for managing iOS devices on Linux over USB (`usbmuxd` / `idevice`) and iCloud, featuring a Terminal UI (`litunes-tui`), a scriptable CLI (`litunes-cli`), and modular library crates ready for a future desktop GUI.

---

## Disclaimer & Affiliation

- **No Affiliation with Apple:** LiTunes is a completely independent open-source project. It is **not** affiliated with, endorsed by, sponsored by, or connected to Apple Inc. in any way. *iPhone*, *iOS*, *Apple Books*, *Apple TV*, and *iTunes* are trademarks of Apple Inc.
- **Work in Progress — Use at Your Own Risk:** This software is under active development and interacts with low-level USB/Wi-Fi device protocols. It is provided **"AS IS"**, without warranty or liability of any kind. The authors accept **no responsibility** for data loss, device issues, or unexpected behavior. Always keep a verified backup of important data before testing.

---

## Preview

<p align="center">
  <img src="demo.gif" alt="LiTunes TUI Demo" width="900" />
</p>

---

## Features

- **Media & Storage (`litunes-media`)**
  - Detailed device storage breakdown: Apps, Photos & Camera, Music, Books, Audiobooks, Podcasts, Ringtones, System & Free space.
  - Browse, upload, download, edit tags (`ffmpeg`), and delete tracks, audiobooks, books (EPUB/PDF catalog sync), movies, podcasts, ringtones, synced photos, `/DCIM`, and App `/Documents` (HouseArrest).
  - **Smart Send**: automatic category routing for mixed local media folders.
  - **Mount / Unmount**: `ifuse` filesystem mounting support.

- **App Management (`litunes-apps`)**
  - List installed user/system apps with sizes and file-sharing flags; uninstall apps.
  - Browse local `.ipa` folders and install `.ipa` packages directly to the device.
  - App Store search, authentication check, `.ipa` download, and download + install via `ipatool`.

- **Service, Backup & Firmware (`litunes-service`)**
  - Device info, battery health & cycle count, live syslog stream, crash reports, provisioning profiles, screenshots, virtual GPS location, pairing, and AFC speed test.
  - Incremental backups (`idevicebackup2`) with optional encryption password, plus selective category inspection/export (SMS/iMessage, Contacts, Call History, Calendar, Safari History, Notes including `ZICNOTEDATA.ZDATA` gzip+protobuf decoding, WhatsApp, Voice Memos).
  - Full backup restore (`RESTORE` confirmation modal) and factory reset (`EraseDevice` with `ERASE` confirmation modal).
  - `ipsw.me` firmware lookup, cancellable IPSW download, and `idevicerestore` Update / Clean Restore (`UPDATE` / `ERASE` confirmation modals).

- **iCloud (`litunes-icloud`)**
  - Sign-in & 2FA session management (synced between `~/.local/share/conky-nextgen/pyicloud` and `/tmp/pyicloud/$USER`).
  - Find My devices list, play sound, and map tile rendering (`imagemagick`).
  - iCloud Drive browsing, downloading & opening (`xdg-open`), multi-select recursive upload (including custom target folder modal), and Trash deletion.
  - iCloud Photos browsing, downloading & opening, upload, and Trash deletion.

---

## Workspace Architecture & Future GUI Integration

The project is split into UI-independent backend crates (`crates/*`) and frontend binaries (`apps/*`):

```text
LiTunes/
├── crates/
│   ├── litunes-core/      # Shared types, device discovery, navigation sections/sidebar metadata
│   ├── litunes-media/     # AFC, iTunesDB/SQLite, Books, Photos sync, Smart Send, ffmpeg, ifuse
│   ├── litunes-service/   # Storage metrics, diagnostics, syslog, backup/export/restore/erase, IPSW
│   ├── litunes-apps/      # Installation proxy, IPA install, ipatool integration
│   └── litunes-icloud/    # iCloud auth/2FA, Drive, Photos, Find My & map tile rendering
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
- Every backend crate (`crates/litunes-*`) returns structured, `serde`-serializable Rust types, and `litunes-cli` exposes machine-readable **JSON outputs** (`--json`), making it straightforward to connect either a native Rust GUI or a web-based desktop shell (such as Tauri).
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
  ifuse ffmpeg imagemagick gphoto2 xdg-utils python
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

> **WARNING:** The `pyicloud` / `python-pyicloud` package currently in the AUR is outdated/incompatible and **does not work** with LiTunes (it lacks the required SRP6a + 2FA + Find My + CloudKit support from `timlaing/pyicloud` `2026.11.2` and compatible `srp`/`tinyhtml` builds).

You **must** use the Arch package provided in this repository under [`python-pyicloud/`](python-pyicloud/):

**Option A — Install the included prebuilt Arch package:**

```bash
sudo pacman -U python-pyicloud/python-pyicloud-2026.11.2-1-any.pkg.tar.zst
```

**Option B — Build and install from [`python-pyicloud/PKGBUILD`](python-pyicloud/PKGBUILD):**

```bash
cd python-pyicloud
makepkg -si
```

Runtime Python dependencies declared by `python-pyicloud/PKGBUILD`:
`python`, `python-certifi`, `python-click`, `python-cryptography`, `python-fido2`, `python-keyring`, `python-keyrings-alt`, `python-protobuf`, `python-pydantic`, `python-requests`, `python-rich`, `python-six`, `python-typer`, `python-typing_extensions`, `python-tzlocal`.

---

## Windows Support (Experimental)

Because `LiTunes` uses the pure-Rust `idevice` crate, it **does not** depend on Apple's proprietary `MobileDevice.dll` or `AirTrafficHost.dll` on Windows. It only needs the signed Apple USB driver (`usbaapl64.sys`) and an active `usbmuxd` service on `127.0.0.1:27015`:

- **Recommended (Official Microsoft Store / Apple):**
  ```powershell
  winget install 9NP83LWLPZ9K   # Apple Devices (driver + Apple Mobile Device Service)
  # OR extract & install only AppleMobileDeviceSupport64.msi from iTunes64Setup.exe
  ```
- Optional helpers on Windows: `python` + `pyicloud` (for iCloud), `ffmpeg`, and `ipatool`.
- Linux-only features (`ifuse` virtual mount and `gphoto2` Camera Roll PTP delete) are cleanly guarded on Windows. See [`iphone_frida_test/17_windows_apple_drivers/NOTES.md`](iphone_frida_test/17_windows_apple_drivers/NOTES.md) for full details.

---

## Bundled Python Helper Scripts (`scripts/`)

The repository bundles the required Python helper scripts directly inside [`scripts/`](scripts/):
- `scripts/litunes_icloud.py`
- `scripts/litunes_backup.py`
- `scripts/litunes_backup_export.py`
- `scripts/litunes_firmware.py`

`litunes-icloud` and `litunes-service` automatically resolve scripts in the following order:
1. `LITUNES_ICLOUD_PY` (for `litunes_icloud.py` specifically) / `LITUNES_SCRIPTS_DIR` environment variable
2. `scripts/<name>` or `share/litunes/scripts/<name>` relative to the running executable's ancestor directories
3. `./scripts/<name>` in the current working directory
4. Workspace `scripts/<name>` (`CARGO_MANIFEST_DIR/../../scripts/<name>`)

---

## Protocol Reverse Engineering & Foundation (`rustunes` + `iphone_frida_test/`)

The core Apple AirTraffic/ATC media sync foundation (Grappa `.cig` signing, ATC plist framing, and `iTunes_Control` / `MediaLibrary` sync primitives) builds directly upon the protocol documentation and reference implementation of [**rustunes**](https://github.com/fbiba/rustunes) (see [`THIRD_PARTY_LICENSES.txt`](THIRD_PARTY_LICENSES.txt)).

Building on that foundation, the [`iphone_frida_test/`](iphone_frida_test/) directory preserves the complete USB protocol reverse-engineering notes and captures that enabled Linux-native support for Apple Books, Audiobooks, Photos sync (`.mthmb` / `PhotoLibrary.plist`), Apple TV videos, Ringtones, Podcasts, incremental `mobilebackup2`, Contacts, Wallpaper Preview, and Diagnostics:

- [`iphone_frida_test/INDEX.md`](iphone_frida_test/INDEX.md) — master index of all 18 capture sessions (`00`–`16`, including `03b`), protocol discoveries, and `NOTES.md` specifications inside each folder.
- [`iphone_frida_test/raw_frida_captures.tar.zst`](iphone_frida_test/raw_frida_captures.tar.zst) — archived raw Frida captures (`readable.log`, `events.jsonl`, `raw_plists/`, `afc_written_files/`), extractable with:
  ```bash
  tar --zstd -xf iphone_frida_test/raw_frida_captures.tar.zst
  ```

---

## Quick Start (Clone, Build & Run)

### Option A — Arch Linux Package (Prebuilt or `PKGBUILD`)

```bash
# 1. Clone the repository
git clone https://github.com/molnari811023/LiTunes.git
cd LiTunes

# 2. Install the bundled python-pyicloud package first (not the AUR one!)
sudo pacman -U python-pyicloud/python-pyicloud-2026.11.2-1-any.pkg.tar.zst

# 3a. Install the included prebuilt Arch package directly:
sudo pacman -U litunes-0.1.0-1-x86_64.pkg.tar.zst

# OR 3b. Build & install from PKGBUILD (clean build):
makepkg -Csi

# 4. Enable USB device daemon & launch
sudo systemctl enable --now usbmuxd
litunes-tui
```

### Option B — Run Directly from Source (`git clone` + `cargo`)

```bash
# 1. Clone the repository
git clone https://github.com/molnari811023/LiTunes.git
cd LiTunes

# 2. Install Arch Linux system dependencies (official repos + AUR) and the bundled python-pyicloud package
sudo pacman -S --needed rust usbmuxd libimobiledevice libirecovery ifuse ffmpeg imagemagick gphoto2 xdg-utils python
yay -S --needed idevicerestore ideviceinstaller ipatool-bin
sudo pacman -U python-pyicloud/python-pyicloud-2026.11.2-1-any.pkg.tar.zst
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

So far, hardware testing has only been possible on **iOS 27.2.1** (`iPhone16,2`). Earlier iOS / iPadOS versions are very likely to work as well thanks to the shared `usbmuxd`, `libimobiledevice`, ATC, and `mobilebackup2` protocols, though minor version-specific quirks may exist.

We are actively looking for **Linux + iOS users, testers, UI/UX designers, and contributors** to help test and grow LiTunes across:
- **Graphical UI (`apps/litunes-gui`):** A UI/UX designer or frontend developer to design and build the desktop GUI on top of the existing JSON / Rust backend engine
- Different **iPhone / iPad** models
- Different **iOS / iPadOS** versions
- Different **Linux distributions** (Arch, Debian/Ubuntu, Fedora, NixOS, etc.)

Feedback, compatibility reports, bug reports (**Issues**), and **Pull Requests** are always welcome! If something breaks or behaves differently on your device/iOS version, please open an issue with your device model, iOS version, distro, and command/TUI output.
