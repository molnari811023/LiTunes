# 05 — Apple TV Video Export and Deletion (`AFC` Read + `Media` `delete_track`)

> **Date:** 2026-12-03  
> **Test:**
> 1. Export a single video to PC (`SGKP.m4v`)
> 2. Export the entire Apple TV video library to PC (`GGHG.mp4` + `SGKP.m4v`)
> 3. Delete both uploaded videos one by one from the iPhone (`M4V`, then `MP4`)  
> **Test Device:** `iPhone16,2`, iOS `27.2.1` (`24B156`)

---

## 1. Summary — Both Operations Are 100% Identical to the Existing `rustunes` Mechanism

There is no extra Apple TV-specific protocol for either export or deletion:

| Operation | Protocol | Linux / `rustunes` Equivalent |
|---|---|---|
| **Video export (1 file or full library)** | **Pure AFC read** (`com.apple.afc`), **ZERO `com.apple.atc`!** | `MediaLibrary.sqlitedb` → resolve file path → AFC `FILE_OPEN(mode=1)` + `FILE_READ` + `FILE_CLOSE` (same as `rustunes pull`!) |
| **Video deletion** | **`com.apple.atc` `Media` `delete_track`** + 21 B `.cig` | `Sync_00000000.plist` `operations: [{operation: "delete_track", pid: ...}]` (same as `rustunes delete <PID>`!) |

---

## 2. Export (1 Video, Then Full Library) — Pure AFC Read

During the entire export operation, **not a single `com.apple.atc` message was sent**! iMazing simply knows the on-device file paths (`base_location` + `location`) from the previously downloaded `MediaLibrary.sqlitedb`, then downloads them directly over AFC:

### 2.1 Exporting a Single Video (`21:42:17`)
```text
GET_FILE_INFO  /iTunes_Control/Music/F80/SGKP.m4v
FILE_OPEN      /iTunes_Control/Music/F80/SGKP.m4v  mode=1 (read-only)
FILE_READ      handle=1  (read raw .m4v bytes)
FILE_CLOSE     handle=1
```

### 2.2 Exporting the Full Library (`21:42:57`)
Exact same sequence, iterating over all movies one after another:
```text
GET_FILE_INFO  /iTunes_Control/Music/F82/GGHG.mp4
FILE_OPEN      /iTunes_Control/Music/F82/GGHG.mp4  mode=1
FILE_READ      handle=1
FILE_CLOSE     handle=1

GET_FILE_INFO  /iTunes_Control/Music/F80/SGKP.m4v
FILE_OPEN      /iTunes_Control/Music/F80/SGKP.m4v  mode=1
FILE_READ      handle=1
FILE_CLOSE     handle=1
```

> **For Linux implementation:**
> `MediaLibrary.sqlitedb` (and its WAL/SHM companion files: `/iTunes_Control/iTunes/MediaLibrary.sqlitedb{,-shm,-wal}`) contains the exact `/iTunes_Control/Music/Fxx/XXXX.ext` path and metadata (`title`, `artist`, `media_type`) for every song, audiobook, and Apple TV movie. Exporting only requires plain `AFC` / `ifuse` / `idevice` file reads + optional renaming based on `title`!

---

## 3. Deleting Videos (`21:43:55` and `21:44:05`) — Standard `Media` `delete_track`

Both video deletions were 100% standard `Media` dataclass syncs (`Sync_00000000.plist` 143 B binary plist + 21 B `.cig` Grappa signature).

### 3.1 First Deletion — `test_video_2.m4v` (`SGKP.m4v`, anchor `19 → 20`)

1. `RequestingSync`: `Dataclasses: ["Media", "Keybag"]`, `DataclassAnchors: {"Media": "19"}`
2. `ReadyForSync`: `DataclassAnchors: {"Media": "19"}`
3. AFC write:
   - `/iTunes_Control/Sync/Media/Sync_00000000.plist` (143 B binary plist):
     ```json
     {
       "revision": 0,
       "timestamp": "2026-12-03T20:43:55.935075",
       "operations": [
         {
           "operation": "delete_track",
           "pid": 4846177841939876300
         }
       ]
     }
     ```
   - `/iTunes_Control/Sync/Media/Sync_00000000.plist.cig` (21 B):
     `0139429bcf22e2928ab2caf3451e3f17f42bbceee7`
4. `FinishedSyncingMetadata`: `DataclassAnchors: {"Media": "20"}`, `SyncTypes: {"Media": "1", "Keybag": "1"}`
5. `SyncFinished` → `PowerAssertion(false)` → `ConnectionInvalid`
6. Post-sync state refresh (UI refresh): iMazing downloads the updated `/iTunes_Control/iTunes/MediaLibrary.sqlitedb` + `-shm` + `-wal` files (by this point `SGKP.m4v` has already disappeared from the phone; iOS `atc` deletes the physical file from `/iTunes_Control/Music/F80/` on its own!).

### 3.2 Second Deletion — `test_video_1.mp4` (`GGHG.mp4`, anchor `20 → 21`)

1. `RequestingSync`: `Dataclasses: ["Media", "Keybag"]`, `DataclassAnchors: {"Media": "20"}`
2. `ReadyForSync`: `DataclassAnchors: {"Media": "20"}`
3. AFC write:
   - `/iTunes_Control/Sync/Media/Sync_00000000.plist` (143 B binary plist):
     ```json
     {
       "revision": 0,
       "timestamp": "2026-12-03T20:44:05.644204",
       "operations": [
         {
           "operation": "delete_track",
           "pid": -6847025048929221680
         }
       ]
     }
     ```
   - `/iTunes_Control/Sync/Media/Sync_00000000.plist.cig` (21 B):
     `01ea5bc01b5eebb44faa4f4a5caab01e8b764cdf6a`
4. `FinishedSyncingMetadata`: `DataclassAnchors: {"Media": "21"}`, `SyncTypes: {"Media": "1", "Keybag": "1"}`
5. `SyncFinished` → `PowerAssertion(false)` → `ConnectionInvalid`
6. Post-sync `MediaLibrary.sqlitedb` (+ `-shm`, `-wal`) read-back.

> **Note (batch deletions in one round):**
> Multiple `{operation: "delete_track", pid: ...}` entries can be placed in the `operations` array within a single sync session, allowing multiple movies to be deleted with a single anchor increment.

---

## 4. Useful Side Catch: Handling Unknown / "Ghost" Assets in `AssetManifest`

During both deletions, after `FinishedSyncingMetadata`, iOS still sent an `AssetManifest` for an older pending music cover artwork remaining on the phone (`AssetParts: 4` = Artwork):
```json
{
  "AssetManifest": {
    "Media": [
      {
        "AssetID": "5961120032697527319",
        "AssetType": "Music",
        "IsDownload": true,
        "Variant": { "AssetParts": 4 }
      }
    ]
  }
}
```
iMazing did not stall on it; it simply replied with an empty-`AssetPath` `FileComplete` message:
```json
{
  "Command": "FileComplete",
  "Params": {
    "AssetID": "5961120032697527319",
    "AssetPath": "",
    "Dataclass": "Media"
  }
}
```
Upon receiving this, iOS immediately sent `SyncFinished`. This is worth remembering in `rustunes` as well: if during a deletion (or any sync) iOS requests an `AssetID` in `AssetManifest` that is not in our upload queue, replying with an empty `AssetPath: ""` cleanly finishes the session.
