# 20 — `LiTunes` Code Audit, Cross-Note Reconciliation & Architectural Design Considerations

- **Date:** 2026-12-09
- **Reviewed Baseline:** `molnari811023/LiTunes` (`6158d81`, v0.1.0, MIT) + reverse-engineering notes `00`–`19`
- **Goal:** Document concrete code issues, cross-platform (Linux + Windows) pitfalls, and licensing/architecture trade-offs before expanding the core engine and starting the GUI / `0.2.0` milestone.

> **Status 2026-12-11:** The project is now licensed under **`GPL-3.0-or-later`** (`Cargo.toml`, `LICENSE`), so linking `rsplay` is license-compatible and the MIT options in §2.1 are historical. The `safe_name` bug in §1.1 is fixed (`litunes_core::sanitize_filename`, commit `246fb59`); the audit text below is kept for the historical record.

---

## 1. Concrete Code Issues & Cross-Platform Pitfalls

### 1.1. Illegal Windows Filename Characters (`safe_name` Bug) — **Fixed**
- **Location:** `crates/litunes-media/src/mount.rs` (lines 31–43), as well as filename-sanitizing helpers across export paths.
- **Issue:** `safe_name()` currently replaces only `/` with `_`.
- **Status:** Fixed in `246fb59` — `safe_name` now delegates to `litunes_core::sanitize_filename`, which replaces all nine disallowed characters, trims trailing dots/spaces, and protects Windows reserved device names. Kept below as historical context.
- **Why this fails on Windows:** Windows NTFS disallows `\`, `:`, `*`, `?`, `"`, `<`, `>`, and `|`, forbids trailing periods (`.`) and spaces, and reserves device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`). Track or album titles such as `"AC/DC - Live: 1991?"` trigger `OS Error 123` (`ERROR_INVALID_NAME`) during export or mount operations on Windows.
- **Fix:** Replace all nine disallowed characters with `_`, strip trailing `.` and whitespace, and prefix reserved device names with `_` (portable across both Linux and Windows).

### 1.2. Hardcoded Developer & Linux-Specific Paths Remaining in Source
- `crates/litunes-icloud/src/lib.rs:126` → `PathBuf::from("<USER_HOME>/Projektek/LiTunes/litunes_icloud.py")`
- `crates/litunes-service/src/backup_firmware.rs:74` → `PathBuf::from("<USER_HOME>/Projektek/LiTunes").join(name)`
- `apps/litunes-cli/src/main.rs` (2 occurrences) and `apps/litunes-tui/src/main.rs` (5 occurrences) → hardcoded `"/tmp/..."` instead of `std::env::temp_dir()`.
- **iCloud cookie directory (`crates/litunes-icloud/src/lib.rs:82-87`):** currently points directly to `~/.local/share/conky-nextgen/pyicloud`.
  - **Design note:** Standalone `LiTunes` users—especially on Windows—will not have a `conky-nextgen` directory.
  - **Recommended fix:** Use a dedicated `LiTunes` default path (`~/.local/share/litunes/pyicloud` on Linux, `%LOCALAPPDATA%\LiTunes\pyicloud` on Windows), treating `conky-nextgen/pyicloud` only as an optional fallback/import source if present.

