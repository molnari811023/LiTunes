# 09 — Ringtones (`.m4r`) — Upload, Export, Deletion (`Ringtone` Dataclass)

> **Date:** 2026-12-03  
> **Test:** Full lifecycle of `test_ringtone.m4r` (1,541 bytes, 3 sec AAC-LC 44.1 kHz stereo):
> 1. Upload to iPhone (`22:21:06`)
> 2. Export to PC (`22:21:18`)
> 3. Delete from iPhone (`22:21:30`)  
> **Test Device:** `iPhone16,2`, iOS `27.2.1` (`24B156`)

---

## 1. Summary — Fully Reuses the `rustunes` `Media` + `.cig` Engine

The `Ringtone` dataclass is **almost 1-for-1 the exact same `insert_track` / `delete_track` + 21-byte `.cig` Grappa engine** as `Media` (Music / Audiobooks / Apple TV movies), with only **5 minor differences**:

| Property | `Media` (Music / Movie / Audiobook) | `Ringtone` (`.m4r`) |
|---|---|---|
| **Dataclasses** | `["Media", "Keybag"]` | **`["Ringtone", "Keybag"]`** |
| **Sync plist + `.cig` location** | `/iTunes_Control/Sync/Media/Sync_00000000.plist` | **`/iTunes_Control/Ringtones/Sync/Sync_00000000.plist`** |
| **`insert_track` extra fields** | `item.is_movie` / `item.is_audio_book` | **`item.is_ringtone: true`**, `location.kind: "Ringtone"`, **`ringtone_info: {"guid": "<16 HEX>"}`** |
| **Airlock upload** | `/Airlock/Media/<pid>` | **`/Airlock/Ringtone/<pid>`** (raw `.m4r`, no footer!) |
| **`FileComplete.AssetPath`** | `/iTunes_Control/Music/Fxx/XXXX.ext` | **`/iTunes_Control/Ringtones/XXXX.m4r`** (no `Fxx` subdirectory, leading `/` required!) |
| **Index files for listing** | `/iTunes_Control/iTunes/MediaLibrary.sqlitedb` | **`/iTunes_Control/iTunes/Ringtones.plist`** (+ `/Purchases/Ringtones.plist`) |
| **Anchor file on device** | `ReadyForSync` | `/iTunes_Control/Ringtones/SyncAnchor.plist` (or `ReadyForSync.DataclassAnchors["Ringtone"]`) |

---

## 2. Upload (`22:21:06`, anchor `0 → 1`)

### 2.1 AFC Preparation Directories
```text
MAKE_DIR  //Airlock
MAKE_DIR  /Airlock/Ringtone
MAKE_DIR  /iTunes_Control/Ringtones
MAKE_DIR  /iTunes_Control/Ringtones/Sync
```

### 2.2 Exact Captured `Sync_00000000.plist` (`insert_track`, 784 B binary plist + 21 B `.cig`)

Paths:
- `/iTunes_Control/Ringtones/Sync/Sync_00000000.plist` (784 B)
- `/iTunes_Control/Ringtones/Sync/Sync_00000000.plist.cig` (21 B: `011716135e96d3c01a756302c140669f905bdc5cc9`)

```json
{
  "revision": 0,
  "timestamp": "2026-12-03T21:21:06.678671",
  "operations": [
    {
      "operation": "insert_track",
      "pid": 7751172316635102835,
      "location": {
        "kind": "Ringtone"
      },
      "ringtone_info": {
        "guid": "A642BB6BCB2AFE75"
      },
      "avformat_info": {
        "audio_format": 502,
        "bit_rate": 65,
        "sample_rate": 44100.0
      },
      "item": {
        "is_ringtone": true,
        "title": "Frida Teszt Csengohang",
        "sort_name": "Frida Teszt Csengohang",
        "artist": "Linux Test",
        "sort_artist": "Linux Test",
        "genre": "Ringtone",
        "album": "",
        "sort_album": "",
        "album_artist": "",
        "composer": "",
        "comment": "",
        "total_time_ms": 3000,
        "date_created": "2026-12-03T21:21:06.678129"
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
  ]
}
```

