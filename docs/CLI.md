---
title: "LiTunes Manual"
subtitle: "CLI reference and practical examples for litunes 0.3.1"
author: "LiTunes Project"
date: "2026-12-22"
lang: en
---

# LiTunes Manual

**Version covered:** `litunes 0.3.1` (CLI)  
**Platform:** Linux (official), Windows (unsupported / community)  
**Audience:** users of the `litunes` command line tool

LiTunes is an independent open-source iOS device manager written in Rust. It talks to
iPhone/iPad over USB or Wi-Fi using `usbmuxd` and the `idevice` crates, and it can also
work with iCloud. The project ships two frontends:

- `litunes` — scriptable CLI, human-readable or JSON output (`--json`)
- `litunes-tui` — full-screen terminal UI

This manual focuses on the CLI. Every command shown here can be copied into a shell.
Examples use `$` for the prompt and `/path/to/...` for placeholders.

> **Disclaimer:** LiTunes is not affiliated with Apple. iPhone, iOS, Apple Books,
> Apple TV and iTunes are trademarks of Apple Inc. The tool is a work in progress:
> keep a backup of important data and read the warnings in the "Safety" section
> before running destructive commands.

---

## Table of contents

1. [Before you start](#before-you-start)
2. [Core concepts](#core-concepts)
3. [Device discovery and overview](#device-discovery-and-overview)
4. [Media: music, books, photos, apps' files](#media-music-books-photos-apps-files)
5. [Service: diagnostics, backup, firmware, AirPlay](#service-diagnostics-backup-firmware-airplay)
6. [Apps and the App Store](#apps-and-the-app-store)
7. [iCloud](#icloud)
8. [Scripting with JSON output](#scripting-with-json-output)
9. [TUI quick reference](#tui-quick-reference)
10. [Troubleshooting and FAQ](#troubleshooting-and-faq)
11. [Command index](#command-index)
12. [Safety checklist](#safety-checklist)

---

## Before you start

### Requirements

- An iPhone/iPad paired with the computer ("Trust This Computer")
- Core built-in pure-Rust capabilities (no external binaries required):
  - **USB transport:** uses `usbmuxd.service` when running, or automatically falls back to built-in direct USB (`rusbmux/nusb`) when no daemon is running
  - **FUSE mounting:** built-in pure-Rust FUSE3 (`ifuse` library, only needs the `fuse3` system package)
  - **Firmware restore:** built-in pure-Rust `idevice::services::restore` (no external `idevicerestore` binary needed)
  - **App Store:** built-in `ipatool-core` (no external `ipatool` binary needed)
  - **iCloud & Maps:** built-in `icloud-rs` + pure-Rust `image` crate (no Python, no `pyicloud`, no `imagemagick`)
- Runtime packages (all installed automatically by `litunes-bin` from the AUR):
  - `icloud-rs-bin` (AUR) — standalone native Rust iCloud CLI (used by `litunes icloud run` passthrough)
  - `fuse3` — kernel FUSE support for built-in `media mount`
  - `ffmpeg` (`ffmpeg` / `ffprobe` / `ffplay`) — audio/video conversion, artwork, media tags, and AirPlay `ffplay` fallback
  - `xdg-utils` — open files on PC with default desktop applications
  - `usbmuxd` — shared Linux USB daemon (start with `sudo systemctl start usbmuxd.service`; it is socket/udev-activated and has no `[Install]` section; if inactive, built-in `rusbmux` takes over)
  - `gstreamer`, `gst-libav`, `gst-plugins-base`, `gst-plugins-good`, `gst-plugins-bad-libs` — default AirPlay Screen Mirroring player (`gst-launch-1.0`, `h264parse` lives in `gst-plugins-bad-libs`)
  - `avahi` — system mDNS advertisement for AirPlay (pure-Rust `mdns-sd` fallback is built-in)

On Arch Linux:

```bash
yay -S litunes-bin    # pulls icloud-rs-bin and all runtime packages automatically
sudo systemctl start usbmuxd.service   # optional; built-in rusbmux works daemonless too
```

### Install LiTunes

Install from the AUR (`yay -S litunes-bin` / `paru -S litunes-bin`), a GitHub release tarball, or build locally from source (`cargo build --workspace --release` or `makepkg -Csi`). Zero Python packages are required.

### Verify the installation

```bash
$ litunes --version
litunes 0.3.2

$ litunes --help
```

If `litunes` is not on `PATH`, run it from the build directory:

```bash
$ cargo run --release -p litunes-cli -- --help
```

### Pairing

Connect the iPhone with a cable, unlock it, and tap **Trust** when prompted.
Then verify the pairing:

```bash
$ litunes service pair-check
$ litunes service pair      # pair explicitly if needed
```

If a command fails with a permission/USB error on Linux, install the udev rule:

```bash
$ litunes service udev-rule | sudo tee /etc/udev/rules.d/39-litunes.rules
$ sudo udevadm control --reload-rules
$ sudo udevadm trigger
```

Log out and back in, then reconnect the device.

---

## Core concepts

### Command structure

```text
litunes [GLOBAL OPTIONS] <COMMAND> [SUBCOMMAND] [OPTIONS] [ARGUMENTS]
```

Top-level commands & modules:

| Command / Module | Purpose |
|---|---|
| `ui` | Navigation layout (the same tree as the TUI) |
| `device` | Discovery and device overview |
| `media` | Music, audiobooks, books, movies, podcasts, ringtones, photos, app documents |
| `service` | Diagnostics, battery, backup, firmware, pairing, AirPlay |
| `apps` | Installed apps, `.ipa` install, built-in App Store (`ipatool-core`) |
| `icloud` | iCloud account, Drive, Photos, Contacts/Calendar/Reminders, Find My |
| `doctor` | Anonymized environment, dependency & Wi-Fi diagnostics (works without a device) |
| `logs` | Inspect rotated persistent session logs (`~/.local/share/litunes/logs/`) |
| `report` | Generate a privacy-redacted diagnostic bundle for GitHub issues |
| `completions` | Generate shell completion scripts (`bash`, `zsh`, `fish`, `elvish`, `powershell`) |

### Global options

| Option | Meaning |
|---|---|
| `--device <UDID>` | Target a specific device. Defaults to the first connected iPhone. |
| `--json` | Machine-readable output instead of human text. |
| `-h`, `--help` | Help for the current command. |
| `-V`, `--version` | Print the version. |

`--json` is a global flag and works in any position (before the module, between module and subcommand, or at the end):

```bash
$ litunes --json device list
$ litunes device --json list
$ litunes device list --json
```

Both produce the same envelope:

```json
{
  "schema": "litunes.device.list",
  "ok": true,
  "data": [ { "udid": "<UDID>", "device_id": 1, "transport": "usb" } ]
}
```

### Selecting a device

When only one device is connected, you can omit `--device`.
With multiple devices, copy the UDID from `device list` and pass it explicitly:

```bash
$ litunes device list
$ litunes --device <UDID> device info
```

### Placeholders used in this manual

| Placeholder | Meaning |
|---|---|
| `<UDID>` | Device identifier, e.g. `00008130-001679E9340A001C` |
| `<PID>` | Media item ID shown by `media list` (music/audiobook/movie/podcast/ringtone) |
| `<UUID>` | Book/photo identifier shown by `media list book` or `media list photo` |
| `<BUNDLE_ID>` | App identifier, e.g. `org.videolan.vlc-ios` |
| `<PATH>` | A path on the device or on your computer (context tells which) |

---

## Device discovery and overview

### List connected devices

```bash
$ litunes device list
```

USB and Wi-Fi devices are both listed. The transport is shown as `usb` or `network`.

### Device overview

```bash
$ litunes device info
```

Includes model name (mapped up to recent iPhones), product type, iOS version,
build, serial, CPU (e.g. `Apple A17 Pro`), activation state, Wi-Fi MAC address
and Developer Mode status.

### Navigation tree

```bash
$ litunes ui nav
```

Prints the five top-level sections (`Home`, `Media`, `Service`, `Apps`, `iCloud`)
and their sidebar items. Useful when writing documentation or a GUI frontend.

### Raw lockdown properties

```bash
$ litunes service full-info
```

This is the equivalent of `ideviceinfo`: all lockdownd keys reported by the device.

---

## Media: music, books, photos, apps' files

### Supported categories

```bash
$ litunes media categories
```

| Kind | CLI value | Typical content |
|---|---|---|
| Music | `music` | `.mp3`, `.m4a`, `.aac`, `.wav`, `.alac` |
| Audiobooks | `audiobook` | `.m4b`, `.mp3` (auto-converted to `.m4b`) |
| Books | `book` | `.epub`, `.pdf` |
| Movies | `movie` | `.mp4`, `.m4v` |
| Podcasts | `podcast` | audio files |
| Ringtones | `ringtone` | `.m4r` (other audio converted) |
| Synced Photos | `photo` | `.jpg`, `.jpeg`, `.png` |
| Camera Roll | `camera` | `/DCIM` photos and videos (read / pull / open only; delete on iPhone or via `icloud photo-delete`) |

### List what is on the device

```bash
$ litunes media list book
$ litunes media list music
$ litunes media list photo
$ litunes media list camera

# Camera Roll smart & user albums from Photos.sqlite (Recents, Favorites, Videos, Hidden, Recently Deleted, WhatsApp, ...)
$ litunes media camera-albums
$ litunes media list camera --album favorites
$ litunes media list camera --album recently_deleted
$ litunes media list camera --album WhatsApp
```

For a compact summary plus item IDs:

```bash
$ litunes media list book --json | jq '.data.count'
$ litunes media list book --json | jq '.data.books[0]'
```

A book item looks like this:

```json
{
  "persistent_id": "023AD4FA-8607-4CEC-A7B7-3F1BA22282B4",
  "name": "A szőke ciklon",
  "artist": "Rejtő Jenő",
  "extension": "epub",
  "mime_type": "application/epub",
  "path": "023AD4FA-8607-4CEC-A7B7-3F1BA22282B4.epub",
  "afc_path": "/Books/023AD4FA-8607-4CEC-A7B7-3F1BA22282B4.epub"
}
```

### The most common recipe: send a whole folder of ebooks

```bash
$ cd "/path/to/books"
$ litunes media add book *.epub
```

This uploads all EPUB files into **Apple Books**. PDF works the same way, and DRM-free `MOBI`, `AZW`, `AZW3`, `FB2`, `CBZ`, and `TXT` files are automatically converted to `EPUB` in pure Rust (`ebook` crate) before upload:

```bash
$ litunes media add book *.pdf
$ litunes media add book novel.epub manual.pdf book.fb2 comic.cbz notes.txt
```

Optional metadata overrides:

```bash
$ litunes media add book --artist "Rejtő Jenő" --album "Piszkos Fred" *.epub
```

Verify the result:

```bash
$ litunes media list book
$ litunes media list book --json | jq '.data.count'
```

> **Tip:** quote globs that should be expanded by the shell — normally leave `*.epub`
> unquoted. If the folder contains both EPUB and PDF, run two commands, or use
> `smart-send` (below).

### Add music, audiobooks, movies, podcasts, ringtones

```bash
# Single album, explicit tags
$ litunes media add music --artist "Artist" --album "Album" track01.mp3 track02.mp3

# Whole album folder
$ litunes media add music ~/Music/Album/*.m4a

# Audiobook: .mp3 is converted to .m4b with ffmpeg
$ litunes media add audiobook ~/Audiobooks/Book/*.mp3

# Movie
$ litunes media add movie film.mp4

# Ringtone (.m4r preferred; other audio is converted)
$ litunes media add ringtone alarm.m4r
```

`--album` is also used as the photo album name for synced photos.

### Smart Send: mixed folders

`smart-plan` inspects the files, groups them by extension, and lists the possible
destinations (native Apple media categories plus app document folders).

```bash
$ litunes media smart-plan ~/Downloads/*
```

Then send to one target:

```bash
$ litunes media smart-send --target sync:book ~/Downloads/*.epub
$ litunes media smart-send --target sync:music ~/Downloads/*.mp3
$ litunes media smart-send --target sync:photo --album "Holiday" ~/Pictures/*
$ litunes media smart-send --target app:org.videolan.vlc-ios video.mkv
```

Target IDs:

| Target | Meaning |
|---|---|
| `sync:music` | Apple Music library |
| `sync:audiobook` | Apple Books audiobooks |
| `sync:book` | Apple Books (EPUB/PDF) |
| `sync:movie` | Apple TV app |
| `sync:podcast` | Podcasts |
| `sync:ringtone` | Ringtones |
| `sync:photo` | Synced Photos album |
| `app:<bundle_id>` | The app's `/Documents` (file sharing) |

For advanced batch jobs, pass a JSON assignment list:

```bash
$ cat assignments.json
[
  {
    "target_id": "sync:book",
    "files": ["/books/a.epub", "/books/b.epub"],
    "album": null,
    "artist": null
  }
]

$ litunes media smart-send --plan-json assignments.json
```

### Download files from the device

```bash
# One file by its AFC path
$ litunes media pull /Books/<UUID>.epub -o ./book.epub

# Whole Camera Roll
$ litunes media pull-camera ./camera-roll

# Synced Photos instead of Camera Roll
$ litunes media pull-camera --synced ./synced-photos
```

`media browse` helps you discover paths and shows what can be edited, pulled
or removed per item:

```bash
$ litunes media browse book
$ litunes media browse --bundle-id org.videolan.vlc-ios
$ litunes media browse --bundle-id org.videolan.vlc-ios --dir /Downloads
```

### Remove items

```bash
# By PID
$ litunes media remove music 1234 5678

# Books and synced photos use UUIDs
$ litunes media remove book 023AD4FA-8607-4CEC-A7B7-3F1BA22282B4
$ litunes media remove photo 023AD4FA-8607-4CEC-A7B7-3F1BA22282B4
```

> Camera Roll (`/DCIM`) is read-only from the Media tab because iOS manages `Photos.sqlite` internally; delete Camera Roll photos on the iPhone or via `litunes icloud photos` + `litunes icloud photo-delete --id <PHOTO_ID> --yes`.

### Clear a whole category

```bash
$ litunes media clear book --yes
```

This deletes **all** items in that category. Double-check `media list` first.

### Edit metadata and artwork

```bash
$ litunes media metadata music <PID> --title "New title" --artist "Artist" \
    --album "Album" --genre "Rock" --year 2024 --track 3

$ litunes media artwork music <PID> cover.jpg
```

Metadata editing works for music, audiobooks, books, movies, podcasts and
ringtones; artwork for music, audiobooks, movies and podcasts.

### App Documents (VLC, Brave, MDX Reader, …)

Apps that enable file sharing expose a `/Documents` folder.

```bash
# Which apps can receive files?
$ litunes media app-docs apps

# Browse
$ litunes media app-docs ls org.videolan.vlc-ios
$ litunes media app-docs ls org.videolan.vlc-ios --dir /Downloads

# Upload / download / delete
$ litunes media app-docs push org.videolan.vlc-ios movie.mkv
$ litunes media app-docs push org.videolan.vlc-ios movie.mkv --remote-name other.mkv
$ litunes media app-docs pull org.videolan.vlc-ios /movie.mkv -o ./movie.mkv
$ litunes media app-docs rm org.videolan.vlc-ios /movie.mkv

# Trash management
$ litunes media app-docs trash-scan
$ litunes media app-docs clean-trash org.videolan.vlc-ios
$ litunes media app-docs clean-trash            # all apps
```

### Mount the device as a filesystem

```bash
$ litunes media mount
$ litunes media mount --music-only
$ litunes media mount --out-dir /tmp/iphone_media --afc-mount /tmp/iphone-afc
$ litunes media mount --unmount
```

The mount organizes media into `Music`, `Audiobooks`, `Podcasts`, `Movies`,
`Ringtones`, `Books`, `Camera`, and `SyncedPhotos` (Voice Memos are backup-only
on iOS 26+ via `litunes service backup-extract -c voicememos` and are
intentionally not mounted).
To export a copy with embedded cover art instead of mounting:

```bash
$ litunes media mount --export ./exported-media
```

> `ifuse` mounting is Linux/macOS-only; Windows support is intentionally guarded off.

### Music playlists

```bash
$ litunes media playlist list
$ litunes media playlist create "Road trip" 101 102 103
$ litunes media playlist update 7 "Road trip 2" 101 103
$ litunes media playlist delete 7
```

Playlist changes are metadata-only: no audio is re-transferred.

### Camera Roll import over Wi-Fi (QR)

Serve local photos/videos over HTTP and display a QR code in the terminal:

```bash
$ litunes media qr-import ~/Pictures/2026/*.jpg --port 8080

# Stop automatically after the first file download:
$ litunes media qr-import ~/Pictures/2026/*.jpg --once

# Machine-readable JSON metadata without blocking:
$ litunes --json media qr-import ~/Pictures/2026/*.jpg --no-wait
```

Scan the QR code with the iPhone and save the files to the Camera Roll.
Requires the phone and computer to be on the same network.

### First-sync initialization & read-back verification

For a brand-new or wiped iPhone that has never been synced with iTunes/Finder/Apple Devices:

```bash
# Inspect device readiness without writing anything:
$ litunes media init --dry-run

# Initialize the device library (creates iTunesPrefs + empty MediaLibrary):
$ litunes media init --yes

# Audit all items in a category against MediaLibrary.sqlitedb + AFC:
$ litunes media verify music
```

Uploads (`litunes media add`) verify written items automatically by default; pass `--no-verify` to skip read-back verification.

---

## Service: diagnostics, backup, firmware, AirPlay

### Battery, storage, date, cable

```bash
$ litunes service battery
$ litunes service storage
$ litunes service date
$ litunes service cable       # charger negotiation, voltage, wattage, FastCharge
$ litunes service gallery     # Photos.sqlite album counts
$ litunes service speedtest   # AFC write/read throughput
```

`service storage` prints a breakdown of apps, photos, music, books, audiobooks,
podcasts, ringtones, system and free space.

### Battery health

```bash
$ litunes service battery --json | jq '.data'
```

Reports level, cycle count, design/nominal/raw capacity and temperature.

### Screenshots, wallpaper, app icons, layout

```bash
# Screenshot (requires Developer Mode)
$ litunes service screenshot ./screen.png

# Lockscreen / homescreen wallpaper preview (no Developer Mode needed)
$ litunes service springboard-preview -o wallpaper.png --mode lockscreen
$ litunes service springboard-preview -o wallpaper.png --mode homescreen

# App icon and icon layout
$ litunes service springboard-icon org.videolan.vlc-ios -o vlc.png
$ litunes service springboard-layout
```

### Logs and lock events

```bash
# Last 30 syslog lines
$ litunes service syslog

# Live filter
$ litunes service syslog --lines 100 --filter SpringBoard

# Crash reports, optionally copied locally
$ litunes service crashlogs
$ litunes service crashlogs -o ./crashlogs

# Wait for a lock or unlock event, optionally refresh a wallpaper PNG
$ litunes service lockwatch --once -o lock.png
```

### Read-only health check

```bash
$ litunes service test-all
```

Runs all safe, read-only checks and reports the results. Good first command when
something looks wrong.

### Pairing, network and Wi-Fi Sync

```bash
$ litunes service pair
$ litunes service pair-check
$ litunes service unpair --yes

$ litunes service network        # discover Wi-Fi-paired devices

$ litunes service wifi-sync
$ litunes service wifi-sync --enable true
$ litunes service wifi-sync --enable false
```

After enabling Wi-Fi Sync on the device and in LiTunes, commands can run over
the network without a cable.

### Backup

```bash
# Incremental backup
$ litunes service backup ~/iphone-backup

# Full backup
$ litunes service backup ~/iphone-backup --full

# Selective streaming backup (keeps only selected iOS 10+ databases + metadata,
# discarding other files in-flight with zero wasted disk space)
$ litunes service backup ~/iphone-backup --only sms,contacts,calls,notes

# Inspect a backup
$ litunes service backup-info ~/iphone-backup/<UDID>

# Encrypted backups (pass password via --password-stdin or LITUNES_BACKUP_PASSWORD)
$ printf '%s\n' "my-password" | litunes service backup-encryption on --password-stdin --yes
$ printf '%s\n' "my-password" | litunes service backup-encryption off --password-stdin --yes
$ LITUNES_BACKUP_PASSWORD="my-password" litunes service backup-encryption on --backup-dir ~/iphone-backup --yes
```

`--only` supported categories: `sms` (`messages`/`imessage`), `contacts`
(`addressbook`), `calls` (`callhistory`), `notes`, `calendar`, `safari`,
`voicemail`, `whatsapp`.

Extract selected databases from a backup (no device connection needed):

```bash
# Everything
$ litunes service backup-extract ~/iphone-backup/<UDID> ./extracted

# One category, encrypted backup (read password from stdin or LITUNES_BACKUP_PASSWORD)
$ printf '%s\n' "my-password" | litunes service backup-extract ~/iphone-backup/<UDID> ./extracted \
    -c messages --password-stdin
```

Available categories: `all`, `messages`, `contacts`, `contacts-images`,
`calls`, `voicememos`, `notes`, `whatsapp`, `safari-bookmarks`, `safari-history`,
`safari-tabs`, `calendar`, `health`, `journal`, `podcasts`, `books-annotations`,
`preview-documents`, `iwork`. You can also extract arbitrary files/domains with
`--file <substring>`, `--domain <name>`, `--relative`, and `--workers <N>`.

Then export readable files (VCF/CSV/JSON/TXT/ICS/HTML/MD/OPML/PDF/PNG):

```bash
$ litunes service backup-export ./extracted ./readable
$ litunes service backup-export ./extracted ./contacts -k contacts
$ litunes service backup-export ./extracted ./messages -k messages
$ litunes service backup-export ./extracted ./calls -k calls
$ litunes service backup-export ./extracted ./notes -k notes
$ litunes service backup-export ./extracted ./journal -k journal
$ litunes service backup-export ./extracted ./podcasts -k podcasts
$ litunes service backup-export ./extracted ./preview -k preview-documents
$ litunes service backup-export ./extracted ./iwork -k iwork

# Compare two Manifest.db snapshots, search across exports, or build a Person timeline
$ litunes service backup-diff ~/iphone-backup-old/<UDID> ~/iphone-backup-new/<UDID>
$ litunes service backup-search ./readable "invoice"
$ litunes service backup-people ./readable
$ litunes service backup-person ./readable "Alice" ./alice-timeline

# Hardlink-safe backup history snapshot & systemd --user scheduled backup units
$ litunes service backup-snapshot --source ~/iphone-backup/<UDID> --history-dir ~/iphone-history
$ litunes service backup-schedule --backup-dir ~/iphone-backup --history-dir ~/iphone-history --on-calendar daily --write

# Search Manifest.db with SQLite LIKE / list largest files, or replace/delete a file inside a plain or encrypted backup
$ litunes service backup-files ~/iphone-backup/<UDID> --largest --limit 20
$ litunes service backup-files ~/iphone-backup/<UDID> --domain "CameraRoll%" --path "%.mov" --largest
$ litunes service backup-replace ~/iphone-backup/<UDID> "HomeDomain:Library/Preferences/example.plist" ./patched.plist --yes
$ litunes service backup-delete ~/iphone-backup/<UDID> "HomeDomain:Library/Caches/junk.bin" --yes

# Pairing file manager (Lockdown or --remote iOS 17.4+ RPPairing)
$ litunes service pairing-export ./pairingFile.plist --remote
$ litunes service pairing-apps
$ litunes service pairing-push com.SideStore.SideStore --remote

# Shell completions (bash / zsh / fish / elvish / powershell)
$ litunes completions bash > ~/.local/share/bash-completion/completions/litunes
```

> Remember the encryption password. Without it an encrypted backup cannot be
> restored or extracted.

### Firmware / IPSW

```bash
# What is available for a product?
$ litunes service firmware-list --product iPhone16,2
$ litunes service firmware-list --product iPhone16,2 --signed

# Current mode: Normal / Recovery / DFU
$ litunes service firmware-status

# Download with resume and SHA-1 verification
$ litunes service firmware-download 27.2.1 ~/ipsw

# Update (keeps data) — requires confirmation
$ litunes service firmware-apply ~/ipsw/iPhone16,2_27.2.1.ipsw --yes

# Clean restore (erases data) — requires confirmation
$ litunes service firmware-apply ~/ipsw/iPhone16,2_27.2.1.ipsw --restore --yes

# Parallel multi-device flash across all connected USB iOS devices
$ litunes service firmware-apply ~/ipsw/iPhone16,2_27.2.1.ipsw --all --yes
```

### Power actions

```bash
$ litunes service power restart --yes
$ litunes service power shutdown --yes
$ litunes service power sleep --yes
$ litunes service power enter-recovery --yes
```

### Developer Mode helpers

```bash
# Reveal the hidden Developer Mode toggle in iOS Settings
$ litunes service reveal-devmode

# Simulate a GPS location (Developer Mode required)
$ litunes service set-location 47.4979 19.0402

# 2-step jailbreak check
$ litunes service jailbreak-check
```

### Provisioning profiles

```bash
$ litunes service profiles
```

### AirPlay screen mirroring

```bash
$ litunes service airplay
$ litunes service airplay --player ffplay --name "My Receiver" --port 7000
```

The receiver advertises itself over mDNS. Choose the receiver in the iPhone's
Control Center. Video is piped to `gstreamer` (`gst-launch-1.0`, default) or `ffplay`.

---

## Apps and the App Store

### Installed apps

```bash
$ litunes apps list
$ litunes apps list --type user
$ litunes apps list --type all
$ litunes apps list --type system
```

Filter values: `removable` (default), `user`, `system`, `all`.

### Install / uninstall a local `.ipa`

```bash
$ litunes apps install ./MyApp.ipa
$ litunes apps install ./MyApp.ipa --upgrade
$ litunes apps uninstall com.example.app --yes
```

### App Store (built-in `ipatool-core`)

```bash
# Search (country defaults to us)
$ litunes apps store-search "VLC" --country hu --limit 10

# Authentication status, login, logout
$ litunes apps store-auth-info
$ litunes apps store-auth-login --email "you@example.com"
$ litunes apps store-auth-login --email "you@example.com" --auth-code 123456
$ litunes apps store-auth-revoke

# Purchased / owned apps
$ litunes apps store-purchases --limit 50 --page 1

# Download only
$ litunes apps store-download com.example.app -o ./MyApp.ipa

# Download and install immediately
$ litunes apps store-download com.example.app -o ./MyApp.ipa --install
```

`--purchase` is available for apps that require an explicit purchase step.

> App Store features use the built-in pure-Rust `ipatool-core` engine (no external `ipatool` binary required).

---

## iCloud

iCloud commands use the built-in pure-Rust `icloud-rs` engine (SRP-6a + HSA2
trusted-device push & SMS 2FA, persistent `0600` sessions in
`~/.local/share/icloud-rs/sessions`, OS keyring integration). No Python or
`pyicloud` package is needed.

### Session

```bash
$ litunes icloud status
$ litunes icloud login
$ litunes icloud login --apple-id "you@example.com"
$ litunes icloud logout
```

`login` is interactive and asks for the password and the 2FA code.
Use `--save` / `--no-save` to control whether the session is stored.
Sessions live under `~/.local/share/icloud-rs/sessions` on Linux
(or `%LOCALAPPDATA%\icloud-rs\sessions` on Windows).

### Storage, Find My devices

```bash
$ litunes icloud storage
$ litunes icloud devices

# Full report: storage + devices + street address + optional OSM map
$ litunes icloud fetch
$ litunes icloud fetch --map-output ./map.png --zoom 17 --force
```

### iCloud Drive

```bash
$ litunes icloud drive-ls
$ litunes icloud drive-ls /Documents
$ litunes icloud drive-pull /Documents/file.pdf ./file.pdf
$ litunes icloud drive-push ./file.pdf /Documents
```

### iCloud Photos

```bash
$ litunes icloud photos --limit 20
$ litunes icloud photos-pull ./icloud-photos --limit 10
```

### Contacts, Calendar, Reminders

```bash
$ litunes icloud contacts
$ litunes icloud contacts --vcf ./contacts.vcf
$ litunes icloud calendar --days 14
$ litunes icloud reminders
```

### Find My helpers

```bash
$ litunes icloud reverse-geocode 47.4979 19.0402
$ litunes icloud map 47.4979 19.0402 -o budapest.png --zoom 16
$ litunes icloud play-sound 0 --yes
```

`play-sound` takes the device index from `icloud devices`.

### Advanced passthrough

```bash
$ litunes icloud run storage
$ litunes icloud run drive-ls /Documents
```

`run` forwards the subcommand and its arguments to the underlying iCloud
helper. Prefer the dedicated commands when they exist.

---

## Scripting with JSON output

Most JSON responses share the envelope `{ "schema", "ok", "data" }`.
Runtime errors set `"ok": false` with exit status `1`.

### Contract notes & exceptions

- **Exceptions that remain plain text even with `--json`:** `--help`, `--version`, `completions <shell>`, and CLI argument-parsing errors (exit `2`, written to `stderr`).
- **Read-back verification (`media verify`, `media add`):** exits with status **`3`** when an item is missing/mismatched while keeping `"ok": true` in the envelope (inspect `.data.all_ok`).
- **Streaming `service lockwatch --json`:** emits newline-delimited JSON (NDJSON) events directly on stdout.
- **`media qr-import --json`:** starts the HTTP server and waits unless `--no-wait` is also passed.
- **Error codes (`error.code`):** `device_not_found`, `pairing_required`, `device_locked`, `not_found`, `permission_denied`, `confirmation_required`, `command_failed`.

### Diagnostics, logs & reports (`--json`)

```bash
$ litunes --json doctor
$ litunes --json logs --list
$ litunes --json logs --tail 50
$ litunes --json report --note "Wi-Fi sync check" --logs 3 --stdout
```

### Discover the connected device

```bash
$ UDID=$(litunes device list --json | jq -r '.data[0].udid')
$ echo "$UDID"
```

### Find large books, music or videos

```bash
$ litunes media list book --json | jq -r '.data.books[] | [.artist, .name] | @tsv'
$ litunes media list music --json | jq -r '.data.tracks[] | [.artist, .title] | @tsv'
$ litunes media list movie --json | jq -r '.data.items[] | [.title, .file_size] | @tsv'
```

### Guard a batch upload

```bash
$ set -euo pipefail
$ cd "/path/to/books"
$ litunes media add book *.epub
$ litunes media list book --json | jq -e '.data.count > 0'
```

### Dry-run routing with smart-plan

```bash
$ litunes media smart-plan ~/Downloads/* --json \
    | jq -r '.data.groups[] | "\(.extension): \([.options[].target_id] | join(", "))"'
```

### Loop over multiple devices

```bash
$ litunes device list --json | jq -r '.data[].udid' | while read -r id; do
    echo "== $id"
    litunes --device "$id" device info --json | jq -r '.data.model_name'
  done
```

### Error handling in `--json` mode

When `--json` is set and a command fails, `litunes` exits with status `1` and writes a structured error envelope to stdout:

```json
{
  "schema": "litunes.error",
  "ok": false,
  "error": {
    "code": "device_not_found",
    "message": "...",
    "details": "..."
  }
}
```

### Environment variables

| Variable | Purpose |
|---|---|
| `ICLOUD_SESSION_DIR` | Shared iCloud session/cookie directory (default `~/.local/share/icloud-rs/sessions`) |
| `LITUNES_BACKUP_PASSWORD` | Backup encryption/decryption password (alternative to `--password-stdin`) |
| `LITUNES_STORE_PASSWORD` | App Store login password (alternative to `--password-stdin`) |
| `LITUNES_WIFI_HOST` | Explicit IP/hostname override for direct Wi-Fi TCP `62078` connections |
| `LITUNES_OPEN_DIR` | Override the temporary `tmpfs` open-cache directory used when opening files on PC |

> Note: `media` write/sync commands (`init`, `add`, `remove`, `metadata`, `artwork`, `clear`, `smart-send`, `playlist create/update/delete`) also accept `--host-name <NAME>` (default `litunes`), and `apps store-auth-login` accepts `--password-stdin` for non-interactive scripting. `icloud` subcommands accept `--apple-id <EMAIL>` to override the saved account.

---

## TUI quick reference

Launch with:

```bash
$ litunes-tui
```

### Global keys

| Key | Action |
|---|---|
| `Tab` / `0`–`4` | Switch sections: `0` Home, `1` Media, `2` Service, `3` Apps, `4` iCloud |
| `F2` | Switch between connected devices |
| `F12` / `Ctrl+L` / `` ` `` | Toggle full-screen wrapped log viewer (`f` follow, `l` level filter, `y` copy, `c` clear) |
| `Ctrl+Y` | Copy entire session log to clipboard |
| `q` / `Esc` / `F10` | Close modal or quit |

### Media keys

| Key | Scope | Action |
|---|---|---|
| `v` / `[` / `]` | Media | Switch Local ↔ Phone pane / Sidebar ↔ Content focus |
| `Space` / `a` | Local / Phone | Toggle selection / select all |
| `s` | Local pane | Start Smart Send for selected files/folders |
| `o` / `d` / `x` (`Delete`) | Phone pane | Open on PC / Download to `~/Documents/iPhone_*` / Batch delete |
| `e` / `c` | Phone pane | Edit metadata tags (`e`) / replace cover artwork (`c`) |
| `V` / `C` / `I` | Media | Read-back verify (`V`) / clear category (`C`) / first-sync library init (`I`) |
| `i` | Local pane | Camera Roll QR import server + QR code |
| `Shift+P` | Music | Add selected tracks/albums/artists to a playlist |
| `n` / `e` / `x` | Playlists | Create / rename / delete a playlist |
| `t` / `T` | App Documents | Scan / empty `.Trash` |

### Service, Apps & iCloud keys

| Key | Scope | Action |
|---|---|---|
| `p` / `u` / `w` / `d` | Service (Device Info) | Pair / Unpair / Toggle Wi-Fi Sync / Reveal Developer Mode |
| `f` / `x` / `P` | Service (Device Info) | Full Lockdown info+date+profiles (`f`) / export pairing file (`x`) / pairing apps & push (`P`) |
| `R` / `S` / `B` | Service (Device Info) | Restart (`R`), Shutdown (`S`), or Enter Recovery (`B`) with confirmation |
| `D` / `G` | Service | Run environment Doctor (`D`) / save redacted diagnostic Report (`G`) |
| `p` / `e` / `E` / `m` | Service (Backup) | Set backup password / enable or disable encrypted backups / quick backup |
| `f` (`/`) / `d` / `y` / `u` / `e` / `A` | Service (Firmware) | Search model / download IPSW / copy download URL (`y`) / Update, Erase restore, or Multi-Device parallel flash (`A`) |
| `s` / `p` | Service (AirPlay) | Start/stop mirroring / toggle `gstreamer` vs `ffplay` (`s` runs AFC Speed Test on other Service tabs) |
| `/` (`s`) / `a` / `d` / `i` | Apps (Store) | Search App Store / check auth / download / download+install `.ipa` |
| `f` / `x` (`Delete`) / `Enter` | Apps (Installed / Local) | Filter apps / uninstall / install local `.ipa` |
| `v` / `u` (`s`) / `d` / `x` | iCloud (Drive / Photos) | Switch Local ↔ iCloud / upload / download / delete to Trash |
| `p` | iCloud (Find My) | Play Find My sound on selected device |
| `L` / `O` (or `l` / `o`) | Apps / iCloud | Sign in (App Store SAP + 2FA / iCloud HSA2 push & SMS 2FA) or sign out |

The TUI is intentionally English-only. The CLI and TUI call the same backend
crates, so behavior and supported formats are identical.

---

## Troubleshooting and FAQ

### "No device found"

1. If you use the system daemon, check `sudo systemctl status usbmuxd` (when `usbmuxd` is stopped, LiTunes automatically falls back to its built-in pure-Rust `rusbmux/nusb` direct USB backend — ensure your user has USB permission via the udev rule).
2. Unlock the iPhone and accept **Trust This Computer**.
3. Try another cable/port; some cables are charge-only.
4. `litunes device list` — check whether the device appears at all.
5. `litunes service pair-check` — validate the pairing record.
6. Install the udev rule (see "Before you start") and reconnect.

### The command used the wrong device

Pass `--device <UDID>` explicitly. Fetch IDs with `litunes device list --json`.

### Upload fails or the category rejects a file

- Books: `.epub`, `.pdf` (DRM-free `.mobi`, `.prc`, `.azw`, `.azw3`, `.fb2`, `.cbz`, `.txt` are auto-converted to `.epub` in pure Rust).
- Synced Photos: `.jpg`, `.jpeg`, `.png` (`.webp`, `.bmp`, `.gif`, `.tiff` are auto-converted to JPEG in pure Rust).
- Audiobooks: `.m4b` (`.mp3` is auto-converted with `ffmpeg`).
- Movies: `.mp4`, `.m4v` (`.mkv`, `.mov`, `.avi`, `.webm` are auto-transcoded for Apple TV with `ffmpeg`).
- Ringtones: `.m4r` is preferred; other audio is converted.
- App documents: any file the target app can open.

### `media mount` fails

`fuse3` must be installed (`media mount` uses the built-in pure-Rust `ifuse`
FUSE3 library; no external `ifuse` binary is needed). If `usbmuxd.service` is
not running, LiTunes falls back to built-in direct USB (`rusbmux/nusb`). On
Windows mounting is disabled by design; use `media pull`, `media browse` or
`media app-docs` instead.

### AirPlay does not show up

- `avahi` is optional on Linux (Bonjour `dns-sd` on Windows); a pure-Rust `mdns-sd` fallback is built-in.
- Allow TCP `7000` (AirPlay), UDP `5353` (mDNS) and TCP `8080` (QR import) in the firewall.
- Try `--name` to give the receiver a unique name.
- `gstreamer` (`gst-launch-1.0`, default) works out of the box on Linux desktops; `--player ffplay` is also supported.

### iCloud commands fail

- iCloud is built-in (`icloud-rs`, zero Python).
- Run `litunes icloud status` and log in again if the session expired.
- 2FA codes expire quickly; rerun `icloud login` if needed.
- `icloud map` / `icloud fetch --map-output` renders OSM tiles in pure Rust via the `image` crate (no `imagemagick` needed).

### Backup is encrypted and I forgot the password

There is no recovery. The password is required to decrypt the backup's keybag.

### Firmware update/restore is stuck

Check the mode with `litunes service firmware-status`. Firmware update/restore
uses the built-in pure-Rust `idevice::services::restore` stack (no external
`idevicerestore` binary needed), and requires the device to be in Restore /
Recovery mode. Never disconnect during a restore.

### Windows notes

- LiTunes includes a built-in pure-Rust `rusbmux` direct-USB fallback when no
  `usbmuxd` service is listening on `127.0.0.1:27015`, or works with Apple's
  signed USB driver (`usbaapl64.sys`) + `usbmuxd`.
- Do not install both the Microsoft Store "Apple Devices" package and the
  classic iTunes driver package at the same time (port conflict).
- `ifuse` virtual mount is not available on Windows; use AFC
  browsing/download and QR import instead.

---

## Command index

### Top level

| Command | Description |
|---|---|
| `litunes ui nav` | Print the 5-tab navigation tree |
| `litunes device list` | List USB/Wi-Fi devices |
| `litunes device info` | Device overview |
| `litunes doctor` | Anonymized environment, dependency & Wi-Fi diagnostics (no device needed) |
| `litunes logs [--path] [--tail N] [--list]` | Inspect rotated persistent session logs (precedence: `--path` > `--tail` > `--list`) |
| `litunes report [--note TEXT] [--logs N] [--stdout] [--out PATH]` | Generate a privacy-redacted diagnostic bundle (default `--logs 3`; `--stdout` takes precedence over `--out`) |
| `litunes completions <bash\|zsh\|fish\|elvish\|powershell>` | Generate shell completion script |
| `litunes --version` / `litunes --help` | Print version / list all commands |

### Media

| Command | Description |
|---|---|
| `litunes media init [--dry-run] [--yes]` | Initialize a never-synced iPhone media library |
| `litunes media verify [kind]` | Audit media rows against `MediaLibrary.sqlitedb` + AFC |
| `litunes media stats [kind]` | Aggregate counts (tracks/albums/artists/duration_ms/bytes) |
| `litunes media categories` | Supported categories and capabilities |
| `litunes media list <kind>` | List items of a category |
| `litunes media add <kind> [--no-verify] <files...>` | Upload files (with automatic read-back verification) |
| `litunes media pull <remote> -o <out>` | Download one AFC file |
| `litunes media remove <kind> <ids...>` | Remove items |
| `litunes media clear <kind> --yes` | Remove all items in a category |
| `litunes media metadata <kind> <id> ...` | Edit tags |
| `litunes media artwork <kind> <id> <cover>` | Replace cover art |
| `litunes media smart-plan <files...>` | Inspect routing options |
| `litunes media smart-send --target <id> <files...>` | Upload to a chosen target |
| `litunes media browse [kind]` | Browse with capability flags |
| `litunes media mount [--unmount]` | Mount/export media via ifuse |
| `litunes media pull-camera [--synced] <dir>` | Bulk-download photos |
| `litunes media qr-import [--once] [--no-wait] <files...>` | Wi-Fi QR Camera Roll import |
| `litunes media playlist list/create/update/delete` | Music playlists |
| `litunes media app-docs apps/ls/push/pull/rm/trash-scan/clean-trash` | App documents |

### Service

| Command | Description |
|---|---|
| `litunes service battery` | Battery diagnostics |
| `litunes service storage` | Storage breakdown |
| `litunes service full-info` | All lockdownd properties |
| `litunes service date` | Device clock/timezone |
| `litunes service cable` | Charger negotiation |
| `litunes service gallery` | Photos.sqlite album counts |
| `litunes service speedtest` | AFC throughput |
| `litunes service screenshot <out>` | Screenshot (Developer Mode) |
| `litunes service springboard-preview -o <png>` | Wallpaper preview |
| `litunes service springboard-icon <id> -o <png>` | App icon |
| `litunes service springboard-layout` | Icon layout |
| `litunes service syslog` | Live syslog |
| `litunes service crashlogs [-o dir]` | Crash reports |
| `litunes service lockwatch [--once]` | Lock/unlock watcher |
| `litunes service test-all` | Safe read-only checks |
| `litunes service pair` / `pair-check` / `unpair` | Pairing |
| `litunes service network` | Wi-Fi device discovery |
| `litunes service wifi-sync [--enable true/false]` | Wi-Fi Sync toggle |
| `litunes service backup <dir> [--full] [--only <cats>]` | Incremental / full / selective streaming backup |
| `litunes service backup-info <dir>` | Inspect backup |
| `litunes service backup-encryption on/off [--backup-dir <dir>] [--password-stdin] --yes` | Backup encryption |
| `litunes service backup-extract <backup> <out> [-c cat] [--file ...] [--domain ...] [--relative] [--workers N] [--password-stdin]` | Extract databases/files |
| `litunes service backup-export <extracted> <out> [-k kind]` | Readable export (default `all`, 15 categories) |
| `litunes service firmware-list [--product <id>] [--signed]` | IPSW catalog |
| `litunes service firmware-status` | Normal/Recovery/DFU |
| `litunes service firmware-download <ver> <dir>` | Download IPSW |
| `litunes service firmware-apply <ipsw> [--restore] [--all] --yes` | Update/restore (single or parallel multi-device) |
| `litunes service power <action> --yes` | Restart/shutdown/sleep/recovery |
| `litunes service reveal-devmode` | Show Developer Mode toggle |
| `litunes service set-location <lat> <lon>` | Simulate GPS |
| `litunes service jailbreak-check` | 2-step jailbreak check |
| `litunes service profiles` | Provisioning profiles |
| `litunes service udev-rule` | Print Linux udev rules |
| `litunes service airplay` | AirPlay receiver (GStreamer default, `ffplay` fallback) |
| `litunes service backup-diff <old> <new>` | Compare two `Manifest.db` backup snapshots |
| `litunes service backup-search <export_dir> <query>` | Search across all exported backup categories |
| `litunes service backup-people <export_dir>` | List merged People across SMS, WhatsApp, and Calls |
| `litunes service backup-person <export_dir> <person> <out>` | Export one person's chronological timeline (HTML/CSV/JSON) |
| `litunes service backup-snapshot --source <dir> --history-dir <dir> [--label <name>]` | Create a hardlink-safe point-in-time backup snapshot |
| `litunes service backup-schedule --backup-dir <dir> [--history-dir <dir>] [--on-calendar <spec>] [--only <cats>] [--write]` | Generate/install `systemd --user` scheduled backup units |
| `litunes service backup-files <backup> [--domain <like>] [--path <like>] [--largest] [--limit 50] [--password-stdin]` | SQLite `LIKE` search & largest-files view in `Manifest.db` |
| `litunes service backup-replace <backup> <target> <new_file> [--password-stdin] --yes` | Replace a file in a plain/encrypted backup (re-encrypts payload & `Manifest.db`) |
| `litunes service backup-delete <backup> <target> [--password-stdin] --yes` | Delete a file from a plain/encrypted backup & re-encrypt `Manifest.db` |
| `litunes service backup-verify <backup> [--no-sha1] [--max-issues 50] [--password-stdin]` | Verify backup integrity (missing blobs, orphan files, SHA-1 digests) |
| `litunes service pairing-export <file> [--remote]` | Export Lockdown or iOS 17.4+ `RPPairing` file (`0600` atomic) |
| `litunes service pairing-apps` | List installed apps with known pairing-file paths |
| `litunes service pairing-push <bundle_id> [--path <rel>] [--remote]` | Push pairing file into app `/Documents` via HouseArrest |

### Apps

| Command | Description |
|---|---|
| `litunes apps list [--type ...]` | Installed apps |
| `litunes apps install <ipa> [--upgrade]` | Install/upgrade `.ipa` |
| `litunes apps uninstall <id> --yes` | Uninstall app |
| `litunes apps store-search <term> [--country us] [--limit 15]` | App Store search |
| `litunes apps store-auth-info` / `store-auth-login [--password-stdin]` / `store-auth-revoke` | Built-in App Store (`ipatool-core`) auth |
| `litunes apps store-download <id> -o <ipa> [--purchase] [--install]` | Download/install via `ipatool-core` |
| `litunes apps store-purchases [--limit 50] [--page 1]` | Owned apps |

### iCloud

| Command | Description |
|---|---|
| `litunes icloud status/login/logout` | Session management |
| `litunes icloud storage` | Account storage |
| `litunes icloud devices` | Find My devices |
| `litunes icloud drive-ls/-pull/-push` | iCloud Drive |
| `litunes icloud photos [-n N]` / `photos-pull <dir>` | iCloud Photos |
| `litunes icloud contacts [--vcf <file>]` | Contacts |
| `litunes icloud calendar [--days N]` | Calendar |
| `litunes icloud reminders` | Reminders |
| `litunes icloud reverse-geocode <lat> <lon>` | OSM address lookup |
| `litunes icloud map <lat> <lon> -o <png>` | OSM map image |
| `litunes icloud fetch [--map-output <png>]` | Combined report |
| `litunes icloud play-sound [index] --yes` | Find My sound |
| `litunes icloud run <subcommand> [args...]` | Passthrough |

---

## Safety checklist

Commands that can destroy data all require `--yes`:

| Command | Effect |
|---|---|
| `media clear <kind> --yes` | Deletes every item in a category |
| `media remove ...` | Deletes selected media items |
| `apps uninstall ... --yes` | Removes an app and its data |
| `service unpair --yes` | Removes the pairing |
| `service backup-encryption off ... --yes` | Disables backup encryption |
| `service power ... --yes` | Restarts/shuts down the device |
| `service firmware-apply ... --yes` | Updates iOS |
| `service firmware-apply ... --restore --yes` | **Erases the device** |

Recommended habits:

1. Run `litunes device info` and confirm the UDID/model.
2. Run `litunes media list <kind>` before removing anything.
3. Take a backup before firmware work: `litunes service backup ~/iphone-backup --full`.
4. Keep the backup encryption password somewhere safe.
5. Avoid unplugging the device during restore, backup or large uploads.

---

*LiTunes is licensed under GPL-3.0-or-later. This manual was updated for
LiTunes 0.3.1; commands and output formats may change in later versions.
Always check `litunes <module> <command> --help` for the installed version.*