### 1.3. Windows `symlink_file` Privilege Pitfall (`crates/litunes-media/src/mount.rs:10-17`)
- **Issue:** `mount.rs` invokes `std::os::windows::fs::symlink_file` on Windows to construct the virtual media tree.
- **Pitfall:** Creating symlinks on Windows requires Administrator privileges or Windows Developer Mode (`ERROR_PRIVILEGE_NOT_HELD`, OS error `1314`), failing for standard users. Furthermore, `ifuse` is not available on Windows (`WinFsp` + `winfsp-rs` is required instead; see Note #19, Section 6.10).
- **Fix:** Implement Windows drive mounting via `WinFsp` (without symlinks) or guard the symlink-tree mount path cleanly on Windows and guide users toward direct export (`download`).

### 1.4. `.unwrap()` Calls in File Parsers (TUI / GUI Crash Risk)
- **Location:** `crates/litunes-media/src/books/epub.rs` (4 calls), `pdf.rs` (2 calls), `plist_catalog.rs` (6 calls).
- **Issue:** Malformed or non-standard EPUB/PDF files or unexpected iOS plists can panic `litunes-tui` (potentially leaving the terminal in raw mode).
- **Fix:** Replace all 12 `.unwrap()` calls with proper error propagation (`.context("...")?` / `ok_or_else(...)`).

### 1.5. External `libimobiledevice` CLI Dependencies in Python Scripts (Windows Fragility)
- Although the Rust layer targets pure-Rust `idevice` across platforms, several helper paths still shell out to external tools:
  - `scripts/litunes_backup.py` (`run`) invokes external `idevicebackup2`.
  - `scripts/litunes_firmware.py` invokes external `idevice_id -l`, `ideviceinfo -u ... -x`, and `idevicerestore`.
  - `crates/litunes-media/src/afc_io.rs` invokes external `gphoto2` for Camera Roll deletion.
- **Remediation path:**
  1. Remove `idevice_id` and `ideviceinfo` calls from `scripts/litunes_firmware.py`—Rust `litunes-core` already holds the `UDID` and `ProductType` and can pass them directly as arguments.
  2. With `idevice`'s `mobilebackup2` feature already enabled in `Cargo.toml`, migrating backup execution and password management (`ChangePassword`, Wi-Fi backup) to pure-Rust `idevice::mobilebackup2` removes the need for `idevicebackup2.exe` on Windows, while keeping `litunes_backup_export.py` (KeyBag decryption + SQLite/Notes/WhatsApp export) portable via `cryptography`.

### 1.6. `InstantAmperage` Sign Handling in Battery Diagnostics
- Based on `AppleSmartBattery` / `IOPMPowerSource` behavior on iOS, `InstantAmperage` can appear as an unsigned 16-bit/64-bit two's-complement value (`> 32767 && <= 65535 → ma - 65536`, or signed width conversion edge cases). Verify `litunes-service/src/lib.rs` and `extra_diag.rs` to ensure discharging current renders with the proper sign and magnitude.

---

## 2. Architecture & Strategic Decisions

### 2.1. License Decision: `MIT` vs. `GPL-3.0` for AirPlay (`rsplay`) — **Resolved**
> **Resolved 2026-12-11:** `LiTunes` is now **`GPL-3.0-or-later`** (`Cargo.toml`, `LICENSE`), so `rsplay` (GPL-3.0-or-later) can be linked directly and the crate is vendored under `vendor/rsplay`. The MIT analysis below is historical.

`LiTunes` was licensed under **MIT** at audit time (`LICENSE` and `Cargo.toml`), whereas pure-Rust AirPlay candidates carry copyleft licenses:
- **`iDescriptor/rsplay`:** **`GPL-3.0-or-later`** (no leaked `airport.key`, supports H.264/HEVC + audio, modern PIN-less handshake).
- **`metaneutrons/shairplay-rust`:** **`LGPL-3.0-or-later`** (includes an embedded `airport.key` and video support is still WIP).

Three viable options:
1. **Option A — Keep `LiTunes` under `MIT`, run AirPlay as a separate optional binary (`litunes-airplay`):**
   - Package `litunes-airplay` (`rsplay`-based) as a standalone `GPL-3.0-or-later` binary/repository spawned as an external process by `LiTunes` (similar to `ipatool` or `ffmpeg`), keeping the core `LiTunes` repository pure MIT.
2. **Option B — Re-license `LiTunes` under `GPL-3.0-or-later`:**
   - Allows linking `rsplay` (and other GPL-3.0 crates) directly into `LiTunes` binaries without process separation, at the cost of prohibiting proprietary/closed-source derivative GUIs.
3. **Option C — Custom MIT AirPlay implementation:**
   - High engineering effort; not warranted while `rsplay` is readily available.

### 2.2. Wi-Fi Connectivity & Multi-Device Handling
Although `idevice`'s `heartbeat` and `mdns` features are enabled in `Cargo.toml`, `crates/litunes-core/src/lib.rs` still defaults to `UsbmuxdConnection::default()`. Four requirements verified in Note #19 apply when wiring up Wi-Fi:

1. **USB-initiated Wi-Fi enablement:** `lockdownd` `SetValue` (`Domain: "com.apple.mobile.wireless_lockdown"`, `Key: "EnableWifiConnections"`, `Value: true/false`) — expose as a toggle in the `Service` menu.
2. **mDNS discovery + direct TCP `62078` + mandatory `com.apple.mobile.heartbeat`:** Over Wi-Fi, omitting the 10-second `Marco` ↔ `Polo` keepalive causes iOS to drop the session.
3. **Honor `EnableServiceSSL` per service over network/Wi-Fi:** Over USB (`usbmuxd`), `afc` and `installation_proxy` are plaintext; over Wi-Fi/TCP, iOS returns `"EnableServiceSSL": true` for all services. Always inspect `StartService` responses rather than hardcoding transport security.
4. **Prefer USB over Wi-Fi by default:** When a device is reachable over both USB and Wi-Fi, `connect_provider(udid)` should prefer USB (higher throughput and stability) and fall back to Wi-Fi only when USB is absent or `--wifi` is explicitly requested.
- **Multi-device support:** `litunes-core` already accepts `udid: Option<&str>`, so audit any `.get(0)` assumptions in `litunes-media` and add a quick device selector to the TUI header.

### 2.3. Photo Import: Two Distinct Modes for Two Distinct Workflows
- **USB `com.apple.atc` (`photos_sync.rs`):** Syncs into albums over USB without a QR code, but items are read-only ("From Mac") and cannot be deleted directly on the device.
- **Wi-Fi QR + Local HTTP (`:8080`) + Apple Shortcut (Note #19, Section 6.8):** A compact local HTTP server + terminal/GUI QR code imports photos and videos directly into the iPhone's editable/deletable **Camera Roll (Recents)**.
- **Decision:** Keep both workflows distinct in the UI (`Sync Album [USB]` vs. `Import to Camera Roll [QR/Wi-Fi]`).

### 2.4. Clear UX for Developer Mode-Gated Features
Live testing (Note #19, Sections 6.4 and 6.7) confirmed that on modern iOS (17+ / 27.x), **Live Screen (USB), DDI Screenshot, and Virtual GPS Location** require **Developer Mode** + DDI.
- Query `com.apple.security.mac.amfi` → `DeveloperModeStatus` on connect.
- When `false`, explain clearly that Developer Mode is required instead of failing opaquely, and offer a **Reveal Developer Mode Menu** action (`com.apple.amfi.lockdown` → `{"action": 0}`) to expose the hidden toggle on the device.

### 2.5. Repository Hygiene & Release Build Flags
- **Prebuilt packages in Git:** `litunes-0.1.0-1-x86_64.pkg.tar.zst` (~9.3 MB) and `python-pyicloud-2026.11.2-1-any.pkg.tar.zst` (~1.7 MB) are currently tracked in Git, adding ~11 MB per release to repository history. Move built artifacts to GitHub Releases / a custom package repo and keep only `PKGBUILD` files in Git.
- **CPU target for release builds:** The `iDescriptor` AVX-512 crash (`0xc000001d`, `vmovdqu64 zmm0` in Note #19, Section 6.2) underscores why release binaries for Linux and Windows must **never** be compiled with `-C target-cpu=native`; stick to portable `x86-64` / `x86-64-v2` targets.

---

## 3. Reconciling Earlier Notes & `README.md`

1. **Windows Apple driver guidance (Note #17 & `README.md` vs. Note #19):**
   - `README.md` currently leads with the Microsoft Store `Apple Devices` app (`winget install 9NP83LWLPZ9K`).
   - **Clarification:** For USB-only usage, Store `Apple Devices` (`AppleMobileDeviceProcess.exe`) works provided `LiTunes` checks TCP port `127.0.0.1:27015` rather than the `Apple Mobile Device Service` Windows service name. For Wi-Fi / Bonjour / AirPlay, `Bonjour64.msi` is required, and installing classic `AppleMobileDeviceSupport64.msi` alongside Store `Apple Devices` causes a port `27015` conflict until reboot. Document this as an explicit either/or choice.
2. **Windows Firewall (`Public` profile) + USB Tethering + Bonjour:**
   - When USB tethering (`<TETHER_SUBNET>.2`, `Public` network profile) and Wi-Fi are both active, `mDNSResponder` may bind primarily to the USB tethering interface (`UDP 5353`), and Windows Firewall on a `Public` profile can block inbound AirPlay or HTTP `:8080` traffic unless a firewall rule or `Private` profile is used.
3. **Exclude `MobileGestalt`:**
   - `diagnostics_relay` `MobileGestalt` returns `MobileGestaltDeprecated` on iOS `27.2.1` (Note #19, Section 6.6). Keep hardware and battery queries strictly on `lockdownd` `GetValue` and `diagnostics_relay` `IORegistry` (`IOPMPowerSource` / `AppleSmartBattery`).

---

## 4. Next-Step Checklist for `LiTunes` `0.2.0`

- [ ] Music playlists (`insert_playlist` / `update_playlist` / `delete_playlist`, Note #18)
- [ ] Wi-Fi Sync toggle (`EnableWifiConnections = true/false`) + `mDNS` + `heartbeat` + USB-first selection (Note #19)
- [ ] Dashboard fields: `DeviceClass`, `ActivationState`, `HardwarePlatform` → CPU lookup, two-step jailbreak check (`afc2` + `../../../..//bin`), `DeveloperModeStatus` + `amfi.lockdown` (`{"action": 0}`) (Notes #18 & #19)
- [ ] Camera Roll photo/video import (local HTTP server + QR code + Apple Shortcut, Note #19, Section 6.8)
- [ ] Port `conky-nextgen` utilities: `IPHONE_MODELS` table through `iPhone 17 Air`, USB 2.0 vs. 3.2 speed + MFi fast-charge status, and App Documents `.Trash` / `.Trashes` cleanup (Note #19, Section 7)
- [x] Code cleanup: Windows-safe filenames in `safe_name()`, resolve script paths, and vendor `rsplay` under `vendor/rsplay` (no external path dependency); replace production `.unwrap()` calls
- [x] Decide AirPlay (`rsplay`) licensing approach — resolved as `GPL-3.0-or-later` (see §2.1)
