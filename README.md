<div align="center">
  <img src="./logo_github.png" alt="LiTunes Logo" width="240" />
  <h1>LiTunes</h1>
  <p><strong>An Open-Source Linux Alternative for Managing iPhone Media, Books, Photos, Backups, and Diagnostics</strong></p>
  <p><em>Work in Progress — CLI &amp; Protocol Backend Active | Desktop GUI (GTK / Qt + mpv) Under Design</em></p>
</div>

---

## Disclaimer & Affiliation

- **No Affiliation with Apple:** LiTunes is a completely independent open-source project. It is **not** affiliated with, endorsed by, sponsored by, or connected to Apple Inc. in any way. *iPhone*, *iOS*, *Apple Books*, *Apple TV*, and *iTunes* are trademarks of Apple Inc.
- **Work in Progress — Use at Your Own Risk:** This software is under active development and interacts with low-level USB/Wi-Fi device protocols. It is provided **"AS IS"**, without warranty or liability of any kind. The authors accept **no responsibility** for data loss, device issues, or unexpected behavior. Always keep a verified backup of important data before testing.

---

## Live-Tested Engine on iOS 27.2.1

This is **not** a theoretical prototype. Every low-level protocol documented and implemented here has been reverse-engineered and **live-tested on real hardware (`iPhone16,2` / iPhone 15 Pro Max running iOS 27.2.1, build `24B156`)**:

