# 04 — Apple TV Video Upload (`Media` Dataclass + `is_movie: true`, `.mp4` and `.m4v`)

> **Date:** 2026-12-03  
> **Test:** Uploading `test_video_1.mp4` and `test_video_2.m4v` (11,409 bytes, 320×240 H.264 Baseline + AAC-LC) to the stock Apple TV app  
> **Test Device:** `iPhone16,2`, iOS `27.2.1` (`24B156`)

---

## 1. Summary — A Single Boolean Flag in the Existing `rustunes` `Media` Engine

Just like Audiobooks (`is_audio_book: true`), Apple TV movies only require **one boolean flag** in `rustunes`'s existing `Media` (`insert_track` + `.cig`) engine:

- **Dataclass:** `["Media", "Keybag"]`
- **Magic field:** **`"is_movie": true`** inside the `item` dict of `Sync_00000000.plist`!
- **`location.kind`:** `"MPEG-4 video file"`
- **`AssetManifest` response:** `AssetType: "Movie"`, `Variant: {"AssetParts": 1}`
- **AFC upload:** raw `.mp4` / `.m4v` file (without any container footer!) to **`/Airlock/Media/<pid>`**
- **`FileComplete.AssetPath`:**
  - MP4: **`/iTunes_Control/Music/F82/GGHG.mp4`** (leading `/` + `.mp4` extension!)
  - M4V: **`/iTunes_Control/Music/F80/SGKP.m4v`** (leading `/` + `.m4v` extension!)
- **Deletion:** the exact same `Media` `delete_track` operation that `rustunes delete <PID>` already supports for music and audiobooks!

---

## 2. Exact Captured `Sync_00000000.plist` (`insert_track`)

Completely identical for both `.mp4` and `.m4v` (binary plist + 21-byte `.cig` Grappa signature):

```json
{
  "revision": 0,
  "timestamp": "2026-12-03T20:37:21.705344",
  "operations": [
    {
      "operation": "insert_track",
      "pid": -6847025048929221680,
      "location": {
        "kind": "MPEG-4 video file"
      },
      "avformat_info": {
        "audio_format": 502,
        "bit_rate": 65,
        "sample_rate": 44100.0
      },
      "item": {
        "is_movie": true,
        "title": "Frida MP4 Teszt Video",
        "sort_name": "Frida MP4 Teszt Video",
        "artist": "Linux Test Director",
        "sort_artist": "Linux Test Director",
        "genre": "Sci-Fi",
        "album": "",
        "sort_album": "",
        "album_artist": "",
        "composer": "",
        "comment": "",
        "total_time_ms": 3000,
        "date_created": "2026-12-03T20:37:21.705344"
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

---

## 3. Exact `com.apple.atc` Message Sequence

1. `RequestingSync`: `Dataclasses: ["Media", "Keybag"]`, `DataclassAnchors: {"Media": "17"}`
2. `ReadyForSync`: `DataclassAnchors: {"Media": "17"}`
3. AFC write: `/iTunes_Control/Sync/Media/Sync_00000000.plist` (759 B) + `/iTunes_Control/Sync/Media/Sync_00000000.plist.cig` (21 B)
4. `FinishedSyncingMetadata`: `DataclassAnchors: {"Media": "18"}`, `SyncTypes: {"Media": "1", "Keybag": "1"}`
5. `AssetManifest`:
   ```json
   {
     "AssetManifest": {
       "Media": [
         {
           "AssetID": "-6847025048929221680",
           "AssetType": "Movie",
           "IsDownload": true,
           "Variant": { "AssetParts": 1 }
         }
       ]
     }
   }
   ```
6. AFC upload: `/Airlock/Media/-6847025048929221680` (11,409 B) + `MAKE_DIR /iTunes_Control/Music/F82`
7. `FileProgress(0.0)` → `FileProgress(1.0)` → `FileComplete`:
   ```json
   {
     "AssetID": "-6847025048929221680",
     "AssetPath": "/iTunes_Control/Music/F82/GGHG.mp4",
     "Dataclass": "Media"
   }
   ```
8. `SyncFinished` → `PowerAssertion(false)` → `ConnectionInvalid`.

> **Bonus `MediaLibrary.sqlitedb` tip (for `rustunes` listing):**
> In the `item` table of `MediaLibrary.sqlitedb`, the `media_type` bitmask distinguishes the media kinds:
> - Music: `8` (`Song`)
> - Audiobook: `2` (`Audiobook`)
> - Movie (Apple TV): `32` (`Movie` — verifiable with `rustunes` on Linux!)
