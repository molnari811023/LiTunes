# 07 — Audiobook Export (Pure AFC Read)

> **Date:** 2026-12-03  
> **Test:** Exporting 3 selected `.m4b` audiobook chapters to PC (`LGDU.m4b`, `QDZD.m4b`, `UGNX.m4b`)  
> **Test Device:** `iPhone16,2`, iOS `27.2.1` (`24B156`)

---

## 1. Summary — 100% Pure AFC Read (Driven by `MediaLibrary.sqlitedb`)

Exporting audiobooks (`.m4b` / `.mp3`) works identically to Music and Apple TV videos: **ZERO `com.apple.atc` traffic**, pure `com.apple.afc` file reads from `/iTunes_Control/Music/Fxx/XXXX.ext` paths resolved via `MediaLibrary.sqlitedb`!

```text
[22:02:03.279] FILE_OPEN   /iTunes_Control/Music/F13/LGDU.m4b  mode=1
               FILE_READ   handle=1
               FILE_CLOSE  handle=1

[22:02:03.495] FILE_OPEN   /iTunes_Control/Music/F83/QDZD.m4b  mode=1
               FILE_READ   handle=1
               FILE_CLOSE  handle=1

[22:02:03.707] FILE_OPEN   /iTunes_Control/Music/F18/UGNX.m4b  mode=1
               FILE_READ   handle=1
               FILE_CLOSE  handle=1
```

---

## 2. Consolidated Export Map for the Linux Client (`rustunes` / GUI)

Exporting across every major media category is now verified:

| Category | Database / Index | File Location on iPhone | Export Method (AFC) |
|---|---|---|---|
| **Music** | `/iTunes_Control/iTunes/MediaLibrary.sqlitedb` (`media_type = 8`) | `/iTunes_Control/Music/Fxx/XXXX.{mp3,m4a,...}` | Plain `FILE_OPEN(mode=1)` + `FILE_READ` |
| **Audiobook** | `/iTunes_Control/iTunes/MediaLibrary.sqlitedb` (`media_type = 2`) | `/iTunes_Control/Music/Fxx/XXXX.{m4b,mp3}` | Plain `FILE_OPEN(mode=1)` + `FILE_READ` |
| **Apple TV Movie** | `/iTunes_Control/iTunes/MediaLibrary.sqlitedb` (`media_type = 32`) | `/iTunes_Control/Music/Fxx/XXXX.{mp4,m4v}` | Plain `FILE_OPEN(mode=1)` + `FILE_READ` |
| **Apple Books PDF** | `/Books/Books.plist` (`Path`) | `/Books/<UUID>.pdf` (regular file) | Plain `FILE_OPEN(mode=1)` + `FILE_READ` |
| **Apple Books EPUB** | `/Books/Books.plist` (`Path`) | `/Books/<UUID>.epub/` (**unzipped directory!**) | Recursive `READ_DIR` + `FILE_READ` → re-zip (`mimetype` first, `STORE`) |
| **Synced Photos** | `/Photos/Sync/PhotoLibrary.plist` | `/PhotoData/Sync/100SYNCD/IMG_xxxx.{JPG,PNG}` | Plain `FILE_OPEN(mode=1)` + `FILE_READ` |
| **Camera Photos** | `/DCIM/*/` | `/DCIM/100APPLE/IMG_xxxx.{HEIC,JPG,MOV}` | Plain `FILE_OPEN(mode=1)` + `FILE_READ` |

> **Summary:** **Exporting** from the iPhone never requires `com.apple.atc` sync or Grappa signing — every category can be handled on Linux via pure **AFC** reads (plus ZIP re-packing for EPUB).
