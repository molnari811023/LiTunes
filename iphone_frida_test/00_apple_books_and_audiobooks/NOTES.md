# Apple Books (`Book` Dataclass) USB Sync Protocol — Full CRUD Reverse-Engineering Spec (Linux / `rustunes`)

> **Date:** 2026-12-03  
> **Environment:** Windows 11 + Frida 17.30.1 + iMazing (`AirTrafficHost.dll` + `MobileDevice.dll` + `CoreFoundation.dll`)  
> **Test Device:** `iPhone16,2` (iPhone 15 Pro Max), iOS `27.2.1` (`24B156`), UDID: `<UDID>`  
> **Captured Operations (100% CRUD coverage):**
> 1. **EPUB upload** (`01_epub` — `test_book_1.epub`, 1.02 MB, first book)
> 2. **PDF upload + incremental 2nd book addition** (`02_pdf_incremental` — `test_book_pdf.pdf`, 801 B)
> 3. **Partial delete** (2 → 1 books: delete PDF, keep EPUB) **+ Full clear** (1 → 0 books: delete last EPUB) (`03_delete`)  
> **iMazing trial quota used:** **2 / 5 books** (3 remaining)

---

## 1. Big Picture — Fully Declarative, Simple Protocol

USB sync for the `Book` dataclass is **completely declarative** and **much simpler** than `Media` (Music) sync:

1. **NO Grappa `.cig` operation signature and NO SQLite database required!**
   - In `RequestingSync`, the standard 84-byte `HostInfo.Grappa` hello blob (which `rustunes` already sends) is sufficient.
2. **Every operation (add, incremental append, delete) is based on the same single file:**
   - The device maintains currently USB-synced books in **`/Books/Books.plist`**.
   - The host writes the desired new state as a UTF-8 XML plist to **`/Books/Sync/Books.plist`**, then sends `FinishedSyncingMetadata` (`DataclassAnchors: {"Book": "1"}`, `SyncTypes: {"Book": "1", "Keybag": "1"}`).
   - iOS **automatically diffs** `/Books/Sync/Books.plist` against the phone's current state:
     - **If there are new book(s)** → returns `AssetManifest` containing **ONLY the `AssetID`(s) of the new book(s)**!
     - **If books were only deleted** → removes the omitted book(s) and **immediately returns `SyncFinished` in ~15 ms without sending `AssetManifest`**!
3. **EPUB vs. PDF Upload Difference (THE TWO KEY TRICKS):**

| Property | EPUB (`.epub`) | PDF (`.pdf`) |
| --- | --- | --- |
| `Books.plist` → `Extension` | `"epub"` | `"pdf"` |
| `Books.plist` → `MIME Type` | **`"application/epub"`** *(not `+zip`!)* | **`"application/pdf"`** |
| `Books.plist` → `Path` (for a new book) | `""` | `""` |
| `Books.plist` → `Path` (already synced book) | `"<UUID>.epub"` *(written by iOS)* | `"<UUID>.pdf"` *(written by iOS)* |
| `AssetManifest` response from iPhone | `AssetType: "EBook"`, `Variant: {TransferUnzipped: true}` | `AssetType: "EBook"`, `Variant: {TransferUnzipped: true}` |
| **AFC upload path** | **UNZIPPED as a directory tree:** `/Airlock/Book/<UUID>/...` (`mimetype`, `META-INF/...`, `content.opf`, `text/...`, etc.) | **SINGLE RAW FILE, WITHOUT extension:** `/Airlock/Book/<UUID>` |
| **`FileComplete` → `AssetPath`** | **`"Books/<UUID>.epub"`** *(no leading `/`!)* | **`"Books/<UUID>.pdf"`** *(no leading `/`!)* |

4. **Exact Data Types:**
   - `com.apple.atc` wire framing: **`[u32_le length][bplist00 payload]`** (little-endian 4-byte length!).
   - `FinishedSyncingMetadata` → `SyncTypes`: `{"Book": "1", "Keybag": "1"}` — **STRING `"1"`**, not integer!
   - `FinishedSyncingMetadata` → `DataclassAnchors`: `{"Book": "1"}` — **STRING `"1"`** (went `0` → `1` on every sync, even the 2nd, 3rd, and 4th sync!).

---

## 2. iMazing Internal Architecture on Windows (Reference)

