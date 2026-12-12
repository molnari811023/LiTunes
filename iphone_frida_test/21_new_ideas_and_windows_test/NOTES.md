# 21 — New ideas (Apple Health export) & Windows build / live test notes

- **Date:** 2026-12-09
- **Project:** `LiTunes` (`Litunes-rust`, v0.1.0, GPL-3.0-or-later)

---

## 1. Extracting Apple Health (`Health`) data from an encrypted backup

Apple Health data **does not require a separate USB service or Developer Mode** — the entire database is included in every **encrypted** (`Manifest.plist` → `IsEncrypted == true`) `mobilebackup2` backup! *(For privacy reasons, Apple does NOT include it in unencrypted backups.)*

### 1.1. File locations in `Manifest.db`
- **Domain:** `HealthDomain`
- **Relative paths:**
  - `Health/healthdb_secure.sqlite` *(+ `-wal`, `-shm` — the actual health measurements and workouts)*
  - `Health/healthdb.sqlite` *(+ `-wal`, `-shm` — source devices, apps, metadata)*

> **Domain correction (verified on iOS 27.2.1):** the `HomeDomain` / `Library/Health/...` paths are not present in current backups; use `HealthDomain` / `Health/...` as shown above.

### 1.2. Key SQLite tables (`healthdb_secure.sqlite`)
- `samples` — base data for every sample (`data_id`, `start_date`, `end_date`, `data_type`; timestamps use the Apple CoreData epoch: `Unix = ts + 978307200`!)
- `quantity_samples` — numeric values (`data_id`, `quantity`, `original_unit`)
- `category_samples` — category-based samples, e.g. sleep stages (`data_id`, `value`)
- `workouts` — workouts (`data_id`, `activity_type`, `duration`, `total_energy_burned`, `total_distance`)
- `objects` — links `data_id` to the `provenance` entry (source device: iPhone / Apple Watch)

### 1.3. Most important `samples.data_type` identifiers (HKDataType)
| `data_type` | Meaning | Unit / Note |
|---:|---|---|
| `3` | BodyMass (Body weight) | kg |
| `5` | HeartRate (Heart rate) | count/min (bpm) |
| `7` | StepCount (Step count) | count |
| `8` | DistanceWalkingRunning (Walking/running distance) | meters / km |
| `9` | BasalEnergyBurned (Basal metabolism) | kcal |
| `10` | ActiveEnergyBurned (Active calories) | kcal |
| `12` | FlightsClimbed (Floors climbed) | count |
| `61` | OxygenSaturation (SpO2 blood oxygen) | 0.0–1.0 (`* 100%`) |
| `63` | SleepAnalysis (Sleep) | `category_samples.value` (InBed / Asleep / REM / Deep) |
| `79` | Workout (Workouts) | joined with the `workouts` table |
| `118` | RestingHeartRate (Resting heart rate) | bpm |
| `139` | HeartRateVariabilitySDNN (HRV) | ms |

### 1.4. `LiTunes` integration (`scripts/litunes_backup.py` + `scripts/litunes_backup_export.py`)
1. Add to `CATEGORY_TARGETS`:
   - `"health": ("HealthDomain", "Health/healthdb_secure.sqlite")`
   - `"health-meta": ("HealthDomain", "Health/healthdb.sqlite")`
2. New `health` category in `litunes_backup_export.py`:
   - Export daily aggregated **step count, distance, active calories** + **heart rate/SpO2/body weight/sleep/workouts** in **CSV + JSON** format.
   - If the backup is not encrypted (`IsEncrypted == false`) or there is no `healthdb_secure.sqlite`, show a friendly message: *"Apple Health data requires an encrypted backup (`litunes service backup-encryption on`)."*

> **Implemented 2026-12-11 (deviation from the plan above):** the extractor uses a single `health` category targeting `HealthDomain : Health/healthdb_secure.sqlite`, and the metadata store `HealthDomain : Health/healthdb.sqlite` is pulled by the same category through `AUXILIARY_TARGETS` instead of a separate `health-meta` category. This keeps `-c health` atomic (the main DB is useless without its metadata) and avoids a half-extracted state in the TUI/CLI.
>
> The exporter (`export_health`) reads `samples` / `quantity_samples` / `category_samples` / `workouts` / `objects` and writes `health.csv`, `workouts.csv` and an Apple Health `export.xml`. The HealthKit type-ID map covers the common identifiers; unknown IDs are exported with a generic identifier **and a warning** instead of being dropped (the real backup produced 59 samples, with 4 newer type IDs 182/187/188/194 that are not yet named).
>
> Verification: `scripts/litunes_backup.py extract ... -c health -p <password>` on the encrypted 2026-12-10 backup extracted both databases with their `-wal`/`-shm` siblings; `export_health` produced the three output files. See Note #10, §4 for the full backup-export status.

