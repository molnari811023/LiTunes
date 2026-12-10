# 19 — `iDescriptor` (Windows) Technical Notes: Dependencies, Installers, Windows Pitfalls & Live Frida Network Analysis

- **Date:** 2026-12-09
- **Tested Application:** `iDescriptor` (`C:\Program Files\iDescriptor\idescriptor.exe`, Rust `idevice` + Qt UI)
- **Test Device:** `iPhone16,2` (iPhone 15 Pro Max), iOS `27.2.1`, UDID `<UDID>`, Developer Mode = OFF
- **Frida Capture Script:** `<USER_HOME>\apple-books-frida\04_idescriptor_capture.py` (11/11 hooks active: `ws2_32.dll` + `libssl-3-x64.dll`)
- **Raw Capture Log:** `<USER_HOME>\apple-books-frida\captures\20261209_080158_19_idescriptor\readable.log` (494 events, ~83 KB)

---

## 1. Standalone Windows Installers (`LiTunes` Offline / Setup Bundle)

All four components are staged cleanly in `<USER_HOME>\Desktop\`:

| File | Size | Version / Contents | Purpose |
|---|---:|---|---|
| `AppleDrivers64.zip` | 5,331,236 B | `usbaapl64` + `netaapl64` kernel drivers (iMazing CDN) | USB/Ethernet kernel drivers only (`usbmuxd` is NOT included) |
| `AppleMobileDeviceSupport64.msi` | 34,398,208 B | v20.0.1.47 (official Apple `iTunes64Setup.exe /extract`) | `Apple Mobile Device Service` (`usbmuxd` on `127.0.0.1:27015`) + Apple USB drivers |
| `Bonjour64.msi` | 2,682,368 B | v3.0.0.10 (Apple Bonjour) | `Bonjour Service` (`mDNSResponder.exe`) — Wi-Fi devices, mDNS service discovery, AirPlay advertisement |
| `winfsp-2.1.25156.msi` | 2,191,360 B | WinFsp v2.1.25156 (GitHub release) | **Optional** — mount iPhone filesystem as a Windows drive letter (`FUSE3` / `ifuse` equivalent on Linux) |

---

## 2. How `iDescriptor` Installs Dependencies (Scripts & URLs)

`iDescriptor`'s installation directory (`C:\Program Files\iDescriptor\`) includes three external installer scripts. Exact sources and behavior:

### 2.1. Apple Mobile Device Support + USB & Ethernet Drivers (`install-apple-drivers.ps1`)
Upstream reference: `https://github.com/NelloKudo/Apple-Mobile-Drivers-Installer`

1. **Download and extract official 64-bit Apple iTunes (as Administrator):**
   - URL: `https://www.apple.com/itunes/download/win64` → `%TEMP%\AppleDriTemp\iTunes64Setup.exe`
   - Extract: `iTunes64Setup.exe /extract` (extracts `AppleMobileDeviceSupport64.msi`, `Bonjour64.msi`, `AppleApplicationSupport64.msi`, `iTunes64.msi`)
   - Silent install: `AppleMobileDeviceSupport64.msi /qn`
2. **Download Apple USB and Apple Mobile Device Ethernet drivers directly from Microsoft Update Catalog:**
   - Apple USB Driver (`486.0.0.0`):
     `https://catalog.s.download.windowsupdate.com/d/msdownload/update/driver/drvs/2020/11/01d96dfd-2f6f-46f7-8bc3-fd82088996d2_a31ff7000e504855b3fa124bf27b3fe5bc4d0893.cab`
   - Apple Mobile Ethernet USB Driver (`1.8.5.1`):
     `https://catalog.s.download.windowsupdate.com/c/msdownload/update/driver/drvs/2017/11/netaapl_7503681835e08ce761c52858949731761e1fa5a1.cab`
   - Extract: `expand.exe -F:* *.cab %TEMP%\AppleDriTemp`
   - Install all `.inf` files: `pnputil /add-driver *.inf /install`
3. **Cleanup:** removes `%TEMP%\AppleDriTemp`.

> **Tip for `LiTunes`:** Because `iTunes64Setup.exe /extract` already includes both the official Apple-signed `Bonjour64.msi` and `AppleMobileDeviceSupport64.msi`, the `LiTunes` Windows setup can obtain both from a single official Apple download without relying on a third-party GitHub mirror for Bonjour.

### 2.2. Bonjour Service (`install-bonjour.ps1`)
- Download URL: `https://github.com/tempx-x/bonjour-sdk/raw/refs/heads/main/bonjoursdksetup.exe`
- Verified SHA-256: `72AD5A8DA765427169C3126919A9AED6A8489F306C2461D62A13B92CAD8B8C00`
- Extract using built-in Windows `tar.exe`:
  `C:\Windows\System32\tar.exe -xf bonjoursdksetup.exe -C <temp> "Bonjour64.msi"`
