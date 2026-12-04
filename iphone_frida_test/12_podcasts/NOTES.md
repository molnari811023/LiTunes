# 12 — Podcasts (`Media` Dataclass + `is_podcast: true`, `.mp3` and `.m4a`) — Upload, Export, Deletion

> **Date:** 2026-12-04  
> **Test:** Full lifecycle of `test_podcast_1.mp3` (48,143 B) and `test_podcast_2.m4a` (1,546 B):
> 1. Upload both episodes to iPhone (`08:47:20` and `08:47:41`)
> 2. Individual export (`08:48:05` and `08:48:18`), then full library export (`08:48:39 – 08:48:41`)
> 3. Delete both episodes one by one (`08:48:51` and `08:48:59`)  
> **Test Device:** `iPhone16,2`, iOS `27.2.1` (`24B156`)

---

## 1. Summary — Another 1-Boolean Extension in the Existing `rustunes` `Media` Engine

Podcasts use **100% the exact same `Media` (`insert_track` / `delete_track` + 21 B `.cig`) engine** as Music, Audiobooks, and Apple TV movies — with a single boolean field:

- **Dataclass:** `["Media", "Keybag"]`
- **Magic field:** **`"is_podcast": true`** inside the `item` dict of `Sync_00000000.plist`!
- **`location.kind`:** `"MPEG audio file"` (for both `.mp3` and `.m4a`!)
- **`AssetManifest` response:** `AssetType: "Podcast"`, `Variant: {"AssetParts": 1}`
- **AFC upload:** raw `.mp3` / `.m4a` file → **`/Airlock/Media/<pid>`**
- **`FileComplete.AssetPath`:**
  - MP3: **`/iTunes_Control/Music/F69/RGXQ.mp3`**
  - M4A: **`/iTunes_Control/Music/F79/GKND.m4a`**
- **Export (1 file or full library):** pure **AFC** read (`FILE_OPEN mode=1` → `FILE_READ` → `FILE_CLOSE`), ZERO `com.apple.atc`!
- **Deletion:** standard `Media` `delete_track` + 21 B `.cig`!

---

## 2. Exact Captured `Sync_00000000.plist` (`insert_track`)

### 2.1 Upload — `test_podcast_1.mp3` (802 B binary plist + 21 B `.cig`, anchor `22 → 23`)
```json
{
  "revision": 0,
  "timestamp": "2026-12-04T07:47:20.674956",
  "operations": [
    {
      "operation": "insert_track",
      "pid": -4357095800272829213,
      "location": {
        "kind": "MPEG audio file"
      },
      "avformat_info": {
        "audio_format": 502,
        "bit_rate": 128,
        "sample_rate": 44100.0
      },
      "item": {
        "is_podcast": true,
        "title": "Frida Podcast Epizod 1",
        "sort_name": "Frida Podcast Epizod 1",
        "artist": "Linux Test Host",
        "sort_artist": "Linux Test Host",
        "album": "Frida Teszt Podcast",
        "sort_album": "Frida Teszt Podcast",
        "genre": "Podcast",
        "album_artist": "",
        "composer": "",
        "comment": "",
        "total_time_ms": 3000,
        "date_created": "2026-12-04T07:47:20.674956"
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
- `AssetManifest`: `{"AssetID": "-4357095800272829213", "AssetType": "Podcast", "IsDownload": true, "Variant": {"AssetParts": 1}}`
- AFC upload: `/Airlock/Media/-4357095800272829213` (48,143 B)
- `FileComplete`: `AssetPath = "/iTunes_Control/Music/F69/RGXQ.mp3"`

### 2.2 Upload — `test_podcast_2.m4a` (755 B binary plist + 21 B `.cig`, anchor `23 → 24`)
- Identical structure (`is_podcast: true`, `pid: -7414912573669547542`, `bit_rate: 65`, `audio_format: 502`, `sample_rate: 44100.0`).
- AFC upload: `/Airlock/Media/-7414912573669547542` (1,546 B)
- `FileComplete`: `AssetPath = "/iTunes_Control/Music/F79/GKND.m4a"`

---

## 3. Export (`08:48:05 – 08:48:41`) — Pure AFC Read

Both individual and full-library exports had **ZERO `com.apple.atc`**, exclusively AFC reads:
```text
# Individual exports:
[08:48:05] FILE_OPEN  /iTunes_Control/Music/F79/GKND.m4a  mode=1  → FILE_READ → FILE_CLOSE
[08:48:18] FILE_OPEN  /iTunes_Control/Music/F69/RGXQ.mp3  mode=1  → FILE_READ → FILE_CLOSE

# Full library export:
[08:48:39] FILE_OPEN  /iTunes_Control/Music/F69/RGXQ.mp3  mode=1  → FILE_READ → FILE_CLOSE
[08:48:41] FILE_OPEN  /iTunes_Control/Music/F79/GKND.m4a  mode=1  → FILE_READ → FILE_CLOSE
```

---

## 4. Deletion (`08:48:51` and `08:48:59`, anchor `24 → 25 → 26`) — Standard `delete_track`

Both episode deletions used a 143 B binary `/iTunes_Control/Sync/Media/Sync_00000000.plist` + 21 B `.cig`:
```json
{ "revision": 0, "operations": [{ "operation": "delete_track", "pid": -4357095800272829213 }], "timestamp": "2026-12-04T07:48:51.110436" }
{ "revision": 0, "operations": [{ "operation": "delete_track", "pid": -7414912573669547542 }], "timestamp": "2026-12-04T07:48:59.744977" }
```

---

## 5. Complete `Media` Dataclass Family (1 Engine → 4 Categories!)

| Category | `item` boolean flag | `AssetType` | `MediaLibrary.sqlitedb` `media_type` |
|---|---|---|---|
| **Music** | *(none / default)* | `"Music"` | `8` |
| **Audiobook** | `"is_audio_book": true` | `"Audiobook"` | `2` |
| **Podcast** | **`"is_podcast": true`** | **`"Podcast"`** | `4` |
| **Apple TV Movie** | `"is_movie": true` | `"Movie"` | `32` |
