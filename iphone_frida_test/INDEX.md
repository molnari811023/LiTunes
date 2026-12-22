# iPhone USB Protocol Reverse Engineering — Master Summary (`INDEX.md`)

> **Note:** These are historical protocol reverse-engineering notes (2026-12-03 – 2026-12-12). For the current native Rust implementation, CLI commands, and runtime dependencies, see [`README.md`](../README.md), [`CHANGELOG.md`](../CHANGELOG.md), and [`feature_list.md`](../feature_list.md).

> **Date:** 2026-12-03 – 2026-12-09  
> **Test Device:** `iPhone16,2` (iPhone 15 Pro Max), iOS `27.2.1` (`24B156`), UDID `<UDID>`  
> **Method:** Frida `17.30.1` (51 dynamic hooks on `MobileDevice.dll`, `AirTrafficHost.dll`, `CoreFoundation.dll`, `DDNAToolKit.DLL`, with live `bplist00` and raw `CFA6LPAA` AFC decoding) attached to `iMazing.exe` (x64), plus Windows driver/log analysis, source review, and live Windows/Linux build tests for follow-up notes.  
> **Goal:** A complete, Windows- and iMazing-free open-source **Linux iTunes / iMazing alternative** (`rustunes_patched` + `libimobiledevice` / `idevice*` + `ifuse` + `libgphoto2` + GTK3/mpv GUI).  
> **Planned Project Names:** **`LiTunes`** (`litunes`) / **`LiMazing`** (`limazing`)

---

## 1. Capture & Research Note Index (`00` → `21`)

Each folder contains a detailed `NOTES.md` specification. The raw Frida captures (`readable.log`, `events.jsonl`, `raw_plists/`, `afc_written_files/`) are archived in [`raw_frida_captures.tar.zst`](./raw_frida_captures.tar.zst) (extract with `tar --zstd -xf raw_frida_captures.tar.zst`):

