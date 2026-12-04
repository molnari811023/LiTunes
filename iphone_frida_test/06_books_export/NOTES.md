# 06 — Apple Books Export (Unzipped EPUB Directory vs. Single PDF File)

> **Date:** 2026-12-03  
> **Test:** EPUB upload + export to PC (`3ED8119F-9044-A54A-919D-493A23EDCF72.epub`), then PDF upload (`3DE8650D-8A70-BE40-BC51-5240D5DC86E4.pdf`)  
> **Test Device:** `iPhone16,2`, iOS `27.2.1` (`24B156`)

---

## 1. Summary — Crucial Discovery for Linux Implementation

Exporting Apple Books items is **pure AFC reading** (`com.apple.afc`), with **ZERO `com.apple.atc` traffic**!  
However, the two formats are stored **differently** inside the iPhone's `/Books/` directory:

| Format | Storage on iPhone (`/Books/Books.plist` → `Path`) | Export Procedure on Linux |
|---|---|---|
| **EPUB** | **Unzipped directory tree!** (`/Books/<UUID>.epub/...`, `st_ifmt = S_IFDIR`) | Recursive `AFC READ_DIR` + `FILE_OPEN(mode=1)` for every inner file → **re-zip into `.epub`!** |
| **PDF** | **Single regular file** (`/Books/<UUID>.pdf`, `st_ifmt = S_IFREG`) | Simple `AFC FILE_OPEN(mode=1)` + `FILE_READ` + `FILE_CLOSE` |

> **Why is EPUB stored like this?**
> During upload, iOS explicitly requested `Variant: {"TransferUnzipped": true}` in the `com.apple.atc` `AssetManifest` response, so the book lands under `/Books/<UUID>.epub/` as an extracted directory. iOS does not re-pack it, so during export the host must assemble it back into an `.epub` ZIP archive!

---

## 2. Exact Captured EPUB Export Sequence (`21:52:44`)

1. iMazing already knows the book's path and metadata from `/Books/Books.plist` (`Path: "3ED8119F-9044-A54A-919D-493A23EDCF72.epub"`, `Name`, `Artist`, `Mime Type`).
2. `GET_FILE_INFO /Books/3ED8119F-9044-A54A-919D-493A23EDCF72.epub` → sees that it is a directory (`S_IFDIR`).
3. Recursively traverses the full directory tree (`READ_DIR` + `GET_FILE_INFO` + `FILE_OPEN mode=1` → `FILE_READ` → `FILE_CLOSE`):
   ```text
   /Books/3ED8119F-9044-A54A-919D-493A23EDCF72.epub/
   ├── mimetype
   ├── cover1.jpeg
   ├── content.opf
   ├── toc.ncx
   ├── page_styles.css
   ├── stylesheet.css
   ├── titlepage.xhtml
   ├── META-INF/
   │   ├── container.xml
   │   └── encryption.xml
   ├── images/
   │   ├── 00001.png
   │   ├── 00002.jpeg
   │   └── 00005.png
   ├── fonts/
   │   ├── 00006.ttf .. 00010.ttf
   └── text/
       └── part0000.html .. part0036.html
   ```
4. On the PC side, builds a **standard `.epub` ZIP archive** from the downloaded tree (named after the `Name` field in `Books.plist`).

### EPUB Re-Zipping Rule on Linux (`rustunes` / Python / Rust)

Per the EPUB (OCF) specification, it is **mandatory** that:
1. The **`mimetype`** file is the **very first entry** in the ZIP,
2. Stored **uncompressed (`ZIP_STORED` / compression method `0`)**, with no extra fields (`application/epub+zip`),
3. All remaining files (`META-INF/...`, `content.opf`, `text/...`, `images/...`, `fonts/...`) follow with normal `DEFLATE` compression, preserving the directory structure.

---

## 3. PDF Export Note

In this test, the PDF upload (`21:53:19`, `AssetPath: "Books/3DE8650D-8A70-BE40-BC51-5240D5DC86E4.pdf"`) succeeded, while the subsequent export hit iMazing's 5-book trial limit.  
Its behavior is nevertheless clear:
- `/Books/Books.plist` → `Path: "<UUID>.pdf"`
- `GET_FILE_INFO /Books/<UUID>.pdf` → regular file (`S_IFREG`)
- `FILE_OPEN(mode=1)` → `FILE_READ` → `FILE_CLOSE` → save as `<Name>.pdf`.

> **Universal Linux `book pull` algorithm:**
> 1. Read `/Books/Books.plist` (and optionally `/Books/Purchases/Purchases.plist`) over AFC.
> 2. Call `AFC GET_FILE_INFO /Books/<Path>` for the selected book's `Path` field:
>    - If **`S_IFREG`** (e.g., `.pdf` or a non-extracted `.epub`): download directly as a single file!
>    - If **`S_IFDIR`** (extracted `.epub` directory): traverse recursively over AFC and pack into an `.epub` ZIP (`mimetype` first, `STORED`)!
