# 18 — `rustunes` Playlists + `iDescriptor` / `rsplay` / `shairplay-rust` AirPlay & Crate Reference (`LiTunes`)

> **Date:** 2026-12-09  
> **Sources:** `fbiba/rustunes` (`docs/05-receiver-operations.md`, `catalogue/mutation.rs`), `iDescriptor/iDescriptor` (`Cargo.toml`, `src/airplay_receiver/`, `src/screen_mirroring/`, `src/screenshot.rs`), `iDescriptor/rsplay`, `metaneutrons/shairplay-rust`  
> **Goal:** Consolidate all discovered protocols, cross-platform Rust crates, and licensing rules for **`LiTunes`** (Linux + Windows).

---

## 1. Music Playlists — `rustunes` Protocol (No Frida Capture Needed)

`fbiba/rustunes` (`crates/music-protocol/src/catalogue/mutation.rs` + `docs/05-receiver-operations.md`, Section 4) documents and verifies all three playlist operations on iOS `27.2` (only a dedicated CLI subcommand is missing):

### 1.1 Create Playlist (`insert_playlist`)
```json
{
  "revision": "<current_media_anchor + 1>",
  "timestamp": "<creation_time>",
  "operations": [
    {
      "operation": "update_db_info",
      "pid": "<database_pid>",
      "db_info": { "primary_container_pid": "<existing_primary_container_pid>" }
    },
    {
      "operation": "insert_playlist",
      "pid": "<new_signed_64bit_playlist_pid>",
      "container": {
        "name": "My Playlist",
        "date_created": "<timestamp>",
        "date_modified": "<timestamp>"
      },
      "container_ui": {
        "play_order": 1,
        "album_field_order": 0,
        "repeat_mode": 0,
        "is_reversed": false,
        "shuffle_items": false,
        "has_been_shuffled": false
      },
      "item_to_container": [ "<track_sync_id_1>", "<track_sync_id_2>" ]
    }
  ]
}
```
- `item_to_container` contains the wire PIDs of the tracks (`item_store.sync_id` from `MediaLibrary.sqlitedb`) in exact playback order.
- No audio files or artwork are transferred during a playlist-only sync (only the `.plist` payload + `.cig` signature).

### 1.2 Update / Rename Playlist or Add/Remove Tracks (`update_playlist`)
- There is no separate `add_member` or `remove_member` operation.
- Send the exact same payload structure using **`"operation": "update_playlist"`**, the existing playlist's `pid`, and the **complete, newly ordered `item_to_container` array**.

### 1.3 Delete Playlist (`delete_playlist`)
- Already implemented in `rustunes` (`catalogue/mutation.rs` → `delete_playlists()`):
  ```json
  { "operation": "delete_playlist", "pid": "<playlist_sync_id>" }
  ```
- Deleting a playlist **does NOT delete the tracks inside it** — only the playlist container itself (applies to PC-synced playlists where `sync_id != 0`).

---

## 2. AirPlay on Linux & Windows — Pure-Rust Crates Instead of `UxPlay`

### 2.1 `iDescriptor/rsplay` vs. `metaneutrons/shairplay-rust` Comparison

| Aspect | **`iDescriptor/rsplay`** | **`metaneutrons/shairplay-rust`** (`v0.13.0`, crates.io) |
|---|---|---|
| **Repository** | `https://github.com/iDescriptor/rsplay` | `https://github.com/metaneutrons/shairplay-rust` |
| **Primary Focus** | Dedicated **Screen Mirroring + audio** (used in `iDescriptor`) | Mature **AirPlay 1 + 2 audio** (buffered AAC, 5.1/7.1, resampling) + WIP **Screen Mirroring** (`video` feature) |
| **Leaked Apple `airport.key`?** | **None** (clean implementation using FairPlay `fp-setup` + `0x527FFEE6`) | **Present** (`airport.key` included in repo for AP1 — potential Store/Flathub/DMCA risk) |
| **PIN / iOS 27 Compatibility** | `Features = 0x527FFEE6` (bit 27 OFF — iPhone skips the broken legacy PIN handshake) + persistent `PairingStore` | HomeKit SRP-6a PIN (`3939` / custom PIN); also uses `0x527FFEE6` for video |
| **mDNS (Linux + Windows)** | External crate (`izeroconf` or `mdns-sd`) | Built-in (`mdns-sd` on Linux/Windows, `astro-dnssd` on macOS) |
| **Video Playback** | Raw H.264/HEVC frame callback → **GStreamer** or direct **`mpv`** pipe | `openh264` + `minifb` example |
| **License** | **`GPL-3.0-or-later`** | **`LGPL-3.0-or-later`** *(with FairPlay GPL-origin notice)* |