---

## 2. Apple Preview / Scanned documents (`Files` & `Notes`)

Scanned PDFs/images can be in 3 places on the iPhone — and all three can be extracted:
1. **iCloud Drive** (default save location of `Preview` / `Files`): the `LiTunes` **iCloud Drive** module (`litunes icloud drive-ls / drive-pull`) can **already** access it!
2. **"On My iPhone" (local storage):** in a `mobilebackup2` backup, the PDFs and documents are found under the **`AppDomainGroup-group.com.apple.FileProvider.LocalStorage`** (`File Provider Storage/...`) domain!
3. **Apple Notes (`Notes`) scanned documents:** in a `mobilebackup2` backup, they are stored in the `Accounts/<UUID>/FallbackPDFs/` and `Media/` folders of the **`AppDomainGroup-group.com.apple.notes`** domain!
   - *Bonus:* A new `documents` / `scanned` export category in `litunes_backup_export.py` could collect all PDFs and scanned attachments from both in one go!

---

## 3. Windows 11 build and live tests (`Litunes-rust`)

### 3.1. Build environment (compiled with 0 lines of code changes!)
- **Toolchain:** `rustc 1.100.1` (`stable-x86_64-pc-windows-gnu`) + WinLibs MinGW-w64 MSVCRT (`gcc 16.2.0`, `C:\Users\amoln\Tools\mingw64\bin`) — **without the 5 GB Visual Studio!**
- **Dependencies:** `C:\Users\amoln\Desktop\rsplay` (unmodified upstream `iDescriptor/rsplay`), `mpv 0.42.0`, `pyicloud==2026.11.2` + `cryptography 51.0.1` (`Python 3.12`), `Apple Mobile Device Service` (`127.0.0.1:27015`), `Bonjour Service`.
- **Build result:** `cargo build --workspace --target-dir C:\Users\amoln\Tools\litunes-win-target --offline` → **0 errors, 1m 49s** (`litunes.exe` + `litunes-tui.exe`).
  - *Minor warnings (not errors):* 15 `dead_code` warnings in `litunes-tui` (old `render_*` functions in `main.rs` and a few old `apps_manager.rs` variants) + 2 `unused_dependencies` (`serde_json` in `litunes-core`, `litunes-core` in `litunes-icloud`).

### 3.2. Live Windows CLI test results (`iPhone 15 Pro Max`, iOS `27.2.1`, USB)
Every tested read / diagnostic command ran **100% flawlessly on the first try**:

| Test | Command | Result |
|---|---|---|
| Device listing | `litunes device list` | **OK** (`00008130-001679E9340A001C`, `Usb`) |
| Dashboard summary | `litunes device info` | **OK** (`iPhone 15 Pro Max`, `Apple A17 Pro`, `arm64e`, `iOS 27.2.1`, `Activated`, `developer_mode: false`) |
| 10-point self-test | `litunes service test-all` | **10 / 10 PASSED** (`pair_check`, `device_info`, `device_date`, `battery 88% / 14 cycles`, `storage`, `cable`, `crashlogs 53`, `springboard_layout 3 pages`, `syslog_relay`, `gallery_sqlite 16 assets / 13 albums`) |
| 2-stage jailbreak check | `litunes service jailbreak-check` | **OK** (`Stock iOS`, `afc2=false`, `bin=false`) |
| Cable / charger diagnostics | `litunes service cable` | **OK** (`8 W`, `5000 mV`, `1500 mA`, `instant_amperage: +905 mA`, `USB 3.2 hint`) |
| Wi-Fi Sync status | `litunes service wifi-sync` | **OK** (`enabled: true`) |
| Detailed storage breakdown | `litunes service storage` | **OK** (`256 GB`, 38 apps `6.02 GB`, Music `1.80 GB`, Books `203.9 MB`, Photos `89.1 MB`) |
| AFC speed test | `litunes service speedtest` | **OK** (`8 MB`: **21.89 MiB/s write**, **24.27 MiB/s read**) |
| Provisioning profiles (`misagent`) | `litunes service profiles` | **OK** (`0 profile`) |
| Lock screen preview | `litunes service springboard-preview` | **OK** (`3 746 361 B` PNG exported!) |
| Firmware status | `litunes service firmware-status` | **OK** (`Mode: Normal`, `iPhone 15 Pro Max`, `27.2.1 / 24B156`) |
| Music library | `litunes media list music` | **OK** (`147 track`, `4 artist`, `10 album`, `1.80 GB`) |
| Apple Books | `litunes media list book` | **OK** (`103 books`, `2 authors`) |
| Synced photos & DCIM | `litunes media list photo` / `camera` | **OK** (`1 album`, `50 DCIM files / 89.1 MB`) |
| Playlists | `litunes media playlist list` | **OK** (`[]`) |
| App File Sharing + `.Trash` | `litunes media app-docs apps` / `trash-scan` | **OK** (5 apps, `.Trash` scanned) |
| Installed apps | `litunes apps list` | **OK** (all User + System apps) |
| iCloud status | `litunes icloud status` | **OK** (`C:\Users\amoln\AppData\Local\litunes\pyicloud`) |