- Process: `iMazing.exe` (x64)
- Dynamically loaded official Apple DLLs (`C:\ProgramData\DigiDNA\iMazing\MobileDevice\Current\`):
  - `AirTrafficHost.dll` (full `com.apple.atc` protocol, internally calls `MobileDevice.dll!AMDServiceConnectionSend`/`Receive`)
  - `MobileDevice.dll` (`AMDeviceSecureStartService`, `AMDServiceConnection*`, async `AFCOperationCreate*` + `AFCFileDescriptorCreateWriteOperation`)
  - `CoreFoundation.dll`

---

## 3. Complete Step-by-Step Protocol

### 3.1. Preparation (AFC — `com.apple.afc`)

1. **Read `LibraryID`** (if not already known):
   - AFC `FILE_OPEN(mode=1)`: `/iTunes_Control/iTunes/iTunesPrefs` → e.g., `"<LIBRARY_ID>"`.
2. **Create required AFC directories (`MAKE_DIR`, ignore if already exists):**
   - `/Airlock`
   - `/Airlock/Book`
   - `/Books`
   - `/Books/Sync`

### 3.2. Open `com.apple.atc` + `notification_proxy` and `RequestingSync`

1. `AMDeviceSecureStartService("com.apple.atc")`
   - On connection, the device automatically sends: `Capabilities`, `InstalledAssets`, `AssetMetrics`, `SyncAllowed`.
2. `AMDeviceSecureStartService("com.apple.mobile.notification_proxy")`
   - Host sends: `{"Command": "ObserveNotification", "Name": "com.apple.atc.idlewake"}`
3. Host sends on `com.apple.atc` (all `[u32_le len][bplist00]`):
   - **`PowerAssertion`** (`Session: 0`): `{"Enabled": true}`
   - **`Capabilities`** (`Session: 0`): `{"LibraryID": "<LIBRARY_ID>"}`
   - **`RequestingSync`** (`Session: 1`):
     ```json
     {
       "Session": 1,
       "Command": "RequestingSync",
       "Params": {
         "Dataclasses": ["Book", "Keybag"],
         "DataclassAnchors": { "Book": "0" },
         "HostInfo": {
           "SyncHostName": "<HOST_NAME>",
           "Version": "n/a",
           "LibraryID": "<LIBRARY_ID>",
           "Wakeable": 0,
           "Grappa": "<84 bytes binary: 01 01 11*16 04 40 ...>"
         }
       }
     }
     ```
   - **`Ping`** (`Session: 1`)
4. Device responds: `Pong`, `SyncAllowed`, `InstalledAssets`, then **`ReadyForSync`**:
   ```json
   {
     "Command": "ReadyForSync",
     "Type": 0,
     "Session": 1,
     "Params": {
       "DataclassAnchors": { "Book": "0" },
       "DeviceInfo": { "Grappa": "<83 bytes binary>" }
     }
   }
   ```

### 3.3. Read Existing List + Write `/Books/Sync/Books.plist` (AFC)

1. **Read existing `/Books/Books.plist`** via AFC (if it exists; otherwise start with an empty `Books: []` array).
   - *Important:* Previously synced books already have their `Path` field populated by iOS (e.g., `"4BE13442-5597-B549-8C3C-921A7B35A85A.epub"`). Keep those entries unchanged in the array if you want to retain them!
2. **Modify the `Books` array:**
   - **Adding:** append a new `<dict>` entry with a fresh uppercase UUID v4 `Persistent ID` and `Path: ""`.
   - **Deleting:** simply omit the item(s) to be deleted from the array. (For full clear, write an empty `<array/>`!)
3. **Remove old `/Books/Sync/Books.plist`** (if it exists: `REMOVE_PATH_AND_CONTENTS` / `REMOVE_PATH`), then write the new one as a **UTF-8 XML plist** (`FILE_OPEN` mode `2` → `FILE_WRITE` → `FILE_CLOSE`).

#### Real captured 2-book `/Books/Sync/Books.plist` example (existing EPUB + new PDF):
```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Books</key>
	<array>
		<dict>
			<key>Apple ID</key><string></string>
			<key>Artist</key><string>Suzanne Collins</string>
			<key>DSID</key><string></string>
			<key>Extension</key><string>epub</string>
			<key>Flavor</key><string></string>
			<key>Genre</key><string></string>
			<key>Has Artwork</key><false/>
			<key>Is Protected</key><false/>
			<key>Item ID</key><string></string>
			<key>Kind</key><string>unknown</string>
			<key>MIME Type</key><string>application/epub</string>
			<key>Name</key><string>Hamlet [Test 1]</string>
			<key>Package Hash</key><string></string>
			<key>Page Progression Direction</key><string>default</string>
			<key>Path</key><string>4BE13442-5597-B549-8C3C-921A7B35A85A.epub</string>
			<key>Persistent ID</key><string>4BE13442-5597-B549-8C3C-921A7B35A85A</string>
			<key>Publication Version</key><integer>0</integer>
			<key>Publisher Unique ID</key><string></string>
			<key>Release Date</key><date>2026-12-03T11:31:17Z</date>
			<key>Sort Name</key><string>test_book_1</string>
			<key>Storefront ID</key><string></string>
		</dict>
		<dict>
			<key>Apple ID</key><string></string>
			<key>Artist</key><string></string>
			<key>DSID</key><string></string>
			<key>Extension</key><string>pdf</string>
			<key>Flavor</key><string></string>
			<key>Genre</key><string></string>
			<key>Has Artwork</key><false/>
			<key>Is Protected</key><false/>
			<key>Item ID</key><string></string>
			<key>Kind</key><string>unknown</string>
			<key>MIME Type</key><string>application/pdf</string>
			<key>Name</key><string>test_book_pdf</string>
			<key>Package Hash</key><string></string>
			<key>Page Progression Direction</key><string>default</string>
			<key>Path</key><string></string>
			<key>Persistent ID</key><string>4F50A9EB-E6F3-8F4B-A472-93B8AB914A59</string>
			<key>Publication Version</key><integer>0</integer>
			<key>Publisher Unique ID</key><string></string>
			<key>Release Date</key><date>2026-12-03T11:59:47Z</date>
			<key>Sort Name</key><string>test_book_pdf</string>
			<key>Storefront ID</key><string></string>
		</dict>
	</array>
</dict>
</plist>
```

#### Empty `/Books/Sync/Books.plist` (when deleting all USB-synced books, 216 bytes):
```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Books</key>
	<array/>
</dict>
</plist>
```

### 3.4. Send `FinishedSyncingMetadata` (`com.apple.atc`)

```json
{
  "Session": 1,
  "Command": "FinishedSyncingMetadata",
  "Params": {
    "DataclassAnchors": { "Book": "1" },
    "SyncTypes": { "Book": "1", "Keybag": "1" }
  }
}
```

### 3.5. Two Branches Based on Device Response

#### A) On Deletion (no new books)
- The iPhone **does NOT send `AssetManifest`**!
- It deletes the omitted book(s) from `Books.plist` and **immediately sends `SyncFinished`** (after 15–35 ms).
- Jump straight to Section 3.6!

#### B) On Addition (new book(s) present)
- The iPhone sends **`AssetManifest`** (only with the `AssetID`(s) of the new books):
  ```json
  {
    "Command": "AssetManifest",
    "Params": {
      "AssetManifest": {
        "Book": [
          {
            "Variant": { "TransferUnzipped": true },
            "AssetType": "EBook",
            "AssetID": "<UUID>",
            "IsDownload": true
          }
        ]
      }
    }
  }
  ```
- Host sends on `com.apple.atc`:
  1. `SyncStatus`: `{"StatusMessage": "Syncing\nPreparing to copy items"}`
  2. For each requested `AssetID`:
     - `FileProgress`: `{"OverallProgress": 0.0, "AssetProgress": 0.0, "AssetID": "<UUID>", "Dataclass": "Book"}`
     - **AFC upload:**
       - **EPUB:** extract all files and subdirectories of the `.epub` ZIP into `/Airlock/Book/<UUID>/...`
       - **PDF:** upload the raw `.pdf` file itself (without extension!) to `/Airlock/Book/<UUID>`
     - `FileProgress`: `{"OverallProgress": 1.0, "AssetProgress": 1.0, "AssetID": "<UUID>", "Dataclass": "Book"}`
     - **`FileComplete`:**
       ```json
       {
         "Session": 1,
         "Command": "FileComplete",
         "Params": {
           "AssetID": "<UUID>",
           "AssetPath": "Books/<UUID>.epub",
           "Dataclass": "Book"
         }
       }
       ```
       *(For PDF: `"AssetPath": "Books/<UUID>.pdf"`!)*
- The iPhone processes the contents of `/Airlock/Book/<UUID>`, updates `/Books/Books.plist` and its Books database, then replies with **`SyncFinished`**!

### 3.6. Teardown (`com.apple.atc`)

1. Host sends: `PowerAssertion` (`Session: 1`, `{"Enabled": false}`)
2. (Optional: wait for 1 `AssetMetrics` update or close immediately)
3. Host sends: `ConnectionInvalid` (`Session: 1`)
4. Close connection.

---

## 4. `rustunes` (Linux / Rust) Implementation Checklist

Building on `rustunes`'s (`crates/music-protocol`) existing `usbmuxd` + `lockdown` + `AFC` + `ATC` engine:

1. **List (`books list`):** Read `/Books/Books.plist` (and optionally `/Books/Purchases/Purchases.plist`) via AFC.
2. **EPUB metadata reading:** Use the `zip` crate to read `META-INF/container.xml` → `.opf` → `<dc:title>` (`Name`), `<dc:creator>` (`Artist`).
3. **PDF metadata reading:** Filename (without extension) or PDF `/Info` `/Title` + `/Author` → `Name`, `Artist`.
4. **Add (`books add <file.epub|file.pdf>`):**
   - Read `/Books/Books.plist` + append a new `Book` entry with a fresh uppercase UUID v4 `Persistent ID` (`Path: ""`).
   - Ensure AFC directories (`/Airlock`, `/Airlock/Book`, `/Books`, `/Books/Sync`).
   - Open `com.apple.atc` session (`Dataclasses: ["Book", "Keybag"]`, `DataclassAnchors: {"Book": "0"}`).
   - After `ReadyForSync`, remove + write `/Books/Sync/Books.plist` as an XML plist.
   - Send `FinishedSyncingMetadata` (`DataclassAnchors: {"Book": "1"}`, `SyncTypes: {"Book": "1", "Keybag": "1"}`).
   - Process `AssetManifest`:
     - EPUB → extract to `/Airlock/Book/<UUID>/...` → `FileComplete(AssetPath: "Books/<UUID>.epub")`
     - PDF → plain file upload to `/Airlock/Book/<UUID>` → `FileComplete(AssetPath: "Books/<UUID>.pdf")`
   - Wait for `SyncFinished` → `PowerAssertion(false)` → `ConnectionInvalid`.
5. **Delete (`books remove <uuid>` / `books clear`):**
   - Same flow, except write `/Books/Sync/Books.plist` without the UUID(s) to be deleted → `FinishedSyncingMetadata` → `SyncFinished` arrives immediately!

---

## 5. Audiobooks (`.m4b` / `.mp3` → Stock Books App)

Capture 4 (`04_audiobooks` — 3 `.m4b` chapters simultaneously) proved that audiobooks do **NOT** go under the `Book` dataclass, but under the **`Media` dataclass** — meaning they **use the exact same `Media` (Music) engine that `rustunes` already supports, with just one extra boolean flag!**

### Exact Differences Compared to Music (`Media`) Sync:
1. **`RequestingSync`:** `Dataclasses: ["Media", "Keybag"]`, `DataclassAnchors: {"Media": "0"}`.
2. **AFC metadata file:** `/iTunes_Control/Sync/Media/Sync_00000000.plist` (+ the standard 21-byte `.cig` Grappa signature: `/iTunes_Control/Sync/Media/Sync_00000000.plist.cig`, which `rustunes` already knows how to generate!).
3. **The magic field in `Sync_00000000.plist`'s `insert_track` operation:**
   ```json
   {
     "operation": "insert_track",
     "pid": -8049833894673810392,
     "location": {
       "kind": "MPEG audio file"
     },
     "avformat_info": {
       "audio_format": 502,
       "bit_rate": 65,
       "sample_rate": 44100.0
     },
     "item": {
       "is_audio_book": true,
       "title": "Frida Hangoskonyv - 1. fejezet",
       "artist": "Linux Test Author",
       "album": "Frida Teszt Hangoskonyv",
       "genre": "Audiobook",
       "track_number": 1,
       "total_time_ms": 3000,
       "sort_name": "Frida Hangoskonyv - 1. fejezet",
       "sort_artist": "Linux Test Author",
       "sort_album": "Frida Teszt Hangoskonyv",
       "album_artist": "",
       "composer": "",
       "comment": "",
       "date_created": "2026-12-03T12:14:05.877215"
     },
     "item_stats": {
       "user_rating": 0,
       "has_been_played": false,
       "play_count_recent": 0,
       "play_count_user": 0,
       "skip_count_user": 0,
       "skip_count_recent": 0
     }
   }
   ```
   - **Key field:** **`"is_audio_book": true`** — this tells iOS to place the track in **Books → Audiobooks** instead of the Music app!
   - **`audio_format`: `502`** (for AAC / `.m4b` files; for MP3 use the standard MP3 code).
   - **Grouping multiple chapters into one audiobook:** identical `"album"` + `"artist"` + incrementing `"track_number"` (`1`, `2`, `3`).
4. **`FinishedSyncingMetadata`:** `DataclassAnchors: {"Media": "1"}`, `SyncTypes: {"Media": "1", "Keybag": "1"}`.
5. **`AssetManifest` response from iPhone:**
   ```json
   {
     "AssetManifest": {
       "Media": [
         {
           "Variant": { "AssetParts": 1 },
           "AssetType": "Audiobook",
           "AssetID": "-8049833894673810392",
           "IsDownload": true
         }
       ]
     }
   }
   ```
6. **AFC upload and `FileComplete`:**
   - Upload path (without extension): **`/Airlock/Media/<pid>`** (e.g., `/Airlock/Media/-8049833894673810392`)
   - Ensure target directory (`MAKE_DIR`): `/iTunes_Control/Music/F75` (4-letter random filename + `.m4b`)
   - **`FileComplete`:**
     ```json
     {
       "Session": 1,
       "Command": "FileComplete",
       "Params": {
         "AssetID": "-8049833894673810392",
         "AssetPath": "/iTunes_Control/Music/F75/PIXW.m4b",
         "Dataclass": "Media"
       }
     }
     ```
     *(Note: For `Media`, `FileComplete.AssetPath` starts with a **leading `/`**, e.g. `/iTunes_Control/Music/Fxx/XXXX.m4b`, whereas for `Book` it has NO leading `/`, e.g. `Books/<UUID>.epub`!)*
7. **`SyncFinished`** → `PowerAssertion(false)` → `ConnectionInvalid`.

> **Note on MP3 audiobooks:** iMazing's **Audiobooks** tab only accepts `.m4b` (AAC/MP4) files — it ignores plain `.mp3` files/folders. On Linux in `rustunes`, we can test whether iOS accepts raw `.mp3` with `"is_audio_book": true` (and the MP3 `audio_format`), or safely/officially wrap it into `.m4b` via `ffmpeg` before sending (`ffmpeg -i input.mp3 -c:a aac -f ipod output.m4b`).

---

## 6. Saved Raw Captures (`apple_books_frida_export/`)

All raw data, logs, and plists were originally saved on the Windows Desktop under `C:\Users\<USER>\Desktop\apple_books_frida_export\`:

- `apple_books_protokoll_visszafejtes.md` — full specification (EPUB + PDF + Delete + Audiobooks)
- `01_epub/` — Capture 1: `test_book_1.epub` (full `readable.log`, `events.jsonl`, `raw_plists/`, `afc_written_files/*Books.plist`)
- `02_pdf_incremental/` — Capture 2: adding `test_book_pdf.pdf` alongside the existing EPUB (full `readable.log`, `events.jsonl`, `raw_plists/`, 2-book `Books.plist`)
- `03_delete/` — Capture 3: deleting PDF first (2→1), then deleting EPUB (1→0 empty list) (full `readable.log`, `events.jsonl`, `raw_plists/`, both `Books.plist` states)
- `04_audiobooks/` — Capture 4: 3 `.m4b` audiobook chapters (`readable.log`, `events.jsonl`, `raw_plists/`, `Sync_00000000.plist` + `.cig`)
- `01_recon_output.json`, `01b_exports.json`, `01c_imports.json` — module and symbol reconnaissance for iMazing / `AirTrafficHost.dll` / `MobileDevice.dll`
- `02_capture.py` — the Frida 17 universal iOS USB capture script
