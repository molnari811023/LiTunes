# 01 — Photo Upload (`Photo` dataclass, JPG + New Album Creation)

> **Date:** 2026-12-03  
> **Test:** Uploading `test_photo_1.jpg` (640×480, 17,467 bytes) into a new album named `Desktop`  
> **Test Device:** `iPhone16,2`, iOS `27.2.1` (`24B156`)

---

## 1. Summary — Surprisingly Clean Protocol!

- **NO Grappa `.cig` signing required!**
- **NO `Photos.sqlite` writes required!**
- **NO `.ithmb` thumbnail generation required!**
- Just **2 small plist files** over AFC (`/Photos/Sync/CurrentLibraryUUID.plist` + `/Photos/Sync/PhotoLibrary.plist`) + **1 `.mthmb` (`imth` v2)** file uploaded to `/Airlock/Photo/<UUID>`!

---

## 2. Step-by-Step Protocol

### 2.1. Preparation (AFC)
1. Read `LibraryID` from `/iTunes_Control/iTunes/iTunesPrefs` (`<LIBRARY_ID>`).
2. Create AFC directories (`MAKE_DIR`):
   - `/Airlock`
   - `/Airlock/Photo`
   - `/Photos`
   - `/Photos/Sync`
3. Write `/Photos/Sync/CurrentLibraryUUID.plist` (UTF-8 XML plist, 267 bytes):
   ```xml
   <?xml version="1.0" encoding="UTF-8"?>
   <!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
   <plist version="1.0">
   <dict>
   	<key>libraryUUID</key>
   	<string>00000000-0000-0000-0000-000000000000</string>
   </dict>
   </plist>
   ```
4. Check existing sync state (`GET_FILE_INFO`):
   - `/PhotoData/Sync/assetsAlbumOrder`
   - `/PhotoData/syncInfo.plist`
   - `/Photos/Sync/PhotoLibrary.plist.lastsynced`
   - `/Photos/Sync/PhotoLibrary.plist`

### 2.2. `com.apple.atc` Handshake (`Photo` dataclass)
1. `com.apple.atc` + `com.apple.mobile.notification_proxy` (`ObserveNotification`: `com.apple.atc.idlewake`).
2. Host sends on `com.apple.atc`:
   - `PowerAssertion` (`Session: 0`, `Enabled: true`)
   - `Capabilities` (`Session: 0`, `LibraryID: "<LIBRARY_ID>"`)
   - **`RequestingSync`** (`Session: 1`):
     ```json
     {
       "Dataclasses": ["Photo", "Keybag"],
       "DataclassAnchors": {},
       "HostInfo": {
         "SyncHostName": "<HOST_NAME>",
         "Version": "n/a",
         "LibraryID": "<LIBRARY_ID>",
         "Wakeable": 0,
         "Grappa": "<84 bytes>"
       }
     }
     ```
     *(Note: `DataclassAnchors` is an empty dict `{}`!)*
   - `Ping` (`Session: 1`)
3. Device replies: **`ReadyForSync`** (`DataclassAnchors: {"Photo": "1"}`).

### 2.3. Writing `/Photos/Sync/PhotoLibrary.plist` (BINARY plist — `bplist00`!)
**IMPORTANT:** Unlike `Books.plist`, `/Photos/Sync/PhotoLibrary.plist` is a **binary plist (`bplist00`, 750 bytes)**!
Decoded contents:
```json
{
  "libraryKind": "Folder",
  "libraryUUID": "00000000-0000-0000-0000-000000000000",
  "updates": [
    {
      "itemType": "Asset",
      "uuid": "00000000-0000-0000-0000-000000000066",
      "originalFileName": "test_photo_1.jpg",
      "caption": "",
      "isVideo": false,
      "hasVideoComplement": false,
      "isFavorite": false,
      "latitude": 0.0,
      "longitude": 0.0,
      "exposureDate": 3879173567,
      "modificationDate": 3879173567
    },
    {
      "itemType": "Album",
      "uuid": "00000000-0000-0000-0000-000000000065",
      "albumName": "Desktop",
      "subclass": 1,
      "assetUUIDs": ["00000000-0000-0000-0000-000000000066"]
    },
    {
      "itemType": "Album",
      "uuid": "00000000-0000-0000-0000-000000000064",
      "albumName": "Pictures",
      "subclass": 5,
      "assetUUIDs": ["00000000-0000-0000-0000-000000000066"]
    }
  ]
}
```
*Key details:*
- **`subclass: 5`** = main/master sync album (`"Pictures"`), **`subclass: 1`** = user album (`"Desktop"`).
- Timestamps (`3879173567`) are HFS+ / Mac 1904 epoch seconds (Unix timestamp + `2082844800`). Check: `3879173567 - 2082844800 = 1796328767` → `2026-12-03T20:12:47Z`.