### 3.3. Real Windows BUG found and fixed (`cargo test`)!
> **For porting back to Linux:** This is the **ONLY** modified source file in the entire `Litunes-rust` folder (`crates/litunes-media/src/books/plist_catalog.rs`).

Running `cargo test --workspace` surfaced **1 critical Windows bug** (every other unit test + `--help` of all 4 Python scripts went green):
- **File:** `crates/litunes-media/src/books/plist_catalog.rs` (`new_uppercase_uuid_v4()` / `read_random_bytes()`)
- **Bug:** It tried to open the **`/dev/urandom`** file manually (`opening /dev/urandom for UUID: os error 3`), which does NOT exist on Windows — so **every Apple Books (EPUB/PDF) upload would have failed on Windows!**
- **Fix (1 line, behavior 100% identical on Linux too!):** Use the `uuid = { version = "1", features = ["v4"] }` crate, which is already present in `crates/litunes-media/Cargo.toml`:
  ```rust
  pub fn new_uppercase_uuid_v4() -> Result<String> {
      Ok(uuid::Uuid::new_v4().to_string().to_ascii_uppercase())
  }
  ```
- **Re-run:** `cargo test --workspace` → **11 / 11 unit tests PASSED** (0 errors!), plus all 4 Python helpers (`litunes_icloud.py`, `litunes_backup.py`, `litunes_backup_export.py`, `litunes_firmware.py`) run cleanly with Windows Python 3.12!

### 3.4. AirPlay (`rsplay` + `mpv`) Windows test result — VERIFIED LIVE! ✅
- **`litunes service airplay` & `litunes-tui` AirPlay Mirror:** **WORKS 100% ON WINDOWS 11 + iOS 27.2.1!** (No AVX-512 crash!)
- **Live log (own iPhone Wi-Fi hotspot, `172.20.10.3`):**
  - `Listening on 0.0.0.0:7000 (name="LiTunes-AirPlay", player=mpv, mDNS=dns-sd)`
  - `Client connected: 172.20.10.1` → `name="amoln iPhone-ja", model="iPhone16,2"`
  - `Video stream started` → `Resolution changed: 498x1080` → **the `mpv` window displayed the phone screen live, launched from the TUI!**
- **AUDIO BUG FOUND (on Linux AND Windows!):**
  - **Symptom:** During mirroring there is no sound on either the phone or the PC (the iPhone redirects audio to AirPlay, thereby muting its own speaker).
  - **Exact cause:** iOS Screen Mirroring sends audio with the **AAC-ELD** codec (`AudioCodec::AacEld`, 44100 Hz, stereo, 480 spf), which `rsplay` passes to the `session.audio_process_encoded(&payload)` function (`rsplay/src/audio/receiver.rs:145`). By contrast, `crates/litunes-service/src/airplay.rs:246` currently handles only `AudioCodec::Pcm` (`if format.codec != AudioCodec::Pcm { return ... }`) and does not implement `audio_process_encoded()` — so every `AacEld` and `Alac` audio packet is silently dropped!
  - **Solution (zero extra crates, works on Linux + Windows with `mpv`/`ffplay`):** Wrap the raw `AacEld` (4-byte `AudioSpecificConfig = [0xF8, 0xE8, 0x50, 0x00]`) and `Alac` packets in a ~60-line minimalist streaming Matroska (`.mkv`) container and pipe it to `mpv` / `ffplay` (the built-in FFmpeg/mpv `aac` and `alac` decoders handle AAC-ELD natively!).