- **Built 100% on Open-Source Foundations:**
  - [`rustunes`](https://github.com/fbiba/rustunes) (`music-protocol` — `com.apple.atc` + Grappa `.cig` + `MediaLibrary.sqlitedb`), extended in `rustunes_patched`
  - [`libimobiledevice`](https://libimobiledevice.org/) (`idevice*`, `ideviceinstaller`, `libirecovery`, `idevicerestore`, `libimobiledevice-1.0.so.6`)
  - [`ifuse`](https://github.com/libimobiledevice/ifuse) (AFC & House Arrest FUSE mounts)
  - `gphoto2` / `libgphoto2` (PTP Camera Roll deletion)
  - `ffmpeg`, Python 3, `cryptography`, `sqlite3`, `pyicloud`, and optional [`ipatool`](https://github.com/majd/ipatool) (`download`)

---

## Current Project Status

### Working Now (CLI & Backend Layer)

1. **`rustunes_patched` (Rust CLI + Arch Linux `PKGBUILD`):**
   - **Music (`Media`):** `sync`, `push`, `pull`, `delete`, `clear`, `artwork`, `metadata`, `library`, `catalog`
   - **Apple Books (`Book`):** `books list`, `add`, `remove`, `clear`, `pull` (EPUB unpacked-directory re-zipping with `mimetype` stored first + PDF raw download)
   - **Audiobooks (`Media` + `is_audio_book`):** `books list-audiobooks`, `add-audiobook` (`.m4b`, `.m4a`, auto-transcoded `.mp3`), `remove-audiobook`
   - **Apple TV Movies (`Media` + `is_movie`):** `movies list|add|remove|pull` (`.mp4`, `.m4v`)
   - **Podcasts (`Media` + `is_podcast`):** `podcasts list|add|remove|pull` (`.mp3`, `.m4a`)
   - **Ringtones (`Ringtone` + `is_ringtone`):** `ringtones list|add|remove|pull` (`.m4r`, auto-converted `.mp3`/`.m4a`/`.wav`/`.flac`)
   - **Synced Photos (`Photo` + 65-byte `imth` v2 `.mthmb`):** `photos list|add|remove|clear` (`.jpg`, `.png`)

2. **Modular Python CLI Toolkit (run `--help` on any script for full usage):**
   - `litunes_idevice.py` — Unified safe wrapper around `idevice*` diagnostics, battery health (`BatteryData`), syslog, crashlogs, app list, SpringBoard preview, backups, and guarded power actions
   - `litunes_storage.py` — Instant per-category storage breakdown via `com.apple.disk_usage` + `com.apple.atc` `AssetMetrics`
   - `litunes_camera.py` — Camera Roll (`/DCIM`) and Synced Photos (`/PhotoData/Sync`) listing & export via AFC, plus PTP deletion via `gphoto2`
   - `litunes_apps.py` — App Manager (install/uninstall `.ipa`, App Store search/download, and `ifuse --documents` File Sharing)
   - `litunes_backup.py` — Incremental `idevicebackup2` runner + encrypted/plain backup extractor (`BackupKeyBag` PBKDF2 + AES-KeyWrap + AES-256-CBC)
   - `litunes_backup_export.py` — Offline SQLite exporter: Contacts (`.vcf` / `.csv`), Messages (`.json` / `.txt`), Call History (`.csv` / `.json`), Notes (`.txt` / `.json`)
   - `litunes_springboard.py` & `litunes_lockwatch.py` — Live homescreen/lockscreen PNG preview, app icons (`--icon`), and icon layout (`--layout`) via `com.apple.springboardservices` **without Developer Mode**, reacting to `DeviceLockStatusChanged`
   - `iphone_music_mount.py` — Virtual read-only symlink drive via `ifuse` + `MediaLibrary.sqlitedb` for direct playback in `mpv` / `VLC`
   - `litunes_icloud.py` — iCloud account, Drive, Photos, Contacts, Calendar, Reminders & Find My CLI (`pyicloud`)
   - `litunes_firmware.py` — Normal/Recovery/DFU mode detector, `api.ipsw.me` signed IPSW lister, SHA1-verified downloader, and guarded `idevicerestore`
   - `litunes_diagnose.py` — USB cable/charger power negotiation (`cable`), Wi-Fi discovery (`network`), cross-iOS `Photos.sqlite` gallery inspection (`gallery`), and AFC transfer speedtest (`speedtest`)

3. **Protocol Documentation (`iphone_frida_test/`):**
   - Detailed reverse-engineering notes (`INDEX.md` + `00`–`16/NOTES.md`) and sanitized captures covering every above flow.

### Under Development (Next Up)

- **Unified Desktop GUI (GTK or Qt / PyQt6 + `mpv`):**
  - The GUI layer is currently in design (evaluating GTK vs. Qt / PyQt6 on top of a shared Python backend).
  - UI/UX designers, layout ideas, and Python (GTK/Qt) contributors are very welcome!

---

## Call for Testers & Contributors

We are actively looking for **Linux + iOS users, testers, and contributors** to help test LiTunes across:
- Different **iPhone / iPad** models
- Different **iOS / iPadOS** versions
- Different **Linux distributions** (Arch, Debian/Ubuntu, Fedora, NixOS, etc.)

If you want to test the CLI tools, build `rustunes_patched`, share bug reports, or help design the desktop GUI (GTK/Qt + `mpv`), feel free to open an issue or reach out!

---

## Scripts & CLI Reference (Run `--help` on Any Tool)

All 12 Python scripts are standalone executables (`chmod +x`, `#!/usr/bin/env python3`) and accept `-h` / `--help` (and `-u <UDID>` where a device connection is used).

### 1. `litunes_idevice.py` — Unified `idevice*` Wrapper & Safe Diagnostics
Wraps `libimobiledevice` CLI tools alongside SpringBoard preview and backup extraction. `test-all` runs only read-only checks; power/state-changing commands require `--yes`.
```bash
./litunes_idevice.py test-all                # Run all safe read-only checks
./litunes_idevice.py battery                 # Cycle count, design/nominal mAh, health %, charger watts
./litunes_idevice.py info -q com.apple.disk_usage
./litunes_idevice.py apps                    # List installed user apps
./litunes_idevice.py syslog -n 50            # Capture 50 live syslog lines
./litunes_idevice.py crashlogs ./crash_out   # Copy crash logs (keeps on device)
./litunes_idevice.py preview -m homescreen -o /tmp/home.png
./litunes_idevice.py restart --yes           # Guarded device restart (also: shutdown, sleep)
```

### 2. `litunes_storage.py` — Instant Category Storage Breakdown
Queries `com.apple.disk_usage` plus `com.apple.atc` `AssetMetrics` (~10 ms, no sync started) for exact `_PhysicalSize`, `_PurgeableSize`, and `_Count` per category (`Application`, `Book`, `Media`, `Photo`, `Ringtone`, `Logs`, `UserData`).
```bash
./litunes_storage.py                         # Human-readable table
./litunes_storage.py --json                  # Machine-readable JSON
```

### 3. `litunes_camera.py` — Camera Roll (`/DCIM`) & Synced Photos (`/PhotoData/Sync`)
Lists and exports full-resolution HEIC/JPG/PNG/MOV files directly over AFC (`libimobiledevice-1.0.so.6`, no FUSE mount needed), and supports PTP deletion via `gphoto2`.
```bash
./litunes_camera.py list                     # List /DCIM files & sizes
./litunes_camera.py list --synced            # List /PhotoData/Sync files
./litunes_camera.py pull ./camera_export     # Export all /DCIM files
./litunes_camera.py pull ./photo.png --remote-path /DCIM/100APPLE/IMG_0008.PNG
./litunes_camera.py ptp-delete 1-3 --yes     # Delete via gphoto2 PTP (unlock screen first)
```

### 4. `litunes_apps.py` — App Manager, App Store & File Sharing (`ideviceinstaller` + `ifuse --documents`)
Lists/installs/uninstalls iOS apps, searches and downloads `.ipa` packages from the App Store (`itunes.apple.com/search` + optional `ipatool`), and inspects/transfers files inside shared `Documents/` containers (e.g., VLC).
```bash
./litunes_apps.py apps --type user --all     # List installed apps (--type system/all, --json)
./litunes_apps.py install ./MyApp.ipa        # Install or --upgrade local .ipa
./litunes_apps.py uninstall com.example.app  # Uninstall app by bundle ID
./litunes_apps.py store-search "VLC"         # Search iOS App Store
./litunes_apps.py download org.videolan.vlc-ios -o ./vlc.ipa --install  # Download & install (via ipatool)
./litunes_apps.py ls org.videolan.vlc-ios    # List files in VLC Documents
./litunes_apps.py push org.videolan.vlc-ios ./video.mp4
./litunes_apps.py pull org.videolan.vlc-ios /video.mp4 ./downloaded.mp4
```

### 5. `litunes_backup.py` — Incremental Backup Runner & Encrypted Extractor
Runs `idevicebackup2 backup` (automatically incremental after the first run) and extracts/decrypts protected SQLite databases and recordings (`BackupKeyBag` PBKDF2 + AES-KeyWrap + AES-256-CBC).
```bash
./litunes_backup.py run ./backups
./litunes_backup.py extract ./backups ./backup_extracted
./litunes_backup.py extract ./backups ./backup_extracted -c messages -p YOUR_PASS
```
Supported categories for `-c`: `all`, `messages`, `contacts`, `contacts-images`, `calls`, `voicememos`, `notes`, `whatsapp`.

### 6. `litunes_backup_export.py` — Offline Backup SQLite Exporter
Converts decrypted SQLite databases from `litunes_backup.py extract` into standard formats offline (`contacts.vcf` / `contacts.csv`, `messages.json` / `messages.txt`, `calls.csv` / `calls.json`, `notes.json` / `notes.txt`).
```bash
./litunes_backup_export.py all ./backup_extracted ./exported
./litunes_backup_export.py contacts ./backup_extracted ./exported_contacts
```

### 7. `litunes_springboard.py` — Screen Preview, App Icons & Layout (No Developer Mode Required)
Captures full-resolution (`1290x2796`) `homescreen` or `lockscreen` PNGs via `com.apple.springboardservices` (`getWallpaperPreviewImage`), exports any app's PNG icon (`getIconPNGData`), or dumps the home screen layout (`getIconState`).
```bash
./litunes_springboard.py -m homescreen -o /tmp/home.png
./litunes_springboard.py -m lockscreen -o /tmp/lock.png
./litunes_springboard.py --icon org.videolan.vlc-ios -o /tmp/vlc_icon.png
./litunes_springboard.py --layout
```

### 8. `litunes_lockwatch.py` — Live Lock-Status Preview Watcher
Observes `com.apple.springboard.DeviceLockStatusChanged` via `idevicenotificationproxy` and automatically refreshes the preview PNG whenever the iPhone is locked or unlocked.
```bash
./litunes_lockwatch.py --once -o /tmp/preview.png
./litunes_lockwatch.py -o /tmp/live_preview.png
```

### 9. `iphone_music_mount.py` — Virtual iPhone Media Drive (`ifuse`)
Mounts AFC via `ifuse` and builds a read-only symlink tree (`Category / Artist / Album / Track`) from `MediaLibrary.sqlitedb` so `mpv` or `VLC` can stream Music, Audiobooks, Podcasts, and Movies directly over USB without copying.
```bash
./iphone_music_mount.py
./iphone_music_mount.py --music-only --out-dir /tmp/iphone-music
```

### 10. `litunes_icloud.py` — iCloud Services CLI (`pyicloud`)
Integrates Apple iCloud (`storage`, Find My `devices` / `sound`, `drive-ls` / `drive-pull` / `drive-push`, `photos` / `photos-pull`, `contacts`, `calendar`, `reminders`). On `login`, asks whether to persist the trusted session cookies (`~/.local/share/litunes/pyicloud`, `chmod 700`) or keep them temporary in `/tmp` (passwords are never saved).
```bash
./litunes_icloud.py login
./litunes_icloud.py storage
./litunes_icloud.py devices
./litunes_icloud.py drive-ls
./litunes_icloud.py contacts --vcf ./icloud_contacts.vcf
./litunes_icloud.py logout
```

### 11. `litunes_firmware.py` — Device Mode Detector, `ipsw.me` Browser & `idevicerestore`
Detects Normal / Recovery / DFU modes (via `idevice_id` and `/sys/bus/usb/devices` `CPID`/`BDID`), resolves Apple marketing names, lists signed IPSWs from `api.ipsw.me`, downloads with resume + SHA1 verification, and wraps `idevicerestore` (`--yes` guarded).
```bash
./litunes_firmware.py status
./litunes_firmware.py list --signed
./litunes_firmware.py download 27.2.1 ./ipsw
./litunes_firmware.py udev-rule
```

### 12. `litunes_diagnose.py` — USB Cable, Wi-Fi Discovery, AFC Speedtest & Cross-iOS `Photos.sqlite`
Inspects USB cable/charger power negotiation, discovers Wi-Fi paired iPhones (`idevice_id -n`), benchmarks AFC USB/Wi-Fi transfer speed (`speedtest`), and reads `/PhotoData/Photos.sqlite` albums/counts across iOS 6–27+ schemas (`ZASSET` / `ZGENERICASSET`).
```bash
./litunes_diagnose.py cable
./litunes_diagnose.py network
./litunes_diagnose.py gallery
./litunes_diagnose.py speedtest --mb 16
```

---

## Arch Linux Dependencies (Per Module)

Install the core official repository packages and enable `usbmuxd`:

```bash
sudo pacman -S --needed \
  libimobiledevice libplist usbmuxd ifuse fuse3 \
  ideviceinstaller libirecovery idevicerestore \
  gphoto2 ffmpeg python python-cryptography curl
sudo systemctl enable --now usbmuxd
```

### Module-by-Module Requirements

| Module | Arch Linux Package(s) | Optional / AUR / Local |
|---|---|---|
| `litunes_idevice.py` | `libimobiledevice`, `usbmuxd` | — |
| `litunes_storage.py` | `libimobiledevice`, `libplist` | — |
| `litunes_camera.py` | `libimobiledevice`, `libplist` | `gphoto2` (only for `ptp-delete`) |
| `litunes_apps.py` | `ideviceinstaller`, `ifuse`, `fuse3`, `curl` | `ipatool-bin` (AUR, only for App Store `store-auth` / `download`) |
| `litunes_backup.py` | `libimobiledevice`, `python-cryptography` | — |
| `litunes_backup_export.py` | `python` (stdlib `sqlite3`, `csv`, `json`) | — |
| `litunes_springboard.py` | `libimobiledevice`, `libplist` | — |
| `litunes_lockwatch.py` | `libimobiledevice`, `libplist` | — |
| `iphone_music_mount.py` | `ifuse`, `fuse3`, `python` | `mpv` or `vlc` for playback |
| `litunes_icloud.py` | `python` | `python-pyicloud` (local `pkg/python-pyicloud/` or `bin/litunes-icloud`) |
| `litunes_firmware.py` | `libimobiledevice` | `libirecovery`, `idevicerestore` (only for Recovery/DFU/flashing) |
| `litunes_diagnose.py` | `libimobiledevice`, `libplist` | — |
| `rustunes` (`bin/rustunes`) | `libimobiledevice`, `usbmuxd`, `ffmpeg` | `pkg/rustunes_patched/` (`PKGBUILD` + `.pkg.tar.zst`) |

---

## Media Sync (`rustunes_patched`)

For media sync (`music`, `books`, `movies`, `podcasts`, `ringtones`, `photos`), see [`pkg/`](./pkg/) (Arch Linux `PKGBUILD` + `.pkg.tar.zst`) or copy [`bin/rustunes`](./bin/rustunes) to `~/.local/bin/`:

```bash
rustunes books list
rustunes books add ./book.epub
rustunes books pull <UUID> -o ./exported.epub
rustunes movies add ./video.mp4
rustunes podcasts add ./episode.mp3
rustunes ringtones add ./tone.m4r
rustunes photos add --album MyAlbum ./photo.jpg ./photo.png
```
