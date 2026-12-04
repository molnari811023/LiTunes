# 03 — Photo & Album Deletion (`Photo` dataclass)

> **Date:** 2026-12-03  
> **Test:** Deleting a full album first (3 → 2 photos), then deleting the JPG  
> **Test Device:** `iPhone16,2`, iOS `27.2.1` (`24B156`)

---

## 1. How Photo and Album Deletion Works

Just like the `Book` dataclass, it is **100% declarative**:
1. The host reads the current sync state over AFC:
   - Primary: **`/Photos/Sync/PhotoLibrary.plist.lastsynced`**
   - Fallback (if `.lastsynced` is not present): **`/Photos/Sync/PhotoLibrary.plist`**
2. Simply **omit** the `Asset` and/or `Album` entry to delete from `updates`, and remove the deleted `Asset` UUID from the `assetUUIDs` arrays of surviving albums (`subclass: 1` and `subclass: 5` `"Pictures"`).
3. Remove the old `/Photos/Sync/PhotoLibrary.plist` (`REMOVE_PATH_AND_CONTENTS`), then write the updated list as a binary plist (`bplist00`).
4. Send `FinishedSyncingMetadata` (`DataclassAnchors: {}`, `SyncTypes: {"Keybag": "1"}`).
5. **Result (1st delete — album deletion):**
   - iOS **does not send `AssetManifest`**, deletes the omitted album and photo, and replies with **`SyncFinished`** after ~640 ms!

---

## 2. Why the Entire Album Disappeared on the 2nd (JPG) Delete (Important Lesson!)

The log showed exactly what happened during the 2nd delete (`21:23:55`):
1. On the 2nd delete, iMazing wrote `/Photos/Sync/PhotoLibrary.plist` with only the remaining `00000000-0000-0000-0000-00000000006A` (`test_photo_2.png`) photo.
2. However, after `FinishedSyncingMetadata`, iOS **sent back an `AssetManifest` re-requesting `...006A`**!
3. Because iMazing did not re-upload the local source file, it answered with an **empty `AssetPath`**:
   ```json
   {
     "Session": 1,
     "Command": "FileComplete",
     "Params": {
       "AssetID": "00000000-0000-0000-0000-00000000006A",
       "AssetPath": "",
       "Dataclass": "Photo"
     }
   }
   ```
4. Due to `AssetPath: ""`, iOS deleted that photo as well (`AssetMetrics`: `Photo.Photo._Count: 0`), so the now-empty `Desktop` album disappeared too!

**Takeaway for Linux (`rustunes`):**
- When deleting specific photos, **always preserve the exact existing `Asset` dict fields and UUIDs** from `.lastsynced` / `PhotoLibrary.plist` unchanged so iOS does not re-request surviving images.
- To delete all synced photos (`photos clear`), sending an empty `updates: []` list immediately clears all synced photos.
- **Bonus observation:** iOS stores synced photos on AFC at **`/PhotoData/Sync/100SYNCD/IMG_xxxx.JPG`** and their thumbnails under `/PhotoData/Thumbnails/V2/PhotoData/Sync/100SYNCD/...`.
