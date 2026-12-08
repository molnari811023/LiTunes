# 17 — Windows Apple Drivers & Components (`iMazing` Downloads + `AppleDrivers64.zip` Contents)

> **Date:** 2026-12-08  
> **Source:** `C:\ProgramData\DigiDNA\iMazing\MobileDevice\log.txt`, `version.xml`, and `AppleDrivers64.zip`  
> **Goal:** Exact Windows USB driver and `usbmuxd` requirements for cross-platform **`LiTunes`**.

---

## 1. What Does iMazing Download on Windows?

The `iMazing Mobile Device Installer` downloads 3 packages:

### 1.1 Apple iTunes UWP/MSIX Package (Microsoft Store CDN)
- **Package:** `AppleInc.iTunes_12139.12003.62022.0_neutral_~_nzyj5cx40ttqa` *(Microsoft Store Product ID: `9PB2MZ1ZMB1S`)*
- **Dependency:** `Microsoft.VCLibs.140.00.UWPDesktop_14.0.33728.0_x64__8wekyb3d8bbwe`
- **Source:** Microsoft Store FE3 API → expiring `http://tlu.dl.delivery.mp.microsoft.com/filestreamingservice/files/...` URLs.
- **Extracted contents (`C:\ProgramData\DigiDNA\iMazing\MobileDevice\Current\`):**
  - `AppleMobileDeviceProcess.exe` (provides Windows `usbmuxd` on `127.0.0.1:27015` when Apple Mobile Device Service is not installed)
  - `MobileDevice.dll`, `AirTrafficHost.dll`, `CoreFoundation.dll`, `CFNetwork.dll`, `dnssd.dll`, `iTunesUWP.dll`, etc.

### 1.2 Apple USB + Ethernet Drivers (`AppleDrivers64.zip`, 5,331,236 bytes)
- **Direct URL:**
  ```text
  https://downloads.imazing.com/windows/apple/drivers/AppleDrivers64.zip
  ```
- **Exact file list inside the ZIP (only the 2 signed Apple Windows x64 kernel drivers — does NOT include `usbmuxd` / `AppleMobileDeviceService.exe`):**
  ```text
  AppleDrivers64/
  ├── Drivers/                        # Apple Mobile Device USB Driver (for iPhone USB communication)
  │   ├── usbaapl64.sys     (54,784 B)
  │   ├── usbaapl64.inf      (5,729 B)
  │   ├── usbaapl64.cat     (14,353 B)
  │   └── usbaaplrc.dll  (6,112,072 B)
  └── NetDrivers/                     # Apple Mobile Device Ethernet (for USB Tethering)
      ├── netaapl64.sys     (23,040 B)
      ├── netaapl64.inf      (4,215 B)
      ├── netaapl64.cat     (10,247 B)
      └── WdfCoInstaller01009.dll (1,721,576 B)
  ```
  *(Install as Administrator: `pnputil /add-driver usbaapl64.inf /install`.)*

---

## 2. What Does `LiTunes` Actually Need on Windows?

Because **`LiTunes`** uses the pure-Rust `idevice` crate, it **does NOT need** the proprietary Apple DLLs (`MobileDevice.dll`, `AirTrafficHost.dll`, `CoreFoundation.dll`)!

On Windows, `LiTunes` only requires **2 components**:
1. **Apple USB Driver (`usbaapl64.sys`)**
2. **An active `usbmuxd` daemon listening on `127.0.0.1:27015`** (`Apple Mobile Device Service` / `AppleMobileDeviceProcess.exe`)

### Recommended Official Apple Options for Windows Users (No Third-Party Server Needed)

| Option | How | What It Installs |
|---|---|---|
| **1. Microsoft Store Apple Devices / iTunes (1 command)** | `winget install 9NP83LWLPZ9K` (Apple Devices) or `winget install Apple.iTunes` | Official USB driver (`usbaapl64.sys`) + `usbmuxd` (`127.0.0.1:27015`), auto-updated via Store. |
| **2. Only `AppleMobileDeviceSupport64.msi` (without full iTunes)** | Official Apple download: `https://www.apple.com/itunes/download/win64` (`iTunes64Setup.exe`) → extract with 7-Zip → install only `AppleMobileDeviceSupport64.msi` (`msiexec /i AppleMobileDeviceSupport64.msi /qb`). | Installs the official `usbaapl64.sys` driver **AND** the `Apple Mobile Device Service` (`127.0.0.1:27015`) Windows service — without installing iTunes itself. |
| **3. `usbaapl64.inf` only (`AppleDrivers64.zip`)** | `pnputil /add-driver usbaapl64.inf /install` | **Note:** Installs only the kernel driver, NOT `usbmuxd` (`27015`) — still requires `AppleMobileDeviceService.exe`, `AppleMobileDeviceProcess.exe`, or a `libusb`-based Windows `usbmuxd`. |

---

## 3. Original `C:\ProgramData\DigiDNA\iMazing\MobileDevice\log.txt`

```text
iMazing Mobile Device Installer:
- ForceInstall=false
- ForceUpdate=false
- Silent=false
--------------------------------
Looking for latest mobile device components
Get latest Mobile Device Info
No existing mobile device package version.
Found main package: AppleInc.iTunes_12139.12003.62022.0_neutral_~_nzyj5cx40ttqa
Found dependency package: Microsoft.VCLibs.140.00.UWPDesktop_14.0.33728.0_x64__8wekyb3d8bbwe
Mobile device integrity check failed: C:\ProgramData\DigiDNA\iMazing\MobileDevice\Current
Download package: http://tlu.dl.delivery.mp.microsoft.com/filestreamingservice/files/27ca12bc-f81d-45ff-95d0-12ad79f15735?... to ...\Temp\Dependencies.zip
Download package: http://tlu.dl.delivery.mp.microsoft.com/filestreamingservice/files/46942e1e-009f-442a-a195-206ff81944fa?... to ...\Temp\MobileDevice.zip
Extracting mobile device packages
Mobile device integrity check succeeded: C:\ProgramData\DigiDNA\iMazing\MobileDevice\Temp\MobileDevice
Checking Apple Drivers
Apple Drivers are not installed.
Download package: https://downloads.imazing.com/windows/apple/drivers/AppleDrivers64.zip to C:\ProgramData\DigiDNA\iMazing\MobileDevice\Temp\AppleDrivers.zip
Installing Apple Drivers
Checking Apple Drivers
Apple Drivers installed.
Apple Drivers have been installed successfuly.
Apple components have been successfully installed.
```
