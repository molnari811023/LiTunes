# 02 — PNG Photo Upload + Incremental Album Update (`Photo` dataclass)

> **Date:** 2026-12-03  
> **Test:** Uploading `test_photo_2.png` (640×480, 6,304 bytes) alongside the existing JPG  
> **Test Device:** `iPhone16,2`, iOS `27.2.1` (`24B156`)

---

## 1. Three Key Findings from This Test

1. **PNG is NOT converted to JPEG — raw PNG bytes are uploaded!**
   - `/Airlock/Photo/<UUID>` starts with the untouched original PNG (`89 50 4E 47 ...`, `6304 = 0x18A0` bytes).
   - `format_id` remains **`0x00000FC3` (`4035`)**.
   - `FileComplete.AssetPath` remains **`Photos/Thumbs/<UUID>.mthmb`**.
2. **Critical clarification for the `.mthmb` (`imth` v2) footer (ALWAYS `+65` bytes!):**
   - Since the PNG length `6304 = 0x18A0` is divisible by 4, it still has **1 `0x00` byte** appended (`table_offset = 0x18A1`, `total_file_size = 0x18E1 = 6369 = 6304 + 65`).
   - Thus it is **NOT 4-byte alignment**, but the exact formula for **ALL images (JPG/PNG)**:
     ```
     mthmb = raw_image_bytes
           + b"\x00"
           + pack(">3I", 0x0FC3, 0, len(raw_image_bytes))
           + pack(">13I", 0, 0x20, 0, 1, 12, len(raw_image_bytes) + 1,
                          0, 0, 0, 0, len(raw_image_bytes) + 65, 2, 0x696D7468)
     ```
3. **Incremental Addition (Preserving Existing Photos):**
   - The host first reads the previous sync state over AFC:
     - `/Photos/Sync/CurrentLibraryUUID.plist` (to keep the same `libraryUUID`)
     - `/Photos/Sync/PhotoLibrary.plist.lastsynced` (saved by iOS after the previous successful sync — contains all USB-synced `Asset` and `Album` entries!)
     - `/PhotoData/syncInfo.plist`
     - `/PhotoData/Sync/assetsAlbumOrder`
   - Appends the new `Asset` entry/entries to `updates`, adds the new UUID to both the target `Album` (`subclass: 1`) **and** the master `"Pictures"` album (`subclass: 5`) `assetUUIDs` arrays, and writes the updated binary plist to `/Photos/Sync/PhotoLibrary.plist`.
   - iOS automatically diffs it and requests **only the new PNG UUID** in `AssetManifest`!

---

## 2. Captured 2+ Photo `PhotoLibrary.plist` Structure (Excerpt)

```json
{
  "libraryKind": "Folder",
  "libraryUUID": "00000000-0000-0000-0000-000000000000",
  "updates": [
    {
      "itemType": "Asset",
      "uuid": "00000000-0000-0000-0000-000000000066",
      "originalFileName": "test_photo_1.jpg",
      "isVideo": false,
      "hasVideoComplement": false,
      "isFavorite": false,
      "caption": "",
      "latitude": 0.0,
      "longitude": 0.0,
      "exposureDate": 3879173567,
      "modificationDate": 3879173567
    },
    {
      "itemType": "Asset",
      "uuid": "00000000-0000-0000-0000-00000000006A",
      "originalFileName": "test_photo_2.png",
      "isVideo": false,
      "hasVideoComplement": false,
      "isFavorite": false,
      "caption": "",
      "latitude": 0.0,
      "longitude": 0.0,
      "exposureDate": 3879173824,
      "modificationDate": 3879173824
    },
    {
      "itemType": "Album",
      "uuid": "00000000-0000-0000-0000-000000000065",
      "albumName": "Desktop",
      "subclass": 1,
      "assetUUIDs": [
        "00000000-0000-0000-0000-000000000066",
        "00000000-0000-0000-0000-00000000006A"
      ]
    },
    {
      "itemType": "Album",
      "uuid": "00000000-0000-0000-0000-000000000064",
      "albumName": "Pictures",
      "subclass": 5,
      "assetUUIDs": [
        "00000000-0000-0000-0000-000000000066",
        "00000000-0000-0000-0000-000000000068",
        "00000000-0000-0000-0000-00000000006A"
      ]
    }
  ]
}
```
*(Note: two uploads occurred in this session — first into a separate new `Desktop` album (`67`/`68`), then into the existing `Desktop` album (`65`/`6A`) — capturing both cases in one log.)*