| # | Folder | Topic | Protocol / Key Discovery |
|---|---|---|---|
| **00** | [00_apple_books_and_audiobooks/NOTES.md](./00_apple_books_and_audiobooks/NOTES.md) | Apple Books (EPUB, PDF, delete) + Audiobooks (`.m4b`, `.mp3`) | `Book` dataclass (`TransferUnzipped`, NO `.cig`!) + `Media` `is_audio_book: true` + `02_capture.py` |
| **01** | [01_photos_jpg/NOTES.md](./01_photos_jpg/NOTES.md) | Photo upload (`.jpg` + new album) | `Photo` dataclass — **NO `.cig`**, binary `PhotoLibrary.plist` + **`imth` v2 `.mthmb` (+65 B footer)** |
| **02** | [02_photos_png/NOTES.md](./02_photos_png/NOTES.md) | Photo upload (`.png` — new and existing album) | PNG is **not converted**, exact same fixed `+1` (`0x00`) + `64` = **`+65` B** `.mthmb` footer! |
| **03** | [03_photos_delete/NOTES.md](./03_photos_delete/NOTES.md) | Photo & album deletion | Declarative `PhotoLibrary.plist` (omit to delete) + `.lastsynced` ghost-asset (`AssetPath: ""`) pitfall |
| **03b** | [03b_photos_png_add_and_delete/NOTES.md](./03b_photos_png_add_and_delete/NOTES.md) | PNG re-upload and clean deletion | Confirms `.lastsynced` incremental state handling |
| **04** | [04_appletv_video/NOTES.md](./04_appletv_video/NOTES.md) | Apple TV video upload (`.mp4`, `.m4v`) | `Media` + **`is_movie: true`**, `AssetType: "Movie"`, `/Airlock/Media/<pid>`, `Fxx/XXXX.{mp4,m4v}` |
| **05** | [05_appletv_export_and_delete/NOTES.md](./05_appletv_export_and_delete/NOTES.md) | Apple TV video export and deletion | Export = **pure AFC** (zero `atc`); Delete = standard `Media` `delete_track` + `.cig` |
| **06** | [06_books_export/NOTES.md](./06_books_export/NOTES.md) | Apple Books export (EPUB & PDF) | **Important!** EPUB on device is an **unpacked directory** (`/Books/<UUID>.epub/`) → recursive AFC + re-zip (`mimetype` first, `STORED`); PDF = plain file |
| **07** | [07_audiobooks_export/NOTES.md](./07_audiobooks_export/NOTES.md) | Audiobook export (`.m4b`) | **Pure AFC** read from `/iTunes_Control/Music/Fxx/XXXX.m4b` (via `MediaLibrary.sqlitedb`) |
| **08** | [08_photos_video_and_camera_roll/NOTES.md](./08_photos_video_and_camera_roll/NOTES.md) | Photos app video & Camera Roll | Synced Photo albums reject MP4; Camera Roll cannot be deleted via USB sync (Linux: `AFC` + `libgphoto2` PTP!) |
| **09** | [09_ringtones/NOTES.md](./09_ringtones/NOTES.md) | Ringtones (`.m4r`) — upload, export, delete | `Ringtone` dataclass — same `.cig` signer, **`is_ringtone: true`**, `ringtone_info.guid`, `/iTunes_Control/Ringtones/Sync/`, `/Airlock/Ringtone/<pid>`, `/iTunes_Control/Ringtones/XXXX.m4r` |
| **10** | [10_voicememos_and_incremental_backup/NOTES.md](./10_voicememos_and_incremental_backup/NOTES.md) | Voice Memos + **Incremental `mobilebackup2`** | No Voice Memo upload (reads from the `AppDomainGroup-group.com.apple.VoiceMemos.shared` backup domain; `MediaDomain` is legacy iOS < 26 only); incremental backup needs **no secret flag** (just `TargetIdentifier == SourceIdentifier`!). §4 (2026-12-11) tracks the full extract/export status: Safari tabs iOS 27 `bookmarks` schema, Books joins, Shortcuts binary-plist actions, Maps, contact photos, SMS/iMessage attachments and Notes image/audio attachments; §4.7 (2026-12-12) lists exactly what is still untested (empty/absent stores, synthetic-only paths, destructive/platform gaps); §4.8 (2026-12-12) records the real music purge + backup run (synced music is excluded from iOS backups; encrypted incremental `service backup` works on a locked phone because it now runs `idevicebackup2` in a child process — iOS shows the device passcode prompt and the backup continues after it is entered). |
| **11** | [11_contacts/NOTES.md](./11_contacts/NOTES.md) | Contacts | Incremental `mobilebackup2` (`HomeDomain` → `AddressBook.sqlitedb`) + `com.apple.mobilesync` (`com.apple.Contacts`, v106); export is 100% local |
| **12** | [12_podcasts/NOTES.md](./12_podcasts/NOTES.md) | Podcasts (`.mp3`, `.m4a`) — upload, export, delete | `Media` + **`is_podcast: true`**, `AssetType: "Podcast"`, export = pure AFC, delete = `delete_track` |
| **13** | [13_device_restart/NOTES.md](./13_device_restart/NOTES.md) | Device Restart | `com.apple.mobile.diagnostics_relay` → `{'Request': 'Restart'}` = `idevicediagnostics restart` |
| **14** | [14_export_info/NOTES.md](./14_export_info/NOTES.md) | Device Info (*Export Info* — `device_info_sample.txt`) | Zero extra traffic — 100% reproducible via `ideviceinfo` + `idevicediagnostics` + `AssetMetrics` + `ideviceinstaller` |
| **15** | [15_lock_unlock_screen/NOTES.md](./15_lock_unlock_screen/NOTES.md) | Device Preview (Locked / Unlocked screen) | **Discovery!** `com.apple.springboardservices` → **`getWallpaperPreviewImage`** (`lockscreen` / `homescreen`) → full 1290×2796 PNG **WITHOUT Developer Mode** + `DeviceLockStatusChanged`! |
| **16** | [16_device_console/NOTES.md](./16_device_console/NOTES.md) | Device Console (*Show Device Console*) | One-way `com.apple.syslog_relay` stream (NULL-delimited ASCII syslog) = Linux **`idevicesyslog`**! (Save/Clear/Pause is 100% client-side UI.) |
| **17** | [17_windows_apple_drivers/NOTES.md](./17_windows_apple_drivers/NOTES.md) | Windows Apple Drivers & `usbmuxd` | Windows only needs `usbaapl64.sys` + `usbmuxd` (`127.0.0.1:27015` via `Apple Devices` / `AppleMobileDeviceSupport64.msi`) — zero `MobileDevice.dll` needed! |
| **18** | [18_playlists_idescriptor_airplay/NOTES.md](./18_playlists_idescriptor_airplay/NOTES.md) | Music Playlists + AirPlay / Rust crate reference | `rustunes` ATC playlist protocol (`insert_playlist` / `update_playlist` / `delete_playlist`, no audio/artwork transfer) + `rsplay` vs `shairplay-rust` comparison, GPL-3.0 / firewall notes, and useful `iDescriptor`/`idevice` crates (`izeroconf`, `ifuse`+WinFsp, RSD mirroring/HID). |
| **19** | [19_idescriptor_windows/NOTES.md](./19_idescriptor_windows/NOTES.md) | `iDescriptor` (Windows) dependencies, pitfalls & live Frida/network analysis | Apple/Bonjour/WinFsp installer sources, `127.0.0.1:27015` AMDS vs Store `AppleMobileDeviceProcess` conflict, LSA `mdnsNSP.dll` note, and live service flows (`EnableWifiConnections`, 2-step jailbreak check, `DeveloperModeStatus`, storage/battery/apps, Wi-Fi backup, location/AMFI reveal, QR Camera Roll import, iFuse). |
| **20** | [20_litunes_audit_and_planning/NOTES.md](./20_litunes_audit_and_planning/NOTES.md) | `LiTunes` code audit & `0.2.0` planning | Concrete cross-platform fixes (Windows-safe filenames, hardcoded paths, symlink/WinFsp, `.unwrap()` parsers, external CLI deps, `InstantAmperage` sign), plus Wi-Fi/heartbeat/SSL/multi-device rules, AirPlay licensing options, and next-step checklist. |
| **21** | [21_new_ideas_and_windows_test/NOTES.md](./21_new_ideas_and_windows_test/NOTES.md) | New ideas + Windows 11 build/live tests | Apple Health encrypted-backup export plan (`healthdb_secure.sqlite`) and scanned-doc locations; Windows GNU build/live CLI tests passed; fixed Windows `/dev/urandom` UUID bug (`uuid` crate); AirPlay AAC-ELD/ALAC audio fix (Matroska pipe to `mpv`/`ffplay`) verified live with Linux re-test checklist. |

