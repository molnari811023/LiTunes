# 08 — Photos App Video Upload, Camera Roll Export, and Deletion Limits

> **Date:** 2026-12-03  
> **Test:**
> 1. Attempted drag-and-drop of `test_video_1.mp4` into the Photos app
> 2. Export and deletion attempt of a phone-recorded camera video using iMazing  
> **Test Device:** `iPhone16,2`, iOS `27.2.1` (`24B156`)

---

## 1. Observations

1. **iMazing does not allow uploading MP4 videos into a synced Photos album (`Photo` dataclass)** — PC-uploaded videos go to the iPhone via **Apple TV** (`Media` dataclass + `is_movie: true`, see `04_appletv_video`).
2. **Deleting Camera Roll items is not supported** in iMazing's Photos view — USB sync (`Photo` dataclass) can only delete items from PC-synced custom albums (`/PhotoData/Sync/`).
3. **Camera Roll video export (`22:12`):**
   - **Not a single AFC file read appeared** on the `MobileDevice.dll` (`com.apple.afc` / `com.apple.atc`) hooks during export (even though in `01_photos`..`03b_photos`, `PhotoData/Photos.sqlite` and `/PhotoData/Thumbnails/V2/DCIM/100APPLE/IMG_xxxx/5005.JPG` thumbnails did go over normal AFC).
   - This indicates that full-resolution Camera Roll video/photo export on Windows is most likely handled by iMazing through the **USB PTP / WPD** camera interface (or a separate channel).

---

## 2. Linux Implementation (Camera Roll Export + Deletion)

On Linux, **two completely open, standard paths** are available for the Camera Roll — neither requires `com.apple.atc` or Grappa:

| Operation | Recommended Linux Solution | Path / Interface |
|---|---|---|
| **Read albums, metadata, thumbnails** | **AFC** (`ifuse` / `idevice`) | `/PhotoData/Photos.sqlite` (+ `-shm`, `-wal`), `/PhotoData/Thumbnails/V2/DCIM/...` |
| **Export camera photos & videos (HEIC/JPG/MOV)** | **AFC** (`ifuse` / `idevice`) **or** **PTP** (`libgphoto2`) | `/DCIM/100APPLE/IMG_xxxx.{HEIC,JPG,MOV}` |
| **Export synced album images** | **AFC** | `/PhotoData/Sync/100SYNCD/IMG_xxxx.{JPG,PNG}` |
| **Delete Camera Roll items** | **PTP** (`gphoto2 --delete-file`) | USB Still Image / PTP interface (over AFC, iOS typically only allows read-only access to `/DCIM` or causes `Photos.sqlite` desync) |
| **Add/delete synced albums** | **`com.apple.atc` `Photo` dataclass** | See `01_photos_jpg`, `02_photos_png`, `03_photos_delete` |