### 3.4.1. AirPlay AUDIO FIX — exactly what was rewritten (for porting back to Linux!)
> **Modified file: `crates/litunes-service/src/airplay.rs`** (+205 / −9 lines; the `rsplay` folder was left untouched; alongside the `plist_catalog.rs` UUID fix (3.3), this is the SECOND modified file.)

Preliminary check: I first tested the Matroska + AAC-ELD pipe manually (with a minimal .mkv generated in Python) using `mpv` → `Audio --aid=1 (aac 2ch 44100 Hz)`, `AO: 44100Hz stereo` — `mpv` recognizes and opens the stream.

Changes in the file:
1. **`PipeAudioSession` struct:** new field `encoded: bool` (AAC-ELD / ALAC stream flag).
2. **`PipeAudioSession::spawn()`:** when `format.codec != Pcm`, it no longer returns an empty (silent) session but calls `Self::spawn_encoded(player, format)`.
3. **New `spawn_encoded()`:** a separate writer thread; after startup it writes the Matroska header once, then wraps each incoming access unit in its own Cluster (`SimpleBlock`, timestamp `frames * 1000 / sample_rate` ms, `AacEld` = 480, `Alac` = 352 samples/packet) and writes it to the player's `stdin`.
   - `AacEld` → `CodecID = A_AAC`, `CodecPrivate = F8 E8 50 00`
   - `Alac` → `CodecID = A_ALAC`, `CodecPrivate` = 24-byte ALAC magic cookie (352 spf, 16 bit, pb 40, mb 10, kb 14, channels, maxRun 255, sample rate) — *I have not yet tested the ALAC branch live (iOS Screen Mirroring sends AAC-ELD).*
4. **New helper functions (no new crate):** `ebml_size()`, `mkv_elem()`, `mkv_uint()`, `mkv_audio_header()`, `mkv_audio_cluster()`, `alac_magic_cookie()`.
5. **New `spawn_encoded_audio_player()`:**
   - `mpv --no-video --no-cache --untimed --demuxer=lavf --demuxer-lavf-format=matroska --demuxer-lavf-probesize=32 --demuxer-lavf-analyzeduration=0 --title="LiTunes AirPlay Audio" -`
   - `ffplay -nodisp -fflags nobuffer -flags low_delay -f matroska -i pipe:0`
6. **`impl AudioSession for PipeAudioSession`:**
   - **New `audio_process_encoded(&mut self, data: &[u8])`** (previously not implemented → AAC-ELD / ALAC audio was silently dropped): `try_send(data.to_vec())` to the writer thread.
   - **`audio_flush()`:** for an `encoded` stream it no longer tears down the player (audio does not cut out on RTSP FLUSH); for PCM the old behavior remains.
   - **`Drop`:** calls a separate `shutdown()` method (closes tx + joins thread).
7. **Build:** `cargo build --workspace` → 0 errors (14 s). *Live audio test result: see below (3.4.2).*

### 3.4.2. Live audio test result — WORKS ✅
- **Test:** freshly built `litunes-tui.exe` (Windows 11) → `2. Service → AirPlay Mirror`, own iPhone Wi-Fi hotspot, `mpv`, iPhone 15 Pro Max, iOS 27.2.1.
- **Result:** the user confirmed that **audio works** (`mpv` decodes the AAC-ELD wrapped in Matroska).
- **TUI event log (excerpt):**
  ```text
  Client connected: 172.20.10.1:58524
  Device: amoln iPhone-ja (iPhone16,2, 6A:A5:95:FC:6B:00)
  Video stream started
  Resolution: 498x1080
  Audio stream: AacEld (44100 Hz, 2 ch)
  Resolution: 1920x886        <- the phone switched to landscape orientation (video/game)
  Video stream ended
  Client disconnected: 172.20.10.1:58524
  ```
- **Observation:** the `Resolution: 1920x886` line shows that the resolution change on rotation also went through.
- **Not yet tested:** the `Alac` branch (music streaming as AirPlay audio) and the `ffplay` player on the new audio path.

### 3.4.3. Worth re-testing on Linux (because of the two files modified on Windows)
Only two source files changed on Windows; after porting them back to Linux, the following checks are worth running, because I could not try them on Windows.

