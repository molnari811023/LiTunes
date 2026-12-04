# 15 — Phone Preview (Locked / Unlocked Screen — `getWallpaperPreviewImage`)

> **Date:** 2026-12-04  
> **Test:** Unlocking and locking the iPhone multiple times while iMazing's phone preview is visible (`09:28:23 – 09:29:24`)  
> **Test Device:** `iPhone16,2` (1290×2796 px), iOS `27.2.1` (`24B156`), **Developer Mode: OFF!**

---

## 1. Huge Discovery — NOT `idevicescreenshot`, but `springboardservices` `getWallpaperPreviewImage`!

Testing this paid off! iMazing does **NOT** use `idevicescreenshot` (which requires Developer Mode + DeveloperDiskImage on modern iOS), but a modern command of **`com.apple.springboardservices`** that **works WITHOUT Developer Mode**: **`getWallpaperPreviewImage`**!

### Workflow (captured live):

1. iMazing listens for **`com.apple.springboard.DeviceLockStatusChanged`** on `com.apple.mobile.notification_proxy`.
2. On every unlock / lock event (based on `lockdownd` `PasswordProtected` / lock state), it opens **`com.apple.springboardservices`** and sends a single 2-key plist dict:

   - **When locked (`09:28:24`, `09:29:15`, `09:29:23`):**
     ```json
     {
       "command": "getWallpaperPreviewImage",
       "wallpaperName": "lockscreen"
     }
     ```
     → Response: `{'pngData': <PNG bytes>}` (full native-resolution, ~5.16 MB PNG of the lock screen!)

   - **When unlocked (`09:29:08`, `09:29:18`):**
     ```json
     {
       "command": "getWallpaperPreviewImage",
       "wallpaperName": "homescreen"
     }
     ```
     → Response: `{'pngData': <PNG bytes>}` (**1290 × 2796 px**, 8-bit RGBA, ~1.44 MB live-rendered PNG of the home screen / menu — with different SHA256 hashes between consecutive unlocks: `a619fd73...` then `d8d32e6b...`, proving iOS renders it freshly!)

---

## 2. Bonus Catch — Exact Battery Query (`09:28:24`)

The start of the log also captured iMazing's live battery query (`com.apple.mobile.diagnostics_relay`):
```json
{
  "Request": "IORegistry",
  "EntryClass": "IOPMPowerSource"
}
```
This `EntryClass: "IOPMPowerSource"` works uniformly across all iPhone models (charge level, cycle count, `AdapterDetails`, `Current`, `Voltage`, `DesignCapacity`, `NominalChargeCapacity`)!

---

## 3. Linux Implementation (`pymobiledevice3` / `libimobiledevice` / Rust `idevice`)

`com.apple.springboardservices` is a simple `bplist00` request–response protocol (`[u32_be length][bplist00]` — the same `plist_service` framing as `lockdownd` / `diagnostics_relay`):

```python
# Concept on Linux (e.g., pymobiledevice3 / libimobiledevice plist_service):
# 1. StartService("com.apple.springboardservices")
# 2. Send plist:
#      {"command": "getWallpaperPreviewImage", "wallpaperName": "homescreen"}  # or "lockscreen"
# 3. Recv plist -> resp["pngData"]  # ready-to-display 1290x2796 PNG, WITHOUT Developer Mode!
```

> **Why is this much better for a GUI than `idevicescreenshot`?**
> - **Requires neither Developer Mode nor DeveloperDiskImage!**
> - Returns the full-resolution PNG in **~0.5–0.9 seconds** (lockscreen when locked, homescreen when unlocked)!
> - Reacting to `com.apple.mobile.notification_proxy`'s `com.apple.springboard.DeviceLockStatusChanged` event lets a GTK3 GUI immediately switch the phone preview image — just like iMazing!