### 2.2 Licensing & Firewall Rules for `LiTunes`
- Licensing **`LiTunes`** under **`GPL-3.0-or-later`** allows **`rsplay`** (and other GPLv3 crates) to be linked directly into the `LiTunes` binary cleanly and legally, provided copyright notices are preserved and the source code remains open.
- **Required Linux Firewall Ports for AirPlay** (`iDescriptor/AIRPLAY.md`):
  - **TCP:** `7000`, `7001`, `7100`
  - **UDP:** `6000`, `6001`, `7011` (plus `5353` for mDNS)

---

## 3. Additional High-Value Rust Crates from `iDescriptor`'s `Cargo.toml`

All of the following are open-source, **Linux + Windows cross-platform** Rust crates:

1. **`rsplay`** (`https://github.com/iDescriptor/rsplay`) — pure-Rust AirPlay screen mirroring + audio (no `UxPlay` dependency).
2. **`izeroconf`** (`https://github.com/uncor3/izeroconf`, `features = ["pure-rust", "native-backend", "apple-mobile-device-metadata"]`) — pure-Rust mDNS / Bonjour discovery for Linux and Windows.
3. **`ifuse` Rust crate** (`ifuse = "0.1.1"` + **`winfsp-rs`**) — virtual iPhone filesystem mounting directly from Rust on **both Linux and Windows**.
4. **`ipatool-rs`** (`https://github.com/uncor3/ipatool-rs`) — direct `.ipa` downloads from the App Store.
5. **iOS 27+ Native Screen Mirroring + Touch/Mouse Remote Control** (built into the `idevice` Rust crate):
   - `CoreDeviceProxy` → `RsdHandshake` → **`DisplayServiceClient`** (`com.apple.coredevice.displayservice`, HEVC RTP video + AAC-ELD audio)
   - **`UniversalHidServiceClient`** + **`IndigoHidClient`** (touch, scroll, Home, and App Switcher remote input)
   - **`ScreenshotClient`** (`LiveScreen`, 15 FPS screenshot stream)
   - *(Note: These RSD/DDI services require Developer Mode + DeveloperDiskImage; without Developer Mode, `rsplay` AirPlay and `getWallpaperPreviewImage` work out of the box.)*

---

## 4. `LiTunes` Dashboard Fields & Multi-Device Support (Implementation Notes)

1. **`Device Class`:** `lockdownd` → `DeviceClass` (e.g., `"iPhone"`)
2. **`Activation State`:** `lockdownd` → `ActivationState` (e.g., `"Activated"`)
3. **`CPU Model`:** `lockdownd` → `HardwarePlatform` (e.g., `"t8130"` → lookup table `"Apple A17 Pro"`), plus `CPUArchitecture` (`"arm64e"`), `ChipID` (`0x8130`), and `HardwareModel` (`"D84AP"`)
4. **`Jailbreak Check`:** Attempt `lockdownd.start_service("com.apple.afc2")` + query `installation_proxy` for `Cydia` / `Sileo` / `Zebra` bundle IDs → report `Yes` if any exist, otherwise `No`
5. **Multi-iOS Device Handling:** `usbmuxd` `ListDevices` (`idevice_id -l`) → active `UDID` selection + `--udid <UDID>` flag across all commands
