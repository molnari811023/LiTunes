<div align="center">
  <img src="./logo_github.png" alt="LiTunes Logo" width="240" />
  <h1>LiTunes</h1>
  <p><strong>An Open-Source Linux Alternative for Managing iPhone Media, Books, Photos, Backups, and Diagnostics</strong></p>
  <p><em>Work in Progress — CLI &amp; Protocol Backend Active | GTK3 + mpv GUI Under Development</em></p>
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
  - [`libimobiledevice`](https://libimobiledevice.org/) (`idevice*` CLI tools + `libimobiledevice-1.0.so.6`)
  - [`ifuse`](https://github.com/libimobiledevice/ifuse) (AFC & House Arrest FUSE mounts)
  - `gphoto2` / `libgphoto2` (PTP Camera Roll deletion)
  - `ffmpeg`, Python 3, `cryptography`, `sqlite3`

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
   - `litunes_apps.py` — App File Sharing (`ifuse --documents <bundle_id>`) for listing, pushing, and pulling files (e.g., VLC)
   - `litunes_backup.py` — Incremental `idevicebackup2` runner + encrypted/plain backup extractor (`BackupKeyBag` PBKDF2 + AES-KeyWrap + AES-256-CBC)
   - `litunes_backup_export.py` — Offline SQLite exporter: Contacts (`.vcf` / `.csv`), Messages (`.json` / `.txt`), Call History (`.csv` / `.json`), Notes (`.txt` / `.json`)
   - `litunes_springboard.py` & `litunes_lockwatch.py` — Live homescreen/lockscreen PNG preview via `com.apple.springboardservices` (`getWallpaperPreviewImage`) **without Developer Mode**, reacting to `DeviceLockStatusChanged`
   - `iphone_music_mount.py` — Virtual read-only symlink drive via `ifuse` + `MediaLibrary.sqlitedb` for direct playback in `mpv` / `VLC`

3. **Protocol Documentation (`iphone_frida_test/`):**
   - Detailed reverse-engineering notes (`INDEX.md` + `00`–`16/NOTES.md`) and sanitized captures covering every above flow.

### Under Development (Next Up)

- **Unified GTK3 + `mpv` Graphical Interface (GUI):**
  - The GUI layer is currently in design/development.
  - UI/UX designers, layout ideas, and GTK3/Python contributors are very welcome!

---

## Call for Testers & Contributors

We are actively looking for **Linux + iOS users, testers, and contributors** to help test LiTunes across:
- Different **iPhone / iPad** models
- Different **iOS / iPadOS** versions
- Different **Linux distributions** (Arch, Debian/Ubuntu, Fedora, NixOS, etc.)

If you want to test the CLI tools, build `rustunes_patched`, share bug reports, or help design the GTK3 + `mpv` interface, feel free to open an issue or reach out!

---

## Scripts & CLI Reference (Run `--help` on Any Tool)

All 9 Python scripts are standalone executables (`chmod +x`, `#!/usr/bin/env python3`) and accept `-h` / `--help` (and `-u <UDID>` where a device connection is used).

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

### 4. `litunes_apps.py` — App File Sharing (`ifuse --documents`)
Lists apps with `UIFileSharingEnabled` and inspects/transfers files inside their shared `Documents/` container (e.g., VLC).
```bash
./litunes_apps.py apps                       # List file-sharing-enabled apps (--all for all apps)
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

### 7. `litunes_springboard.py` — Screen Preview (No Developer Mode Required)
Captures full-resolution (`1290x2796`) `homescreen` or `lockscreen` PNGs via `com.apple.springboardservices` (`getWallpaperPreviewImage`).
```bash
./litunes_springboard.py -m homescreen -o /tmp/home.png
./litunes_springboard.py -m lockscreen -o /tmp/lock.png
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