---

## 2. What Can Be Built on Linux Right Now?

100% of the original Linux iTunes / iMazing alternative plan is now mapped out and feasible on Linux — zero unknowns, zero remaining black boxes! Here is the breakdown of where each feature comes from:

### A) Already Working on Linux (`rustunes_patched` + `ifuse`)
- **Music (`Media`):** upload (`push`/`sync`, ALAC/AAC/MP3/FLAC/WAV/AIFF), artwork, metadata, deletion (`delete`/`prune`/`clear`), pull-back (`pull`), statistics.
- **Virtual USB Music Drive (`iphone_music_mount.py`):** `ifuse` + `MediaLibrary.sqlitedb` → direct streaming playback without copying (`mpv`, `VLC`, etc.).
- **Apple Books (`Book` — `rustunes` PR #6):** EPUB and PDF listing, adding, removing, clearing.
- **Audiobooks (`Media` + `is_audio_book: true` — `rustunes` PR #6):** `.m4b`, `.m4a`, `.mp3` (automatic `ffmpeg` → `.m4b`) listing, adding, removing.

### B) Reverse-Engineered with Frida (Byte-Exact Protocols — Ready to Code!)

| Feature | Protocol / Engine | Implementation Requirements |
|---|---|---|
| **Apple TV Videos** (`.mp4`, `.m4v` upload, export, delete) | `Media` dataclass + `.cig` (existing `rustunes` engine!) | **1 boolean:** `item.is_movie = true`, `location.kind = "MPEG-4 video file"`, `AssetPath = /iTunes_Control/Music/Fxx/XXXX.{mp4,m4v}` (`media_type = 32`). Export = plain AFC. |
| **Podcasts** (`.mp3`, `.m4a` upload, export, delete) | `Media` dataclass + `.cig` (existing `rustunes` engine!) | **1 boolean:** `item.is_podcast = true`, `location.kind = "MPEG audio file"` (`media_type = 4`). Export = plain AFC. |
| **Ringtones** (`.m4r` upload, export, delete) | `Ringtone` dataclass + `.cig` (same Grappa signer!) | `Dataclasses: ["Ringtone", "Keybag"]`, `/iTunes_Control/Ringtones/Sync/Sync_00000000.plist` (+ `.cig`), `item.is_ringtone = true`, `ringtone_info.guid` (16 hex), `/Airlock/Ringtone/<pid>`, `AssetPath = /iTunes_Control/Ringtones/XXXX.m4r`. List: `/iTunes_Control/iTunes/Ringtones.plist`. Export = plain AFC. |
| **Photos & Albums** (`.jpg`, `.png` upload, album management, delete) | `Photo` dataclass — **NO `.cig`, NO `Photos.sqlite` writes!** | `CurrentLibraryUUID.plist` + binary `PhotoLibrary.plist` (1904 Mac epoch dates, `subclass: 5` main album, `subclass: 1` user albums) + raw JPG/PNG + **fixed 65-byte `imth` v2 `.mthmb` footer** uploaded to `/Airlock/Photo/<UUID>`! |
| **Apple Books Export** (EPUB & PDF back to PC) | Pure **AFC** (`/Books/Books.plist`) | `GET_FILE_INFO /Books/<Path>`: if file (`S_IFREG`, e.g. PDF) → plain download; if directory (`S_IFDIR`, EPUB!) → recursive download + ZIP packaging (`mimetype` first, `STORED` uncompressed!). |
| **Audiobooks Export** (`.m4b` / `.mp3` back to PC) | Pure **AFC** (`MediaLibrary.sqlitedb`) | Same as `rustunes pull` (plain `FILE_READ` from `/iTunes_Control/Music/Fxx/XXXX.m4b`). |
| **Instant Storage Breakdown** (*Storage by Category*) | `com.apple.atc` → `AssetMetrics` | Sent on connection open (~10 ms, no sync needed!) — gives exact byte counts for `Photo`, `CameraRoll`, `Media`, `Book`, `Ringtone`, `Application`, `UserData`, `Logs` (`_PhysicalSize` & `_PurgeableSize`). |

### C) Natively Supported by `idevice*` / `libimobiledevice` / `ifuse` / `libgphoto2` on Linux

| Feature (iMazing Equivalent) | Native Linux Tool / Library | Notes |
|---|---|---|
| **Device Discovery & Pairing** | `idevice_id -l`, `idevicepair` | USB + Wi-Fi (`usbmuxd`) |
| **Full Device Info (*Export Info*)** | `ideviceinfo` (`-x`, `-q <domain>`) | Hardware, iOS version, SIM/IMEI, MAC, MDM, accessibility, `com.apple.disk_usage`, `com.apple.mobile.backup`, `com.apple.mobile.battery` |
| **Battery Diagnostics & Device Power (*Restart / Shutdown / Sleep*)** | `idevicediagnostics` (`com.apple.mobile.diagnostics_relay`) | `restart`, `shutdown`, `sleep`, `ioregentry AppleSmartBattery` (cycle count, design/actual mAh, voltage, charger watts) |
| **Apps (*Apps* — list, `.ipa` install, uninstall)** | `ideviceinstaller` (`com.apple.mobile.installation_proxy`) | `-l -o xml`, `-i app.ipa`, `-U <bundle_id>` |
| **App File Sharing (VLC, Documents, etc.)** | `ifuse --documents <bundle_id>` (`com.apple.mobile.house_arrest`) | Direct FUSE mount for read/write |
| **Camera Roll (*Camera Roll* photos & videos export/delete)** | `ifuse` (`/DCIM/`, `/PhotoData/Photos.sqlite`) **or** `libgphoto2` (`gphoto2`) | `ifuse` = fast read + `Photos.sqlite` index; `gphoto2 --delete-file` = delete from Camera Roll over PTP |
| **Local Contacts Direct USB Sync** | `libimobiledevice` `mobilesync` API (`com.apple.Contacts`, v106) | When iCloud Contacts is disabled |
| **iOS Update / Restore (*Update / Restore iOS*)** | `idevicerestore` (`-l` download, `-u` keep data, `-e` erase) | Plus `https://api.ipsw.me/v4/device/<ProductType>?type=ipsw` JSON API |
| **System Logs, Crash Reports, Screenshot, App Icons** | `idevicesyslog`, `idevicecrashreport`, `idevicescreenshot`, `springboardservices` | Already partially used in `conky-nextgen` |
| **Phone Screen / Homescreen Preview (iMazing device preview)** | `com.apple.springboardservices` + `notification_proxy` | See note below (locked vs unlocked state, **no Developer Mode needed!**) |

> **Tip for Device Preview (iMazing's "live phone" preview in the GUI — proven in Test 15):**
> iMazing does **NOT** use `idevicescreenshot` (which requires Developer Mode); instead it calls **`com.apple.springboardservices`** **`getWallpaperPreviewImage`**, which works **WITHOUT Developer Mode**:
> 1. **`com.apple.mobile.notification_proxy`** observes `com.apple.springboard.DeviceLockStatusChanged`.
> 2. **When locked:** `{'command': 'getWallpaperPreviewImage', 'wallpaperName': 'lockscreen'}` → returns full 1290×2796 lockscreen PNG in `pngData`.
> 3. **When unlocked:** `{'command': 'getWallpaperPreviewImage', 'wallpaperName': 'homescreen'}` → returns freshly rendered 1290×2796 homescreen PNG (~0.5 s).
> 4. *(Optional: `idevicescreenshot` / `com.apple.mobile.screenshotr` is only needed for capturing arbitrary open third-party apps, which requires Developer Mode + DeveloperDiskImage.)*
>
> **Complete *Advanced* Menu for the Linux GUI (100% from `idevice*` commands, NO Developer Mode needed):**
> - **Show Device Console:** `idevicesyslog` (live stream + Pause / Clear / Save / filter in GUI)
> - **Crash Logs export:** `idevicecrashreport -e <dir>`
> - **Restart / Shutdown / Sleep:** `idevicediagnostics restart` / `shutdown` / `sleep`
> - **Battery & Hardware Diagnostics:** `idevicediagnostics ioregentry IOPMPowerSource` (or `AppleSmartBattery`)
> - **Export Info:** `ideviceinfo -x` (+ domains) + `ideviceinstaller -l -o xml` + `AssetMetrics`
> - **Rename Device / Date / Profiles:** `idevicename`, `idevicedate`, `ideviceprovision`
> - **Remove Device (Unpair):** `idevicepair unpair`, `idevicepair pair`, `idevicepair validate`
> - **Encrypted Backup Toggle:** `idevicebackup2 encryption on <password>` / `off <password>`
> - **Update / Restore iOS:** `idevicerestore -l` / `.ipsw` (+ `api.ipsw.me`)
> - **Erase All Content (Factory Reset):** `pymobiledevice3 mobilebackup2 erase-device` (direct `EraseDevice` command without `.ipsw`) or `idevicerestore -e` (full wipe + clean iOS install)

### D) Shared Incremental `idevicebackup2` Layer (All Protected iOS Data from One Place!)

Captures `10_voicememos` and `11_contacts` confirmed that iMazing runs a standard **incremental `com.apple.mobilebackup2`** backup for all protected system data (Linux: `idevicebackup2 backup ~/iphone_backup/` — full on first run, fast delta afterwards!):

| Category | `Manifest.db` Domain | SQLite Database / Files |
|---|---|---|
| **Messages (SMS / iMessage)** | `HomeDomain` | `Library/SMS/sms.db` + `Library/SMS/Attachments/...` |
| **Call History** | `HomeDomain` | `Library/CallHistoryDB/CallHistory.storedata` |
| **Voice Memos** | `AppDomainGroup-group.com.apple.VoiceMemos.shared` | `Recordings/CloudRecordings.db` + `Recordings/*.m4a` (legacy iOS < 26: `MediaDomain` / `Library/Recordings/`) |
| **Contacts (incl. iCloud)** | `HomeDomain` | `Library/AddressBook/AddressBook.sqlitedb` + `AddressBookImages.sqlitedb` |
| **Notes** | `AppDomainGroup-group.com.apple.notes` | `NoteStore.sqlite` |
| **WhatsApp** | `AppDomainGroup-group.net.whatsapp.WhatsApp.shared` | `ChatStorage.sqlite` + `Message/Media/...` |

*(For encrypted backups: unwrap `Manifest.plist` `BackupKeyBag` via PBKDF2 + AES-256-CBC — e.g. Python `iphone_backup_decrypt` or Rust equivalent.)*

---

## 3. Developer Cheat Sheet

### 3.1 Unified `Media` + `Ringtone` Matrix (`insert_track` / `delete_track` + 21 B `.cig`)

| Category | Dataclass | Sync Plist Dir | `item` Flag | `AssetType` | `AssetPath` | `media_type` |
|---|---|---|---|---|---|---|
| **Music** | `Media` | `/iTunes_Control/Sync/Media/` | *(default)* | `"Music"` | `/iTunes_Control/Music/Fxx/XXXX.{mp3,m4a,...}` | `8` |
| **Audiobook** | `Media` | `/iTunes_Control/Sync/Media/` | `is_audio_book: true` | `"Audiobook"` | `/iTunes_Control/Music/Fxx/XXXX.{m4b,mp3}` | `2` |
| **Podcast** | `Media` | `/iTunes_Control/Sync/Media/` | `is_podcast: true` | `"Podcast"` | `/iTunes_Control/Music/Fxx/XXXX.{mp3,m4a}` | `4` |
| **Apple TV Movie** | `Media` | `/iTunes_Control/Sync/Media/` | `is_movie: true` | `"Movie"` | `/iTunes_Control/Music/Fxx/XXXX.{mp4,m4v}` | `32` |
| **Ringtone** | `Ringtone` | `/iTunes_Control/Ringtones/Sync/` | `is_ringtone: true` (+ `ringtone_info.guid`) | `"Unknown"` | `/iTunes_Control/Ringtones/XXXX.m4r` | *(Ringtones.plist)* |

### 3.2 Photos `.mthmb` (`imth` v2) Packaging (Both JPG and PNG!)
```python
import struct

def wrap_mthmb(raw_image_bytes: bytes) -> bytes:
    n = len(raw_image_bytes)
    entry = struct.pack(">3I", 0x0FC3, 0, n)  # format_id=4035, offset=0, size=n
    footer = struct.pack(
        ">13I",
        0, 0x20, 0, 1, 12,
        n + 1,           # entry table offset (ALWAYS exactly 1 x 0x00 byte after image!)
        0, 0, 0, 0,
        n + 65,          # total file length (n + 1 + 12 + 52)
        2,               # imth version = 2
        0x696D7468,      # "imth" magic
    )
    return raw_image_bytes + b"\x00" + entry + footer
```

### 3.3 Golden Rule for Exporting (iPhone → Linux PC)
- **NO export ever requires `com.apple.atc` or Grappa!**
- **Music / Audiobook / Podcast / Apple TV Movie / Ringtone / PDF / Photos:** direct **AFC** `FILE_READ`.
- **EPUB Book:** recursive **AFC** `READ_DIR` from `/Books/<UUID>.epub/` → re-zip (`mimetype` first, `STORED` uncompressed!).
- **Messages / Call History / Voice Memos / Contacts / Notes / WhatsApp:** local extraction from the incremental `idevicebackup2` directory.

---

## 4. Recommended Implementation Order on Linux

1. **`rustunes_patched` next round (quick wins):**
   - `movies` (`is_movie: true`) and `podcasts` (`is_podcast: true`) commands using the existing `Media` engine.
   - `ringtones` (`Ringtone` dataclass + `is_ringtone: true` + `ringtone_info.guid`) using the same `.cig` signer.
   - `books pull` (plain AFC for PDF + recursive AFC & ZIP repackaging for EPUB) + `audiobooks/movies/podcasts/ringtones pull`.
2. **`rustunes_patched` `photos` module:**
   - `Photo` dataclass (`PhotoLibrary.plist` + 65 B `imth` v2 `.mthmb` packaging — no Grappa `.cig` needed!).
3. **Unified Linux GUI (Python + GTK3 + `mpv`):**
   - Device info + battery + storage (`ideviceinfo` + `idevicediagnostics` + `AssetMetrics`).
   - Media / Books / Audiobooks / Podcasts / Videos / Ringtones / Photos manager (`rustunes_patched` + `ifuse` + `mpv`).
   - Incremental backup reader tab (`idevicebackup2` → SMS, Call History, Voice Memos, Contacts, Notes, WhatsApp).
   - Apps (`ideviceinstaller` + `ifuse --documents`) and Device Actions (`Restart`, `idevicerestore`).