### 2.3 Exact `com.apple.atc` Message Sequence
1. `RequestingSync`: `Dataclasses: ["Ringtone", "Keybag"]`, `DataclassAnchors: {"Ringtone": "0"}`
2. `ReadyForSync`: `DataclassAnchors: {"Ringtone": "0"}`
3. AFC write: `/iTunes_Control/Ringtones/Sync/Sync_00000000.plist` + `.cig`
4. `FinishedSyncingMetadata`:
   ```json
   {
     "DataclassAnchors": { "Ringtone": "1" },
     "SyncTypes": { "Keybag": "1", "Ringtone": "1" }
   }
   ```
5. `AssetManifest`:
   ```json
   {
     "AssetManifest": {
       "Ringtone": [
         {
           "AssetID": "7751172316635102835",
           "AssetType": "Unknown",
           "IsDownload": true
         }
       ]
     }
   }
   ```
6. AFC upload: raw `.m4r` (1,541 B) → **`/Airlock/Ringtone/7751172316635102835`**
7. `FileProgress(0.0)` → `FileProgress(1.0)` → `FileComplete`:
   ```json
   {
     "AssetID": "7751172316635102835",
     "AssetPath": "/iTunes_Control/Ringtones/SNMD.m4r",
     "Dataclass": "Ringtone"
   }
   ```
8. `SyncFinished` → `PowerAssertion(false)` → `ConnectionInvalid`.

---

## 3. Export to PC (`22:21:18`) — Pure AFC Read

**ZERO `com.apple.atc`!** Direct read of the filename (`SNMD.m4r`) known from `/iTunes_Control/iTunes/Ringtones.plist`:
```text
GET_FILE_INFO  /iTunes_Control/Ringtones/SNMD.m4r
FILE_OPEN      /iTunes_Control/Ringtones/SNMD.m4r  mode=1
FILE_READ      handle=1
FILE_CLOSE     handle=1
```

---

## 4. Deletion (`22:21:30`, anchor `1 → 2`) — Standard `delete_track`

1. `RequestingSync`: `Dataclasses: ["Ringtone", "Keybag"]`, `DataclassAnchors: {"Ringtone": "1"}`
2. `ReadyForSync`: `DataclassAnchors: {"Ringtone": "1"}`
3. AFC write:
   - `/iTunes_Control/Ringtones/Sync/Sync_00000000.plist` (143 B binary plist):
     ```json
     {
       "revision": 0,
       "timestamp": "2026-12-03T21:21:30.923051",
       "operations": [
         {
           "operation": "delete_track",
           "pid": 7751172316635102835
         }
       ]
     }
     ```
   - `/iTunes_Control/Ringtones/Sync/Sync_00000000.plist.cig` (21 B: `01bdcbcee30b6ae8f7c2a73edaa0eda003a11f0e07`)
4. `FinishedSyncingMetadata`:
   ```json
   {
     "DataclassAnchors": { "Ringtone": "2" },
     "SyncTypes": { "Keybag": "1", "Ringtone": "1" }
   }
   ```
5. `SyncFinished` → `PowerAssertion(false)` → `ConnectionInvalid`.  
   *(iOS automatically deletes the physical `/iTunes_Control/Ringtones/SNMD.m4r` file!)*

---

## 5. Technical Notes for Creating `.m4r` on Linux
- An iOS `.m4r` file is a standard AAC-LC MP4/M4A container (`ftyp = M4A `), with the `.m4r` extension.
- Maximum duration is **30–40 seconds** (above that, iOS may reject it or not show it as a ringtone).
- Any MP3/WAV/FLAC can be converted on Linux with:
  ```bash
  ffmpeg -i input.mp3 -t 30 -c:a aac -b:a 192k -f ipod output.m4r
  ```