- Install: `msiexec.exe /i Bonjour64.msi /qn /norestart`
- Accepted exit codes: `0`, `1641`, `3010` (success / reboot required).
- Installed Windows service: **`Bonjour Service`** (`C:\Program Files\Bonjour\mDNSResponder.exe`, `StartType: Automatic`).

### 2.3. WinFsp (`install-win-fsp.silent.bat`)
- Download URL: `https://github.com/winfsp/winfsp/releases/download/v2.1/winfsp-2.1.25156.msi`
- Download: `curl -L -o "%TEMP%\winfsp-install\winfsp-2.1.25156.msi" "<URL>"`
- Silent install: `msiexec /i winfsp-2.1.25156.msi /quiet /norestart`
- In `iDescriptor`'s Rust code, `ifuse` (`0.1.1`) + `winfsp-rs` mounts the AFC filesystem as a drive letter.

---

## 3. Critical Windows Pitfalls (Verified Live — Required for `LiTunes`)

### 3.1. Why Starting `Apple Mobile Device Service` Returned `elevated command with status exit code 1`
Live diagnostics (`Get-NetTCPConnection -LocalPort 27015` + `Get-Process` + `Get-Service`) pinpointed the cause:

1. **Port `127.0.0.1:27015` (`usbmuxd`) was ALREADY bound:**
   - The port showed `Listen` plus 8 active `Established` connections.
   - Owning process: **`AppleMobileDeviceProcess.exe`** (PID `14260`), spawned by **`AppleMobileDeviceLauncher.exe`** (PID `14236`), path:
     `C:\Program Files\WindowsApps\AppleInc.AppleDevices_...\AppleMobileDeviceProcess.exe`
   - This is the background daemon of the **Microsoft Store Apple Devices app** (running as a user-space background process rather than a classic Windows Service).