**A) `crates/litunes-service/src/airplay.rs` (AirPlay audio fix) — the most important:**
1. **Basic audio test:** `litunes service airplay` (or TUI → `2. Service → AirPlay Mirror`), play music/video from the phone during mirroring → does sound play in `mpv`.
2. **`ffplay` player:** in the TUI press `p` (mpv ↔ ffplay toggle), then the same. The new branch uses `ffplay -f matroska -i pipe:0`; I did not try this on Windows.
3. **ALAC branch:** iOS Screen Mirroring sends AAC-ELD, whereas ALAC comes during **music playback** (Music app → selecting an AirPlay target, not Screen Mirroring). This must be tested separately: if there is no sound, check the parameters of `alac_magic_cookie()` (352 spf, `pb=40 mb=10 kb=14`).
4. **Old PCM branch regression:** does `Pcm` ever appear in the `Audio stream:` line; if so, the audio comes via the old path, which has not changed, but due to the `Drop`/`shutdown()` rework it is worth checking whether the player closes on exit.
5. **Cleanup after stopping:** in the TUI press `s` (stop), then `ps aux | grep -E "mpv|dns-sd|avahi-publish"` → no orphaned `mpv` or mDNS process should remain.
6. **Longer run:** 5–10 minutes of mirroring, watching audio/video sync meanwhile. The timestamping (`frames * 1000 / sample_rate`, `--untimed`) worked in a short test on Windows, but I did not check it over a long run; if the audio drifts, adjust the player parameters (`--untimed`, `--no-cache`).
7. **Volume, pause, rotation:** volume buttons on the phone, pausing and resuming video (RTSP FLUSH → on the new branch the player does not stop; worth checking), and whether the audio cuts out while rotating the phone.
8. **mDNS backend on Linux:** the code first tries `avahi-publish`, then `dns-sd`, and finally pure-Rust `mdns-sd`; on Linux it would be good to test all three branches separately (e.g. with `avahi-daemon` stopped → `mdns-sd` fallback).

**B) `crates/litunes-media/src/books/plist_catalog.rs` (UUID fix):**
1. `cargo test -p litunes-media` → the `uuid_v4_format_is_uppercase_and_valid` test should be green (it is green on Windows).
2. **Book upload regression:** upload an EPUB and a PDF (`litunes media add book ...`), then check whether it appears in the phone's Books app and whether `litunes media list book` shows it too. The UUID now comes from the `uuid` crate (uppercase v4), previously it was `/dev/urandom`; the format must be identical.

**C) Features not tested anywhere on Windows, but already working on Linux (not covered by the Windows test):**
- Write operations (upload, delete): music, audiobooks, ringtones, podcasts, movies, photos, playlist creation/renaming/deletion. On Windows we only ran read tests.
- Camera Roll QR import (`litunes media qr-import`) and App `.Trash` emptying (`clean-trash`).
- Backup and restore (`service backup`, `backup-encryption`, `backup-export`), `ifuse` mount, `gphoto2` Camera Roll deletion.
- Wi-Fi device discovery without USB (`litunes service network`): on Windows, connected via USB, it returned `[]`.

**D) Minor cleanup that matters on both platforms:**
- 15 `dead_code` warnings in `litunes-tui`, 16 in `litunes-media` (on Windows, the `mount.rs` symlink functions), 2 `unused_dependencies` (`serde_json` in `litunes-core`, `litunes-core` in `litunes-icloud`). `cargo fix` or manual removal.
- **Important notes for Windows:**
  - On public Wi-Fi (e.g. `Hotspot.StChristophorus_KL`), client isolation (AP isolation) can block the traffic — on your own hotspot or home network it works perfectly.
  - After installing `mpv`, the `C:\Program Files\MPV Player` folder must be in `PATH` (and the TUI must be started from a new terminal).
  - The Windows build is in the `C:\Users\amoln\Tools\litunes-win-target\debug\` folder (so that it does not overwrite the Linux `target/` folder).

### 3.5. Minor Windows observations so far & packaging idea
1. **Mixed slashes in the `icloud status` output (cosmetic):** `C:\Users\amoln\.config/litunes/icloud.json` and `...\litunes/pyicloud` — it works, but it would be nicer with separate `.join("litunes").join("pyicloud")` calls.
2. **Network device discovery (`litunes service network`):** with the phone connected via USB it returned `[]` — worth testing separately over Wi-Fi (without USB)!
3. **Embedding Python/pyicloud for a Windows release:** In the long run, by porting `litunes_backup_export.py` and `litunes_icloud.py` to pure Rust, **a single zero-Python `.exe`** can be achieved; as a quick interim solution, `PyInstaller` or a 15 MB portable `python-embed` can be bundled into the Windows zip.
