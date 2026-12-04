# 03b — PNG Re-upload & Clean Deletion (`Photo` dataclass, `.lastsynced` Ghost-Entry Lesson)

> **Date:** 2026-12-03  
> **Test:** Re-uploading `test_photo_2.png` and then deleting it  
> **Test Device:** `iPhone16,2`, iOS `27.2.1` (`24B156`)

---

## 1. What This Test Proved

1. **PNG upload was 100% identical the second time:**
   - `/Airlock/Photo/00000000-0000-0000-0000-000000000066`: `6304` bytes raw PNG + `1` byte `0x00` + `12` bytes entry table (`0x0FC3`, `0`, `0x18A0`) + `52` bytes `imth` v2 footer = **`6369` bytes**.
   - `FileComplete.AssetPath`: `Photos/Thumbs/00000000-0000-0000-0000-000000000066.mthmb`.
   - `AssetMetrics` after upload: `Photo.Photo._Count = 1`, `_PhysicalSize = 8059`.
2. **Exact root cause of iMazing's "ghost entry" bug (easy to avoid on Linux!):**
   - From test 03, the `...006A` UUID remained inside `/Photos/Sync/PhotoLibrary.plist.lastsynced` even though iOS had already removed it (`_Count = 0`).
   - As a result, iMazing kept including `...006A` in `PhotoLibrary.plist` on every sync, iOS requested it in `AssetManifest`, and iMazing dropped it with `FileComplete(AssetPath: "")`.
   - **Linux solution (`rustunes`):**
     - Do not trust `.lastsynced` blindly — **cross-check the synced photo list against `PhotoData/Photos.sqlite` (`ZASSET` / `ZGENERICALBUM`)** (or write a clean empty `updates: []` on clear) so ghost UUIDs never linger.
     - If `AssetManifest` ever requests a missing UUID anyway, `FileComplete(AssetID: uuid, AssetPath: "", Dataclass: "Photo")` cleanly closes the transfer.