### 2.4. `FinishedSyncingMetadata` → `AssetManifest`
1. Host sends **`FinishedSyncingMetadata`** (`Session: 1`):
   ```json
   {
     "DataclassAnchors": {},
     "SyncTypes": { "Keybag": "1" }
   }
   ```
   *(Note: `DataclassAnchors` is empty `{}`, and `SyncTypes` only contains `"Keybag": "1"`!)*
2. Device replies: **`AssetManifest`**:
   ```json
   {
     "AssetManifest": {
       "Photo": [
         {
           "AssetID": "00000000-0000-0000-0000-000000000066",
           "AssetType": "Photo",
           "IsDownload": true
         }
       ]
     }
   }
   ```

### 2.5. The Critical Trick: `.mthmb` (`imth` v2) Container in `/Airlock/Photo/<UUID>`
iMazing does **NOT upload the bare image file**; instead it appends a **fixed 65-byte `imth` v2 footer** to the raw image bytes (proven 100% by the PNG test — `6304 = 0x18A0` bytes — that this is **NOT 4-byte alignment**, but always exactly **1 `0x00` separator byte** + 12-byte entry table + 52-byte footer = **`img_len + 65` bytes**):

1. `0x0000 .. img_len`: original raw image bytes (JPG or PNG untouched).
2. `img_len`: exactly **1 `0x00` byte** (`table_offset = img_len + 1`).
3. `table_offset` (12 bytes, **big-endian** `>3I`):
   - `format_id` = `0x00000FC3` (`4035` — same for both JPG and PNG!)
   - `data_offset` = `0x00000000` (`0`)
   - `data_length` = `img_len` (`0x0000443B` = `17467`)
4. `footer` (52 bytes, **big-endian** `>13I`):
   - `0x00000000`, `0x00000020`, `0x00000000`
   - `entry_count` = `0x00000001` (`1`)
   - `entry_size` = `0x0000000C` (`12`)
   - `table_offset` = `img_len + 1` (`0x0000443C`)
   - `0, 0, 0, 0` (16 zero bytes)
   - `total_file_size` = `img_len + 65` (`0x0000447C` = `17532`)
   - `version` = `0x00000002` (`2`)
   - `magic` = `0x696D7468` (`"imth"`)

### 2.6. Upload & `FileComplete` → `SyncFinished`
1. `SyncStatus` (`"Syncing\nPreparing to copy items"`) + `FileProgress(0.0)`.
2. AFC `FILE_OPEN(mode=2)` → `FILE_WRITE` → `FILE_CLOSE`:
   - Path: **`/Airlock/Photo/00000000-0000-0000-0000-000000000066`** (no extension!).
3. `FileProgress(1.0)`.
4. **`FileComplete`**:
   ```json
   {
     "Session": 1,
     "Command": "FileComplete",
     "Params": {
       "AssetID": "00000000-0000-0000-0000-000000000066",
       "AssetPath": "Photos/Thumbs/00000000-0000-0000-0000-000000000066.mthmb",
       "Dataclass": "Photo"
     }
   }
   ```
   *(Note: `AssetPath` = **`Photos/Thumbs/<UUID>.mthmb`**, no leading `/`!)*
5. Device replies (~141 ms): **`SyncFinished`** → `AssetMetrics` (`Photo.Photo._Count: 1, _PhysicalSize: 18811`) → `PowerAssertion(false)`.