2. **The classic `Apple Mobile Device Service`** (`C:\Program Files\Common Files\Apple\Mobile Device Support\AppleMobileDeviceService.exe`, `StartType: Automatic`) was installed, but remained **`Stopped`** because binding `127.0.0.1:27015` conflicted with the Store's `AppleMobileDeviceProcess.exe` → `exit code 1`.
3. **Key takeaways:**
   - **Device communication works with either daemon** (`idescriptor.exe` communicated over it without issue).
   - **However, `iDescriptor`'s network/Wi-Fi workflow remains blocked until the classic `Apple Mobile Device Service` is running:** its dependency check explicitly requires the Windows Service state (`Apple Mobile Device Service` == `Running`), so even when the Store's `AppleMobileDeviceProcess.exe` is listening on port `27015`, network features will not start under it.
   - **How `LiTunes` should handle this:**
     1. First attempt a TCP connection to `127.0.0.1:27015` (or send a `usbmuxd` `ListDevices` request). If it responds, **ready to go** — regardless of whether the classic MSI Service or Microsoft Store Apple Devices is providing `usbmuxd`.
     2. Only prompt to install/start `AppleMobileDeviceSupport64.msi` if port `27015` is unreachable.
   - **Using the classic `Apple Mobile Device Service` on that system (TESTED & VERIFIED):**
     - **A standard Windows reboot resolved it cleanly:** at boot, `StartType: Automatic` Windows services start before the Microsoft Store user-space `AppleMobileDeviceProcess.exe`:
       - `Apple Mobile Device Service` → **Running** (`Automatic`), `AppleMobileDeviceService` (PID `4856`) cleanly bound **`127.0.0.1:27015`** (`Listen`)
       - `Bonjour Service` → **Running** (`Automatic`), `mDNSResponder` (PID `4872`)
       - `WinFsp.Launcher` → **Running** (`Automatic`)
       - The Store's `AppleMobileDeviceProcess.exe` did not start alongside it.
     - *(If a port conflict still occurs on a user's machine, uninstalling the Microsoft Store Apple Devices app permanently resolves it.)*

### 3.2. Windows Security — LSA Protection Warning (`mdnsNSP.dll`)
- After installing Bonjour, Windows 11 displayed a warning that loading `mdnsNSP.dll` was blocked (LSA Protection / Local Security Authority protection).
- **What happens:** `Bonjour64.msi` registers `mdnsNSP.dll` (Winsock Namespace Provider for `.local` name resolution). Windows 11 LSA protection prevents non-Microsoft-signed DLLs from loading into the protected `lsass.exe` process.
- **Resolution:**
  - **Do NOT disable LSA Protection.** Dismiss/ignore the warning.
  - **`Bonjour Service` (`mDNSResponder.exe`) still runs normally**, and DNS-SD / mDNS browsing, Wi-Fi device discovery, and AirPlay advertisement (`dns_sd.dll` / `izeroconf` / `mdns-sd`) work as expected.

---

## 4. Live Frida Network Capture Analysis (`idescriptor.exe` — 494 Events)

`04_idescriptor_capture.py` captured both plain TCP (`ws2_32.dll`) and TLS-encrypted (`libssl-3-x64.dll` — `SSL_write_ex` / `SSL_read_ex`) traffic, decoding plist and AFC payloads.

### 4.1. Startup, `usbmuxd` Listener & Update Check (`08:03:30`)
1. **`usbmuxd` event listener thread (`127.0.0.1:27015`):**
   - Sends: `{"MessageType": "Listen"}`
   - Response: `{"MessageType": "Result", "Number": 0}`
   - Remains open to receive USB attach/detach events (`Attached` / `Detached`).
2. **Local socket + GitHub update check:**
   - `SOCK_BIND 127.0.0.1:34254` (internal IPC / local listener)
   - `TCP_CONNECT 140.82.121.6:443` (GitHub API — release/update check).

### 4.2. Device Attach & Lockdown Handshake (`08:03:48.055`)
1. `usbmuxd` reports device attachment:
   ```json
   {
     "MessageType": "Attached",
     "DeviceID": 1,
     "Properties": {
       "ConnectionType": "USB",
       "DeviceID": 1,
       "LocationID": 0,
       "ProductID": 4776,
       "SerialNumber": "<UDID>"
     }
   }
   ```
2. `ReadPairRecord` (`PairRecordID = <UDID>`) → returns the 13,270-byte `PairRecordData` plist (`HostCertificate`, `DeviceCertificate`, `HostPrivateKey`, `HostID`, `SystemBUID`).
3. `ListDevices` (`ClientVersionString: "idevice-rs"`, `kLibUSBMuxVersion: 3`).
4. `Connect` (`DeviceID: 1`, `PortNumber: 32498` — `62078` (`lockdownd`) in network byte order: `htons(62078) = 0x7EF2 = 32498`).
5. Plaintext `lockdownd`:
   - `{"Label": "iDescriptor", "Request": "GetValue", "Key": "ProductVersion"}` → `"27.2.1"`
   - `{"Label": "iDescriptor", "Request": "StartSession", "HostID": "...", "SystemBUID": "..."}` → `{"EnableSessionSSL": true, "SessionID": "..."}`
6. After TLS handshake (`SSL_WRITE_EX` / `SSL_READ_EX`):
   - `{"Label": "iDescriptor", "Request": "GetValue"}` (empty domain/key) → full ~8.6 KB device summary plist (`ActivationState`, `DeviceClass`, `HardwarePlatform`, `ProductType`, `DeviceName`, `SerialNumber`, `WiFiAddress`, `BluetoothAddress`, etc.).

### 4.3. Enabling Wi-Fi Connections Automatically (`08:03:48.649`)
Upon USB connection, `iDescriptor` automatically sent a `lockdownd` `SetValue` request over the encrypted SSL session:

```json
{
  "Label": "iDescriptor",
  "Request": "SetValue",
  "Domain": "com.apple.mobile.wireless_lockdown",
  "Key": "EnableWifiConnections",
  "Value": true
}
```
Response:
```json
{
  "Domain": "com.apple.mobile.wireless_lockdown",
  "Key": "EnableWifiConnections",
  "Request": "SetValue",
  "Value": true
}
```
- **Why this matters for `LiTunes`:**
  - No special workaround is needed to enable Wi-Fi syncing.
  - A single `lockdownd` `SetValue` call for `EnableWifiConnections = true` under domain `com.apple.mobile.wireless_lockdown` enables Wi-Fi `lockdownd` / `usbmuxd` connections (advertised via mDNS `_apple-mobdev2._tcp.local.`).
  - Test/read via Linux CLI:
    ```bash
    ideviceinfo -q com.apple.mobile.wireless_lockdown -k EnableWifiConnections
    ```
  - Via Rust `idevice` crate: `lockdown_client.set_value("EnableWifiConnections", true.into(), Some("com.apple.mobile.wireless_lockdown")).await`.
  - Can also be toggled off with `Value: false` (useful as a toggle in `LiTunes`).

### 4.4. Jailbreak Detection — Two-Step Check (`08:03:48.326`)
`iDescriptor` checks jailbreak status using two sequential checks:
1. **Check 1 (`com.apple.afc2`):**
   - Sends: `{"Request": "StartService", "Service": "com.apple.afc2"}`
   - Unjailbroken iOS responds: `{"Error": "InvalidService", "Request": "StartService", "Service": "com.apple.afc2"}`
   - If the service starts (returns a port), `afc2` (Apple File Conduit "2") is installed → **Jailbroken = Yes**.
2. **Check 2 (standard `com.apple.afc` path-traversal probe):**
   - On the open `com.apple.afc` channel (port `57346`, `htons` = `736`), sends:
     - `[AFC op=11]` (`AFC_OP_GET_DEVINFO`) → succeeds (`op=2`)
     - `[AFC op=3]` (`AFC_OP_READ_DIR`) path: **`../../../..//bin`**
   - On stock iOS, sandboxed AFC rejects it (`op=1`, error status) → **Jailbroken = No**. If `/bin` is readable, root filesystem access is exposed → **Jailbroken = Yes**.

### 4.5. Querying Developer Mode Status Cleanly (`08:03:48.348`)
Instead of probing developer services, query `lockdownd` directly:
```json
{
  "Label": "iDescriptor",
  "Request": "GetValue",
  "Domain": "com.apple.security.mac.amfi",
  "Key": "DeveloperModeStatus"
}
```
Response:
```json
{
  "Domain": "com.apple.security.mac.amfi",
  "Key": "DeveloperModeStatus",
  "Request": "GetValue",
  "Value": false
}
```
> On Linux: `ideviceinfo -q com.apple.security.mac.amfi -k DeveloperModeStatus`

### 4.6. Storage Breakdown (`08:03:48.332` – `08:03:49.776`)
Combines three sources for the storage bar:
1. **System + total free/used space (`lockdownd`):**
   - `{"Label": "iDescriptor", "Request": "GetValue", "Domain": "com.apple.disk_usage"}` → ~16 KB response (`TotalDiskCapacity`, `TotalDataCapacity`, `TotalDataAvailable`, `AmountDataAvailable`, `AmountDataReserved`, `PhotoUsage`, `MediaCacheUsage`, `MobileApplicationUsage`, etc.).
2. **Installed app storage (`com.apple.mobile.installation_proxy`):**
   - `StartService("com.apple.mobile.installation_proxy")` → port `57356` (no SSL).
   - Request (filtered to 2 attributes for fast lookup):
     ```json
     {
       "Command": "Browse",
       "ClientOptions": {
         "ApplicationType": "User",
         "ReturnAttributes": ["StaticDiskUsage", "DynamicDiskUsage"]
       }
     }
     ```
   - Returned in batches of 10 (`Status: "BrowsingApplications"`, `CurrentList: [{"StaticDiskUsage": ..., "DynamicDiskUsage": ...}]`), ending with `{"Status": "Complete"}`.
3. **Photos database (`com.apple.afc`):**
   - `AFC op=10` (stat) + `op=13` (open) + `op=15` (read) + `op=20` (close) on:
     - `/PhotoData/Photos.sqlite`
     - `/PhotoData/Photos.sqlite-wal`
     - `/PhotoData/Photos.sqlite-shm`

### 4.7. Live Battery & Charging Telemetry (30-Second Polling, `08:03:48` – `08:23:18`)
- `StartService("com.apple.mobile.diagnostics_relay")` → `EnableServiceSSL: true`, port `57349`.
- Polls immediately and every **30 seconds**:
  ```json
  {
    "Request": "IORegistry",
    "EntryClass": "IOPMPowerSource"
  }
  ```
- Response (~16 KB XML plist): battery percentage, cycle count (`CycleCount`), temperature (`Temperature`), voltage (`Voltage`), current (`InstantAmperage`), design vs. nominal max capacity (`DesignCapacity`, `NominalChargeCapacity`), and charger details (`AdapterDetails`: `AdapterID`, wattage, voltage, current).

### 4.8. App List, App Icons & App File Sharing (`08:05:08` – `08:05:10`)
When opening the Apps / File Sharing view:

1. **Enumerate user and system apps (`com.apple.mobile.installation_proxy`):**
   - First request (`ApplicationType: "User"`), second request (`ApplicationType: "System"` — 237 system apps):
     ```json
     {
       "Command": "Browse",
       "ClientOptions": {
         "ApplicationType": "User",
         "ReturnAttributes": [
           "CFBundleIdentifier",
           "CFBundleDisplayName",
           "CFBundleShortVersionString",
           "CFBundleVersion",
           "UIFileSharingEnabled"
         ]
       }
     }
     ```
   - `UIFileSharingEnabled: true` identifies apps that support document sharing (e.g., `com.LeviSG.MDXiOS`).
2. **Fetch app icons (`com.apple.springboardservices`, `EnableServiceSSL: true`):**
   - Request per visible app:
     ```json
     {
       "command": "getIconPNGData",
       "bundleId": "com.LeviSG.MDXiOS"
     }
     ```
   - Response: binary plist (`bplist00`) containing raw PNG icon bytes under `pngData`.
3. **Open App File Sharing (`com.apple.mobile.house_arrest`, `EnableServiceSSL: true`):**
   - `StartService("com.apple.mobile.house_arrest")` → port `57366`, TLS handshake.
   - Request:
     ```json
     {
       "Command": "VendDocuments",
       "Identifier": "com.LeviSG.MDXiOS"
     }
     ```
   - Response: `{"Status": "Complete"}`
   - **The same SSL socket then switches to the AFC protocol:**
     - `[AFC op=3] /Documents` (directory listing)
     - `[AFC op=10] /Documents/<filename>` (`GetFileInfo` per file — size, mtime, type).

### 4.9. AFC Root Filesystem Browsing (`08:05:17`)
Over the open `com.apple.afc` channel:
- `[AFC op=3] /` → root directory listing
- `[AFC op=10]` (`GetFileInfo`) across top-level directories:
  `Podcasts`, `Airlock`, `Downloads`, `Books`, `Photos`, `Deferred`, `Music`, `EnhancedAudioSharedKeys`, `Recordings`, `Espresso`, `DCIM`, `com.apple.itunes.lock_sync`, `iTunes_Control`, `MediaAnalysis`, `PhotoData`, `PublicStaging`, `AirFair`.

---

## 5. Service & Key Reference Summary for `LiTunes`

| Feature | iOS Service / Domain | Request / Key | SSL? |
|---|---|---|---|
| Device metadata | `lockdownd` (`GetValue`) | no domain (`DeviceClass`, `ActivationState`, `HardwarePlatform`, etc.) | Yes |
| Wi-Fi Sync toggle | `lockdownd` (`SetValue`) | Domain `com.apple.mobile.wireless_lockdown`, Key `EnableWifiConnections` = `true`/`false` | Yes |
| Developer Mode status | `lockdownd` (`GetValue`) | Domain `com.apple.security.mac.amfi`, Key `DeveloperModeStatus` | Yes |
| Storage overview | `lockdownd` (`GetValue`) | Domain `com.apple.disk_usage` | Yes |
| Jailbreak check | `com.apple.afc2` + `com.apple.afc` | `StartService("com.apple.afc2")` + AFC `ReadDir("../../../..//bin")` | No |
| Live battery & charger | `com.apple.mobile.diagnostics_relay` | `{"Request": "IORegistry", "EntryClass": "IOPMPowerSource"}` (30s poll) | Yes |
| App list & size | `com.apple.mobile.installation_proxy` | `Browse` (`User`/`System`, filtered `ReturnAttributes`) | No |
| App icons | `com.apple.springboardservices` | `{"command": "getIconPNGData", "bundleId": "..."}` → `bplist` `pngData` | Yes |
| App File Sharing | `com.apple.mobile.house_arrest` | `{"Command": "VendDocuments", "Identifier": "..."}` → AFC `/Documents` | Yes |
| Filesystem / Photos | `com.apple.afc` | `/`, `/DCIM`, `/PhotoData/Photos.sqlite`, etc. | No |

---

## 6. Post-Reboot Tests (`19b_idescriptor_airplay` Capture & AirPlay Crash Analysis)

### 6.1. Network (Wi-Fi / TCP) iOS Connection (`19b_idescriptor_airplay`)
Once the classic `Apple Mobile Device Service` (`PID 4856`) and `Bonjour Service` (`PID 4872`) were running cleanly, `iDescriptor` connected over the network to the iPhone (`<IPHONE_IP>`). The Frida log (`20261209_094117_19b_idescriptor_airplay\readable.log`) showed key differences between USB and network/Wi-Fi sessions:

1. **Bonjour / mDNS discovery:**
   - `idescriptor.exe` connects to the local `mDNSResponder` IPC port: `TCP 127.0.0.1:5354` (`_apple-mobdev2._tcp.local.`).
2. **Direct TCP connection to the device (bypassing `usbmuxd`):**
   - `TCP_CONNECT <IPHONE_IP>:62078` (direct device IP + `lockdownd` port `62078`).
   - No `usbmuxd` `Connect` framing is required; proceeds straight to `GetValue` + `StartSession` + TLS handshake using `PairRecordData` credentials.
3. **Mandatory `com.apple.mobile.heartbeat` service (network sessions only):**
   - `StartService("com.apple.mobile.heartbeat")` → `EnableServiceSSL: true`, port `57388` → `TCP_CONNECT <IPHONE_IP>:57388` + TLS.
   - 10-second keepalive ping-pong (without it, iOS drops the Wi-Fi `lockdownd` session):
     - Device sends: `{"Command": "Marco", "Interval": 10, "SupportsSleepyTime": true}`
     - Host replies: `{"Command": "Polo"}`
4. **Critical rule: over network/Wi-Fi, EVERY service returns `EnableServiceSSL: true`:**
   - **Over USB (`usbmuxd`):** `com.apple.afc` and `com.apple.mobile.installation_proxy` do not use SSL (plaintext).
   - **Over Wi-Fi / TCP:** iOS returns `"EnableServiceSSL": true` in the `StartService` response for **all** services (`com.apple.afc`, `com.apple.mobile.installation_proxy`, `com.apple.mobile.diagnostics_relay`, `com.apple.springboardservices`, `com.apple.mobile.heartbeat`). `LiTunes` must always honor `EnableServiceSSL` from `StartService` rather than hardcoding plaintext vs. TLS.

### 6.2. Root Cause of the `iDescriptor` Windows AirPlay Crash
- Clicking AirPlay (*"Loading tutorial..."*) crashed `idescriptor.exe` immediately even without Frida attached.
- **Windows Event Log:** Exception code `0xc000001d` (`STATUS_ILLEGAL_INSTRUCTION`), offset `idescriptor.exe + 0x177a415`.
- **Machine code inspection (`foff=0x1779815`):**
  ```text
  62 f1 fe 48 6f 06  ->  vmovdqu64 zmm0, zmmword ptr [rsi]   (AVX-512 / EVEX instruction)
  ```
- **Diagnosis:** The prebuilt Windows release binary of `iDescriptor` was compiled with **AVX-512** instructions enabled (e.g., via `-C target-cpu=native` or an AVX-512 static library). On CPUs without AVX-512 support, entering the AirPlay/video code path triggers `#UD` (`0xc000001d`).
- **Takeaway for `LiTunes`:**
  - Not a Bonjour, Windows, or iPhone bug.
  - Compiling `rsplay` from source on Linux (or Windows) for a baseline `x86-64` target avoids this crash completely.
  - Never build `LiTunes` release binaries with `-C target-cpu=native`; stick to portable `x86-64` / `x86-64-v2` targets.

### 6.3. Additional Observations (USB Tethering + Bonjour)
- When Windows receives network access via USB tethering (`Apple Mobile Device Ethernet`, `<TETHER_SUBNET>.2`, `Public` network profile) alongside Wi-Fi, `mDNSResponder` may bind primarily to the USB tethering interface (`UDP 5353`), and Windows Firewall on the `Public` profile can block incoming AirPlay ports (`idescriptor.exe` had no inbound firewall rule).

### 6.4. Live Screen (USB Mirroring) vs. AirPlay — Developer Mode Requirement
Live testing confirmed the exact Developer Mode behavior across the three screen modes:

| Mode | Protocol / Service | Developer Mode Required? | Notes |
|---|---|---|---|
| **Live Screen (USB + control)** | RSD / DDI (`DisplayServiceClient` + `UniversalHidServiceClient` / `IndigoHidClient`) | **Yes (required)** | Unavailable when `DeveloperModeStatus` is `false`; requires Developer Mode + DDI |
| **AirPlay Screen Mirroring** | `rsplay` (mDNS `_airplay._tcp` + RTSP + H.264/HEVC) | **No** | Works from Control Center → Screen Mirroring on stock iOS (no AVX-512 crash when built from source for baseline `x86-64`) |
| **Static Lock / Home Preview** | `com.apple.springboardservices` (`getWallpaperPreviewImage`) | **No** | 1290×2796 PNG preview without Developer Mode (see Note #15) |

### 6.5. App Installation (App Store vs. Local `.ipa`)
- App Store download/install in `iDescriptor` requires Apple ID sign-in (uses `ipatool-rs` per `Cargo.toml` to fetch signed `.ipa` packages).
- Installing a local `.ipa` works without Apple ID sign-in: upload via `com.apple.afc` to `/PublicStaging/<app>.ipa`, then call `com.apple.mobile.installation_proxy` → `Install` (on Linux: `ideviceinstaller install <app>.ipa`).

### 6.6. Hardware Query (`MobileGestalt`) Over Wi-Fi (`19d_idescriptor_hw_wifi`)
Selecting all hardware keys and triggering a query in `iDescriptor`:
- **Sent request (`com.apple.mobile.diagnostics_relay`, 37,814 B XML plist):**
  ```json
  {
    "Request": "MobileGestalt",
    "MobileGestaltKeys": ["3GProximityCapability", "3GVeniceCapability", "..."]
  }
  ```
- **iOS `27.2.1` response:**
  ```json
  {
    "Diagnostics": {
      "MobileGestalt": {
        "Status": "MobileGestaltDeprecated"
      }
    },
    "Status": "Success"
  }
  ```
- **Takeaway for `LiTunes`:** Apple deprecated the `diagnostics_relay` `MobileGestalt` endpoint in recent iOS releases (`MobileGestaltDeprecated`). Rely on `lockdownd` `GetValue` and `diagnostics_relay` `IORegistry` (`IOPMPowerSource`, etc., which still returns the ~16 KB plist over Wi-Fi on iOS `27.2.1`).

### 6.7. Location Simulation & Revealing the Hidden Developer Mode Menu
- Map tiles are loaded from OpenStreetMap (`c.tile.openstreetmap.org` via Qt Location).
- GPS location simulation requires Developer Mode + DDI / RSD `SimulateLocation`.
- **Captured service (`com.apple.amfi.lockdown`):**
  When `DeveloperModeStatus` was `false`, `iDescriptor` invoked:
  1. `StartService("com.apple.amfi.lockdown")` → `EnableServiceSSL: true`
  2. Sends: `{"action": 0}`
  3. Device responds: `{"success": true}`
- `{"action": 0}` reveals/exposes the **Settings → Privacy & Security → Developer Mode** menu entry on the device without enabling Developer Mode itself (`action: 1` requests enabling with a reboot). Useful as a **Reveal Developer Mode Menu** action in `LiTunes`.

### 6.8. Camera Roll Photo Import — Local HTTP Server + QR Code + Apple Shortcuts
A USB-free and `com.apple.atc`-free workflow that imports photos/videos directly into the iPhone's native **Camera Roll (Recents)** so items remain editable/deletable on the device (unlike `com.apple.atc`-synced photo albums):

1. `idescriptor.exe` starts a local HTTP server:
   - `SOCK_BIND 0.0.0.0:8080` + `TCP_LISTEN`
2. Scanning the QR code on the iPhone launches/imports an Apple **Shortcuts** workflow (`User-Agent: BackgroundShortcutRunner/5114.0.8.3 CFNetwork/3896.200.61 Darwin/27.2.0`).
3. The Shortcut fetches a JSON manifest from the host:
   ```http
   GET /20261209-100858-idescriptor-import.json HTTP/1.1
   Host: <HOST_IP>:8080
   ```
   → `200 OK`, `Content-Type: application/json`, `Access-Control-Allow-Origin: *`, `Content-Length: 179` (list of file URLs to import).
4. The Shortcut downloads each asset:
   ```http
   GET /serve/sample_blue.jpg  HTTP/1.1  -> 200 OK (image/jpeg, 8230 B)
   GET /serve/sample_red.jpg   HTTP/1.1  -> 200 OK (image/jpeg, 8230 B)
   GET /serve/sample_green.jpg HTTP/1.1  -> 200 OK (image/jpeg, 8229 B)
   ```
5. The native **Save to Photo Album** action in Shortcuts places the items directly into the device's Camera Roll.

> **`LiTunes` implementation idea:** Support both workflows:
> 1. **USB album sync** (`com.apple.atc`, Notes `01–03b`) — wired, organized into albums, no QR code required (read-only on device).
> 2. **Camera Roll import (QR + local HTTP server + Apple Shortcut)** — lightweight HTTP server + terminal/GUI QR output writes directly to the device's editable/deletable Camera Roll.

### 6.9. Encrypted Backup Password & Full Backup Over Wi-Fi (`19e_idescriptor_backup_wifi`)
The `mobilebackup2` protocol works over Wi-Fi without USB (`EnableServiceSSL: true` + `EscrowBag` from `PairRecordData`).

#### A) Query & Change Backup Encryption Password (`ChangePassword`):
1. Query encryption flag (`lockdownd`):
   - `GetValue` (`Domain: "com.apple.mobile.backup"`, `Key: "WillEncrypt"`) → `true` / `false`
2. `StartService("com.apple.mobilebackup2", "EscrowBag": <32 byte>)` → `EnableServiceSSL: true`
3. Version handshake:
   - `DLMessageVersionExchange` (`400, 0`) ↔ `DLVersionsOk (400)` → `DLMessageDeviceReady`
   - `DLMessageProcessMessage` `{"MessageName": "Hello", "SupportedProtocolVersions": [2.0, 2.1]}` → `ProtocolVersion: 2.1`
4. Subscribe via `com.apple.mobile.notification_proxy`:
   - `com.apple.itunes-client.syncCancelRequest`
   - `com.apple.LocalAuthentication.ui.presented` *(indicates passcode/Face ID prompt presented on device)*
   - `com.apple.LocalAuthentication.ui.dismissed`
   - `com.apple.mobile.backup.domain_changed`
5. Change password request:
   ```json
   ["DLMessageProcessMessage", {
     "MessageName": "ChangePassword",
     "TargetIdentifier": "<UDID>",
     "OldPassword": "<old_password>",
     "NewPassword": "<new_password>"
   }]
   ```
   → Response: `["DLMessageProcessMessage", {"ErrorCode": 0, "MessageName": "Response"}]` → `DLMessageDisconnect`.

#### B) Full Wi-Fi Backup (`Backup`):
1. `StartService("com.apple.mobilebackup2", "EscrowBag": <32 byte>)` + `Hello (2.1)` + `notification_proxy` observers.
2. Prepare `Info.plist`:
   - `lockdownd` `GetValue` + `com.apple.iTunes` + `com.apple.mobile.iTunes` (`MinITunesVersion`)
   - `installation_proxy` `Browse` (`ApplicationType: "User"`, `ReturnAttributes: ["CFBundleIdentifier", "ApplicationSINF", "iTunesMetadata"]`)
   - `springboardservices` `getIconPNGData` for user apps
   - `afc` files: `/iTunes_Control/iTunes/IC-Info.sidv`, `PhotosFolderAlbums`, `PhotosFolderName`, `PhotosFolderPrefs`, `VoiceMemos.plist`, `iTunesPrefs`, `iTunesPrefs.plist`
3. Sync lock (`notification_proxy` + `afc`):
   - `PostNotification("com.apple.itunes-mobdev.syncWillStart")`
   - AFC opens `/com.apple.itunes.lock_sync` + `PostNotification("com.apple.itunes-mobdev.syncLockRequest")` + `AFC op=27` (`FileLock`)
   - `PostNotification("com.apple.itunes-mobdev.syncDidStart")`
4. Start backup:
   ```json
   ["DLMessageProcessMessage", {
     "MessageName": "Backup",
     "TargetIdentifier": "<UDID>",
     "SourceIdentifier": "<UDID>",
     "Options": {"ForceFullBackup": true}
   }]
   ```
5. Handle device passcode prompt (`RelayNotification`: `com.apple.LocalAuthentication.ui.presented` → `dismissed`), `DLMessageDownloadFiles` (`Status.plist`), `DLMessageGetFreeDiskSpace`, `DLMessageCreateDirectory` (`00`..`ff` hash buckets), and `DLMessageUploadFiles`.
- *Linux CLI equivalent (including Wi-Fi via `-n`):* `idevicebackup2 -n encryption on <password>`, `idevicebackup2 -n changepw <old> <new>`, `idevicebackup2 -n backup --full <dir>`.

### 6.10. Mounting as a Drive — `ifuse` / `WinFsp` (`19f_idescriptor_ifuse`)
- Enabled only over USB in `iDescriptor`'s UI.
- **Wire behavior on mount and unmount:**
  - Uses no dedicated iOS service or special command beyond `com.apple.afc`.
  - Passes an open `com.apple.afc` session (`StartService("com.apple.afc")`) to the embedded Rust `ifuse` (`0.1.1`) + `winfsp-rs` (`winfsp-x64.dll`) layer, which mounts a local Windows drive and translates filesystem operations (`AFC op=3, 10, 13, 15, 16, 20`) on demand.
  - Unmounting tears down the local WinFsp virtual drive with no special iOS command.
- **Cross-platform takeaway for `LiTunes`:**
  - **Linux:** `ifuse` (`FUSE3`) + virtual symlink tree (`MediaLibrary.sqlitedb` → Artist/Album/Track).
  - **Windows:** `WinFsp` (`winfsp-2.1.25156.msi`) + Rust `ifuse` / `winfsp-rs` backed by `com.apple.afc`.

---

## 7. Reusable iOS / Apple Features from `conky-nextgen` (`molnari811023/conky-nextgen`)

Existing components from `conky-nextgen` that can be adapted into `LiTunes`:

1. **USB speed (USB 2.0 vs. USB 3.2) & MFi fast-charge detection (`lua/iphone/device.lua`, `battery.lua`):**
   - Linux `sysfs`: USB link speed (`480 Mbps` vs. `10000 Mbps`), USB version, `bMaxPower`, `connected_duration`, and `/sys/class/power_supply/apple_mfi_fastcharge_*/charge_type` (`Fast`/`Trickle`).
   - *Value in `LiTunes`:* Warn before large backups or media/photo syncs if connected over a slow USB 2.0 link.
2. **Measuring and emptying hidden `.Trash` / `.Trashes` in App Documents (`sh/fetch_iphone_apps.sh`):**
   - Separate active document usage from hidden `.Trash` / `.Trashes` folders → one-click **Empty App Trashes** action in `LiTunes`.
3. **`IPHONE_MODELS` lookup table (`iPhone8,1` → `iPhone18,4`) & `AppleSmartBattery` normalization (`lua/iphone/core.lua`, `battery.lua`):**
   - Signed 16-bit handling for `InstantAmperage` (`> 32767 → ma - 65536`) and `Temperature` scaling (`> 150 → t / 100`).
4. **Optional Bluetooth Apple Continuity module (`tetherd.sock` — `lua/tether/continuity.lua`):**
   - Works without USB or Wi-Fi: live ANCS notifications, SMS/iMessage threads & unread counts (MAP), signal/carrier/active calls (HFP), contacts (PBAP), and AirPods battery levels.
5. **Optional iCloud & Find My integration (`sh/fetch_icloud.sh`, `pyicloud`):**
   - **Find My iPhone** GPS + OSM map + **Play Sound (`--sound`)**, iCloud storage breakdown, iCloud Drive (`--drive`), and iCloud Calendar/Reminders with persistent SRP6a/2FA session storage.
6. **GVFS AFC (`afc://<UDID>:3/` App Documents + `afc://<UDID>/` Root) & `libimobiledevice` icon caching (`sh/fetch_iphone_apps.sh`):**
   - Reference pattern for caching system app icons (`com.apple.Music`, `com.apple.camera`, `com.apple.iBooks`) locally (`~/.cache/libimobiledevice/icons/`).
   
   
   
