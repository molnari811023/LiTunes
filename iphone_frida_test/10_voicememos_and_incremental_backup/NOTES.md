# 10 — Voice Memos and Incremental `mobilebackup2` Backup

> **Date:** 2026-12-03  
> **Test:** Drag-and-drop attempt of `test_voicememo.m4a` (not supported) + loading / refreshing Voice Memos in iMazing (`22:28:09 – 22:29:14`)  
> **Test Device:** `iPhone16,2`, iOS `27.2.1` (`24B156`)
>
> **Status 2026-12-11:** The Voice Memos path is corrected, and the shared backup extractor/exporter now covers Safari tabs, Calendar, Health, Journal, Books annotations, Shortcuts, Maps, contact photos and SMS/iMessage attachments. See §4 for exactly what changed, why it was needed, and the real-backup verification results.

---

## 1. Summary — Two Big Questions Answered at Once

1. **Voice Memos:**
   - **Upload is not supported** (on modern iOS, Voice Memos live in a protected container rather than plain AFC / `VoiceMemo` USB sync).
   - Although iMazing still checks the legacy `/iTunes_Control/iTunes/VoiceMemos.plist` file over AFC (`22:28:10`), it reads the actual records and `.m4a` recordings from a **`com.apple.mobilebackup2` backup**!
   - Location of Voice Memos inside the backup (`Manifest.db`):
     - **Domain:** `AppDomainGroup-group.com.apple.VoiceMemos.shared`
     - **Database:** `Recordings/CloudRecordings.db` (SQLite: titles, dates, duration, filename)
     - **Audio files:** `Recordings/*.m4a`
     - *Legacy iOS < 26 fallback:* `MediaDomain` / `Library/Recordings/CloudRecordings.db` + `Library/Recordings/*.m4a`. On iOS 27.2.1 the `MediaDomain/Library/Recordings/` path does not exist (verified against a 2026-12-10 backup); the app-group domain above is authoritative.

2. **Incremental `mobilebackup2` Protocol (`22:28:10 – 22:29:14`):**
   - This is the exact mechanism iMazing uses for **every** backup-backed view (Messages / SMS, Call History, Notes, Voice Memos, WhatsApp)!
   - **There is no secret or extra "incremental" flag!** If the device's backup directory already exists on the PC (`Status.plist`, `Manifest.plist`, `Manifest.db`, `00/..ff/`), a standard `Backup` command **automatically runs incrementally** and only pulls the changes!

---

## 2. Captured Incremental `com.apple.mobilebackup2` Message Sequence

```text
1. AMDeviceSecureStartService("com.apple.mobilebackup2")

2. Version exchange:
   ← ['DLMessageVersionExchange', 400, 0]
   → ['DLMessageVersionExchange', 'DLVersionsOk', 400]
   ← ['DLMessageDeviceReady']
   → ['DLMessageProcessMessage', {'MessageName': 'Hello', 'SupportedProtocolVersions': [2.0, 2.1]}]
   ← ['DLMessageProcessMessage', {'MessageName': 'Response', 'ProtocolVersion': 2.1, 'ErrorCode': 0}]

3. Start backup (identical TargetIdentifier == SourceIdentifier!):
   → ['DLMessageProcessMessage', {
        'MessageName': 'Backup',
        'TargetIdentifier': '<UDID>',
        'SourceIdentifier': '<UDID>'
     }]

4. iOS reads the previous backup index on the PC (this is what makes it incremental!):
   ← ['DLMessageDownloadFiles', ['<UDID>/Status.plist'], ...]
   ← ['DLMessageDownloadFiles', ['<UDID>/Manifest.plist'], ...]
   ← ['DLMessageDownloadFiles', ['<UDID>/Manifest.db'], ...]
   ← ['DLContentsOfDirectory', '<UDID>', ...]
   ← ['DLContentsOfDirectory', '<UDID>/00' .. '<UDID>/ff']  (list of existing hash files)

5. Free disk space check + upload ONLY changed files to PC:
   ← ['DLMessageGetFreeDiskSpace']
   ← ['DLMessageUploadFiles', ...]  (only 9 batches, ~92 MB delta, ~8 sec!)

6. Send updated index back and finish:
   ← ['DLMessageDownloadFiles', ['<UDID>/Status.plist'], ...]
   ← ['DLMessageDownloadFiles', ['<UDID>/Manifest.plist'], ...]
   ← ['DLMessageDownloadFiles', ['<UDID>/Manifest.db'], ...]
   ← ['DLMessageProcessMessage', {'MessageName': 'Response', 'ErrorCode': 0}]
```

> **Bonus observation (`22:28:10.216`):**
> Before starting the backup, iMazing also performed a quick `com.apple.atc` query (`Command: 'AssetMetrics', Params: {'Dataclasses': []}`), refreshing item counts and sizes for all categories in ~10 ms without starting a sync!

---

## 3. Linux Implementation (One Shared Incremental Backup for Everything!)

On Linux, native `idevicebackup2` (`libimobiledevice`) already supports **the exact same behavior out of the box**:

```bash
# First run: full backup (subsequent runs: AUTOMATICALLY incremental!)
idevicebackup2 backup ~/iphone_backup/
```

From the updated `~/iphone_backup/<UDID>/` directory (decrypted with the backup password if encrypted, e.g. using Python `iphone_backup_decrypt` or Rust AES-CBC/PBKDF2), **all of the following data can be read immediately from a single place**:

| Data Type | `Manifest.db` Domain | File Path |
|---|---|---|
| **Voice Memos** | `AppDomainGroup-group.com.apple.VoiceMemos.shared` | `Recordings/CloudRecordings.db` + `Recordings/*.m4a` (legacy iOS < 26: `MediaDomain` / `Library/Recordings/`) |
| **Messages (SMS / iMessage)** | `HomeDomain` | `Library/SMS/sms.db` + `Library/SMS/Attachments/...` |
| **Call History** | `HomeDomain` | `Library/CallHistoryDB/CallHistory.storedata` |
| **Notes** | `AppDomainGroup-group.com.apple.notes` | `NoteStore.sqlite` |
| **Contacts** | `HomeDomain` | `Library/AddressBook/AddressBook.sqlitedb` + `AddressBookImages.sqlitedb` |
| **WhatsApp** | `AppDomainGroup-group.net.whatsapp.WhatsApp.shared` | `ChatStorage.sqlite` + `Message/Media/...` |

---

## 4. Backup extract / export implementation status — 2026-12-11

Everything below was verified against the **encrypted** backup
`00008130-001679E9340A001C_shortcut_20261210_1953` (iOS `27.2.1`, with the
backup password; the backup root is nested: `<backup>/<UDID>/`). The extractor lives in
`scripts/litunes_backup.py`, the readable exporter in
`scripts/litunes_backup_export.py`, and the offline regression tests in
`scripts/test_litunes_backup_export.py`.

### 4.1. Extractor (`scripts/litunes_backup.py`) — what changed and why

The goal was one incremental `mobilebackup2` backup as the single source for
all “view-only” data, without adding new USB services.

1. **Voice Memos path (P0 fix).** iOS 27 stores recordings in the
   `AppDomainGroup-group.com.apple.VoiceMemos.shared` app-group domain:
   `Recordings/CloudRecordings.db` + `Recordings/*.m4a`. The old
   `MediaDomain` / `Library/Recordings/` path is kept as a legacy fallback for
   iOS < 26 (`CATEGORY_FALLBACKS`), because on iOS 27 it simply does not exist.
   The extractor also skips `ApplicationAssets/<UUID>/composedAsset.m4a`
   (byte-identical duplicate of the original recording).
2. **New categories.** `safari-tabs`, `calendar`, `health` (+ the
   `HealthDomain/Health/healthdb.sqlite` metadata store via
   `AUXILIARY_TARGETS`), `journal`, `books-annotations`, `shortcuts` (+
   `ExternalTriggers.sqlite`) and `maps`. Each database is extracted together
   with its `-wal` / `-shm` siblings (`SQLITE_SIBLINGS`), otherwise the last
   few rows (or the whole DB) may be inconsistent on a live backup.
3. **Books wildcard.** Books has no fixed database filename: it ships
   versioned `AEAnnotation_*.sqlite` stores and a `BKLibrary-*.sqlite`
   catalogue. `BOOKS_DOMAINS` searches both
   `AppDomain-com.apple.iBooks` and
   `AppDomainGroup-group.com.apple.iBooks`, and `BOOKS_PREFIXES` selects the
   two families by basename. `_extract_with_siblings()` publishes them under
   the canonical `books-annotations/` directory so the exporter does not need
   to know the version number.
4. **Maps directory fallback.** `Maps/MapsSync_0.0.1` is normally a single Core
   Data file, but some builds expose it as a directory. If the exact
   `relativePath` is missing, the extractor lists the children, takes the
   `.sqlite` store (or the first member) and publishes it as
   `maps/MapsSync_0.0.1`.
5. **SMS / iMessage attachments.** The extractor now also walks
   `Library/SMS/Attachments/` and `Library/SMS/Parts/` in both `HomeDomain`
   and `MediaDomain`, copying every attachment into `messages/` while
   preserving the path after `Library/SMS/`. This lets the exporter resolve
   the `attachment.filename` values recorded in `sms.db`
   (`~/Library/SMS/Attachments/...`) against the extracted tree.
6. **JSON manifest.** `extract --json` now returns one machine-readable
   manifest with a `categories[]` array; each entry has `name`, `present`,
   `files[]` (relative path, size, SHA-256), `records` and `warnings`. This is
   what the TUI/CLI and the tests consume.

### 4.2. Exporter (`scripts/litunes_backup_export.py`) — what changed and why

| Category | Output | Notes |
|---|---|---|
| `safari-tabs` | `tabs.json`, `tabs.html`, `tab_groups.json` | Handles both the legacy `tabs` table and the real iOS 27 `bookmarks` layout (see below). |
| `books-annotations` | `annotations.json`, `highlights.csv`, `highlights.md`, `library.csv` | Joins `ZAEANNOTATION` with `ZBKLIBRARYASSET` for title/author; exports highlights, notes and bookmarks. |
| `shortcuts` | `shortcuts.json`, `shortcuts.csv`, `shortcut_actions.json` | Reads the real columns and extracts action identifiers from the binary-plist `ZDATA` blobs. |
| `maps` | `maps.json`, `favorites.csv`, `history.csv`, `guides.json` | Best-effort Core Data mapping; warns when the tables exist but are empty. |
| `contacts` | `contacts.vcf`, `contacts.csv`, `photos/<ROWID>.<ext>` | Original photo + embedded JPEG preview (see below). |
| `messages` | `messages.json`, `messages.txt`, `messages.csv`, `attachments.csv`, `attachments/<id>-<n>-<name>` | Real attachment copy + per-message metadata, read/unread state and `attributedBody` fallback (see below). |
| `calendar` | `events.json`, `events.csv`, `calendar.ics`, `attachments/<id>-<name>` | iCalendar export from `Calendar.sqlitedb` with `RRULE` (frequency/interval/`COUNT`/`UNTIL`/`BYDAY`/`BYMONTH`), `VALARM` (`DISPLAY`/`AUDIO`/`EMAIL`), `EXDATE`, URL, notes, attendees, and file attachments (bytes copied when present in the backup). |
| `health` | `health.csv`, `workouts.csv`, `export.xml` | CSV + Apple Health XML from `healthdb_secure.sqlite`. |
| `journal` | `journal.json`, `journal.md` | Entries, attachments and metadata. |
| `safari` / `safari-history` | `bookmarks.*`, `reading_list.*`, `history.*` | HTML/CSV, with reading-list separation. |
| `voicememos` | `recordings.csv`, `recordings.json`, `recordings.html` | Title, date, duration, file path. |

Key fixes, with the reason each was necessary:

1. **Safari Tabs: iOS 27 has no `tabs` table.** The real `SafariTabs.db` only
   has `bookmarks(id, parent, type, title, url, order_index, hidden, deleted,
   last_modified)` and `windows_tab_groups(id, active_tab_id, tab_group_id,
   window_id)`. `type = 1` rows are group containers (`Local`, `Private`,
   `pinned`, `privatePinned`, `recentlyClosed`, `Recovered`, `fvs-*Profile`),
   `type = 0` rows are tabs. The exporter now:
   - prefers the legacy `tabs` table when present (`_safari_tabs_from_table`),
   - otherwise walks the `bookmarks` tree (`_safari_tabs_from_bookmarks`),
   - resolves the group title from the parent container, marks the active tab
     via `windows_tab_groups.active_tab_id`, marks `Private` groups as
     `private`, and drops `recentlyClosed` / `Recovered` entries.
   Verified on the real backup: 2 tabs — the GitHub page (Local, active) and
   the `Nyitóoldal` start page (Private).
2. **Shortcuts: the real Core Data column names differ.** The usable columns
   are `ZASSOCIATEDAPPBUNDLEIDENTIFIER`, `ZMODIFICATIONDATE`,
   `ZLASTRUNEVENTDATE` (not `ZASSOCIATEDAPP` / `ZLASTMODIFIEDDATE` /
   `ZLASTRUNDATE`), and the actions are **not** rows with a `ZIDENTIFIER`
   column: `ZSHORTCUTACTIONS.ZDATA` is a binary plist
   (`bplist00`) whose elements contain `WFWorkflowActionIdentifier`. A new
   `_workflow_action_ids()` helper recursively collects those identifiers, and
   the export falls back to the old column layout when it is present.
3. **Books: annotations are useless without the library catalogue.** The
   annotation store only has `ZANNOTATIONASSETID`; the human-readable title
   and author live in `BKLibrary-*.sqlite` (`ZBKLIBRARYASSET`). The exporter
   joins them by asset ID and still emits unknown annotations with an empty
   title, so no data is silently lost.
4. **Contact photos: they are in a separate SQLite database.** `export_contacts`
   used to read only `ABPerson` / `ABMultiValue`. It now also opens the sibling
   `AddressBookImages.sqlitedb`:
   - `ABFullSizeImage.data` → original photo (typically HEIC),
   - `ABThumbnailImage.data` → JPEG preview(s),
   - the original is written to `contacts/photos/<ROWID>.<ext>` (the extension
     comes from the magic bytes via `_image_extension()`),
   - the VCF gets an `X-LITUNES-PHOTO:photos/...` reference **and** a
     `PHOTO;ENCODING=b;TYPE:JPEG:` preview when a JPEG exists; the base64 line
     is folded with `_vcard_fold()` (RFC 2426, 75/74 octets) so importers do
     not choke on a 30–50 KB single line,
   - the CSV gets a `Photo` column with the relative path.
   Verified on the real backup: `photos/1.heic` (20 708 B, original) plus a
   34 996 B embedded JPEG preview in the 48 KB VCF.
5. **Message attachments: text alone loses every photo/file.** `export_messages`
   now reads `message_attachment_join` ↔ `attachment` (columns are probed
   with `_table_columns()`, so a future schema rename degrades gracefully),
   resolves the recorded `filename` against the extracted `Attachments/` or
   `Parts/` tree (`_resolve_attachment_path()`), copies each file to
   `messages/attachments/<message_id>-<n>-<safe_name>`, and:
   - adds an `attachments[]` array to every message in `messages.json`
     (id, original filename, transfer name, MIME/UTI, size, exported path,
     `missing` flag, outgoing/transfer state),
   - writes `attachments.csv`,
   - replaces the old `<non-text/attachment>` placeholder with the attachment
     names (and marks missing files),
   - emits a warning listing how many attachment files could not be found.
   The JSON also carries **`is_read` / `date_read`** (and `subject`/`guid`), the
   text export appends ` [unread]` to unread incoming messages, and a new
   `messages.csv` has an `is_read` column. `attributedBody` is decoded
   (`_decode_attributed_body()`) when `message.text` is NULL, which is the
   normal case on current iOS: the UTF-8 body follows the `NSString` class
   marker, a 5-byte preamble and a 1/2/3/4-byte length.
   Real-backup check 2026-12-12: reading the WhatsApp code SMS changed
   `is_read` 0→1 and `date_read` NULL→`2026-12-12 09:08:21` in the next
   incremental backup; the exporter now reports this (`is_read: false` +
   `[unread]` before, `true` + timestamp after).
6. **Maps: distinguish “no tables” from “tables but no data”.** On the test
   device the `MapsSync` schema is present but `ZFAVORITEITEM`,
   `ZHISTORYITEM`, `ZCOLLECTION` are all empty. The exporter now warns
   *“MapsSync tables are present but contain no favorites/history/guides yet”*
   instead of pretending the schema was missing.

Shared helpers added for the binary/plist-heavy formats:
`_write_binary()` (SHA-256 manifest entry), `_image_extension()`,
`_is_jpeg()`, `_vcard_fold()`, `_safe_filename()`,
`_resolve_attachment_path()`, `_table_columns()`, `_has_table()`,
`_decode_cell()`, `_row_dict()`, `_pick()`, `_table_records()` and
`_workflow_action_ids()`. Blobs starting with `bplist00` are decoded before
JSON/CSV serialisation, so Shortcuts actions and Maps payloads stay readable.

### 4.3. Real-backup verification (iOS 27.2.1, encrypted, password provided out-of-band)

| Category | Result from the 18:53 backup |
|---|---|
| `voicememos` | 1 recording (`20261210 190646.m4a`, 32 058 B) + `recordings.csv/json/html` |
| `safari-tabs` | 2 tabs: GitHub (Local, active) + `Nyitóoldal` (Private); `recentlyClosed` excluded |
| `books-annotations` | 4 annotations (2 highlights + 2 bookmarks) from 2 books + 103-book `library.csv` |
| `shortcuts` | 1 shortcut (`Üzenet küldése`, `com.apple.MobileSMS`, 1 action) with action identifiers |
| `maps` | 0 favorites/history (schema present, data empty) |
| `safari-bookmarks` | 12 bookmarks / reading-list items |
| `safari-history` | 9 history entries |
| `calendar` | 56 events |
| `health` | 59 secure samples (plus `healthdb.sqlite` metadata) |
| `journal` | 1 entry |
| `contacts` | 1 contact (`Proba`, phone `1234`) + `photos/1.heic` |
| `messages` | `sms.db` present but empty (0 messages, 0 attachments) |

> **Important limitation:** all three available backups contain an empty
> `sms.db`, so the attachment copy path could only be exercised by the
> synthetic regression test, not by real message data. The contact-photo path
> *was* verified on real data.

### 4.4. Offline regression tests

`scripts/test_litunes_backup_export.py` builds tiny synthetic SQLite fixtures
(no device, no real backup needed) and runs both the extractor and the
exporter:

- extractor: verifies that the four new categories, the `-wal` sibling, the
  SMS attachment tree (both `HomeDomain` and `MediaDomain`) and
  `AddressBookImages.sqlitedb` are extracted;
- exporter: verifies Safari Tabs against the real iOS 27 `bookmarks` schema,
  Books joins, Shortcuts binary-plist action identifiers, Maps tables,
  contact photos (original HEIC + embedded JPEG), message attachments
  (file copy + `attachments.csv`), Notes image/audio media, and Calendar
  `RRULE` / `VALARM` / `EXDATE` / attendee / attachment export;
- legacy Safari Tabs (`tabs` table) is kept as a separate regression test.

Run with:

```bash
python3 -m unittest discover -s scripts -p 'test_*.py'
```

### 4.5. Rust CLI / TUI wiring

The Python scripts are not called directly by end users; the TUI and CLI had to
be kept in sync with the new categories:

1. **TUI backup menu (`apps/litunes-tui/src/service_icloud_manager.rs`).**
   `BACKUP_MENU_ITEMS` grew from 10 to 19 entries, so every exporter category
   has a menu row: Safari bookmarks/reading list, Safari history, Safari open
   tabs, Calendar, Health, Journal, Books highlights, Shortcuts and Maps.
   `needs_backup` now uses `(1..=BACKUP_MENU_ITEMS.len() - 3)` instead of a
   hardcoded `(1..=8)`. **Why:** the last three rows are Restore / Factory
   reset / other device actions that must not require a prior backup; keeping
   the hardcoded range would have silently skipped the “extract first” step
   for the new rows (or, worse, required a backup for destructive actions).
2. **CLI help (`apps/litunes-cli/src/main.rs`).** `BackupExtract` now lists all
   16 concrete categories (plus `all`), and `BackupExport` is described as
   “Export a category from an extracted backup (VCF/CSV/JSON/TXT/ICS/XML)”.
   **Why:** `clap`’s `--help` is the only discoverability surface for the
   Python bridge; an outdated list sends users to non-existent categories.
3. **`backup-export` clap panic (D1 regression).** `kind` used to be an
   *optional positional* placed before two *required* positionals, which made
   clap panic on **every** invocation, including `--help`. It is now
   `-k/--kind <KIND>` with `default_value = "all"`. Three parse tests guard it:
   `backup_export_accepts_kind_as_option`,
   `backup_export_kind_defaults_to_all` and
   `backup_export_short_kind_flag_works`.

### 4.6. Still open

- **Maps content:** code is ready, but no favorite/guide/history data exists in
  the test backup. GeoJSON/KML output is a possible follow-up.
  **Status 2026-12-12:** test content is being created on the device
  (favourites/history/guides), so the next backup should be used to verify the
  real Maps path instead of the synthetic fixture.
- **Shortcuts `.shortcut` re-export:** the workflow action list is exported,
  but generating an importable `.shortcut` file is not implemented.
- **Calendar write-back:** only read/export exists; pushing events back to the
  device is out of scope for now.
- **Screen Time / Mail:** intentionally not implemented on this device (no
  store / account behind them).

### 4.7. Test coverage audit — what is still untested (2026-12-12)

The encrypted 2026-12-12 backup (after the music purge) was re-extracted and
re-exported while writing this section, so the numbers below are from the real
device, not from the synthetic fixtures. Automated coverage is still thin: **5
Python tests** (`test_new_categories_export`, `test_notes_media_export`,
`test_legacy_safari_tabs_schema`, `test_new_categories_extract`, plus the
Messages read-state/`attributedBody` assertions) plus **4 Rust unit tests**
(two `Manifest.plist` encryption tests, the `idevicebackup2` argument test and
one IPSW-cancel test). There is no end-to-end backup/restore test.

| Area | Real backup (2026-12-12) | Automated coverage | Remaining gap |
|---|---|---|---|
| **Messages / SMS / iMessage** | **1 SMS** (a WhatsApp verification code, no attachment); reading it changed `is_read` 0→1 and `date_read` NULL→timestamp in the next incremental backup | synthetic (3 messages: unread incoming, outgoing + JPEG attachment, `attributedBody`-only) | iMessage/group chats, **real** attachments, non-image/multiple attachments, missing-file warning, `MediaDomain` / `Parts/` resolution |
| **WhatsApp** | `ChatStorage.sqlite` is **absent from the backup** | none | the entire exporter is untested |
| **Notes** | **4 notes** with `ZICNOTEDATA`; one note has **1 JPEG (1,016,305 B) + 3 audio** files (`com.apple.m4a-audio` / `public.mpeg-4-audio`) | real text decoding + **real media export verified**; synthetic image/audio test | PDF/video/drawing media, attachment-only notes, multiple accounts/folders, legacy `ZDATA`, trashed notes, inline attachment order |
| **Contacts** | **2 contacts**: `Proba` (phone + HEIC photo) and `István Molnár` (phone + e-mail, **no photo**, Unicode name) | real + synthetic photo test | organisation/job title/address/note, multiple phones/e-mails, PNG-only photo, missing `AddressBookImages.sqlitedb` warning, multiple photos |
| **Call History** | 1 call (`answered=0`, `type=1`) | none | incoming/outgoing/missed mapping, duration/date edge cases |
| **Voice Memos** | **2 recordings** (32,058 + 53,131 B), both audio files present | none | trashed recording, missing-audio warning, other formats |
| **Safari Bookmarks** | 7 bookmarks in 4 folders + reading list | none | deep nesting, large DB, duplicate URLs |
| **Safari History** | **157 items / 252 visits / 26 redirects** | none | titles/visit counts, very large history |
| **Safari Tabs** | **5 `Local` + 1 `Private` tabs**; `pinned`, `privatePinned`, `recentlyClosed`, `Recovered` containers are empty; `fvs-DefaultProfile` container present | real + synthetic; legacy `tabs` table synthetic only | excluding actual child rows under `recentlyClosed`/`Recovered`/pinned groups, real pinned tabs, multiple windows/tab groups |
| **Calendar** | **57 events**, **8 `Recurrence` rows**, **58 `Alarm` rows** (56 defaults + the new event's default + a `-5 min` custom alarm), 1 attachment (metadata only: the bytes are **not** in the backup), 0 participants, 0 exception dates | real + synthetic `RRULE` / `VALARM` / `EXDATE` / attendee / attachment fixture | **Fixed 2026-12-12:** `calendar.ics` now contains **8 `RRULE`** (6 plain yearly + `BYDAY=1SU;BYMONTH=5` + `BYDAY=3SU;BYMONTH=6`) and **58 `VALARM`**; `events.json` carries URL, note, attachment and attendee metadata. Remaining: attachment bytes (iOS omits the `Library/Calendar/Attachments` tree here), absolute `trigger_date`, `EMAIL` alarms, multiple recurrences per event |
| **Health** | **279 quantity samples** (5 known + 4 unknown type IDs `182/187/188/194`), **0 workouts, 0 category samples (sleep)** | none | `workouts.csv` content, category/sleep samples, full HealthKit type map, XML schema validation (the XML was generated, never re-imported) |
| **Journal** | 1 entry, 2 assets, **0 file attachments** | none | attachment copy, multiple entries |
| **Books** | **6 annotations**: 1 note (type 1), 3 highlights (type 2), 2 bookmarks (type 3); 103-book library; **one** `AEAnnotation_*` DB | synthetic note + real note/highlights/bookmarks | multiple annotation-version DBs, multiple libraries, long notes |
| **Shortcuts** | 1 shortcut / 1 action | synthetic 2 actions + real 1 action | multi-action shortcuts are synthetic-only, no-action shortcuts, `.shortcut` re-export (not implemented) |
| **Maps** | **3 history entries + 2 favourites** (the home favourite, stored as `Rudolf-Breitscheid-Straße 7`, and a dropped pin) + **2 collection items** (a saved `ZAR` place with address/category and a dropped pin); **0 `ZCOLLECTION` (guides)**, 0 RAP records, 0 visits/routes/reviewed places | synthetic favourites + collections | 2 real favourites now verified; remaining: **real guide/collection (`ZCOLLECTION`) parent**, visits/routes/reviewed places/shared trips, directory fallback (the real store is a single file), GeoJSON/KML |
| **Backup encryption** | the backup is encrypted and decrypts correctly | `Manifest.plist` parsing unit tests only | real on/off round-trip, wrong password, interactive password prompt |
| **Backup / restore engine** | **encrypted incremental `service backup` works on a locked phone** (via `idevicebackup2` child process; enter the device passcode at the prompt); pure-Rust fallback works with the phone unlocked — see §4.8 | IPSW cancel test only | restore, erase, factory reset, interrupted/cancelled backup, re-run after new data |
| **Platforms** | Linux only | none | Windows `python` bridge/path handling, CLI→Python `--json` end-to-end, TUI menu actions |

Summary of the gap types:

1. **Cannot be tested with this backup (no data / store absent):** WhatsApp,
   Health workouts/sleep, Journal attachments, Calendar participant/`EXDATE`
   rows (the attachment row exists, but its file bytes are not in the backup),
   Maps guides/`ZCOLLECTION`, visits/routes/reviewed places, and
   pinned/`recentlyClosed` tab children.
2. **Only synthetic fixtures cover it:** SMS/iMessage attachments, the legacy
   Safari `tabs` table, Shortcuts with multiple actions, Health workouts,
   Calendar attendees/`EXDATE`/attachment copying, Maps guide/collection
   parents, and the contact-photo edge cases (PNG-only / missing image DB).
3. **Deliberately not tested / destructive or platform-specific:** restore,
   erase, factory reset, interrupted backup, real encryption on/off,
   unencrypted real backups, legacy iOS schemas, Windows, and a genuinely
   large real-world library (808 MB / 103 books / 279 samples is still small).
4. **Newly real-verified on 2026-12-12:** Notes text **and media**, no-photo /
   e-mail / Unicode contacts, Safari history redirects, multiple Safari tabs,
   the Books `note` annotation type, Maps history + collection items + **2 real
   favourites** (the home favourite and a dropped pin), Messages read/unread
   state across an incremental backup, multiple Voice Memos, 279 Health
   samples, and Calendar `RRULE`/`VALARM` plus a new event carrying a URL,
   note, attachment and reminder.

The most useful next tests would be: a real iMessage/group chat with
attachments, a Maps guide/collection (`ZCOLLECTION`) and a visit/route, Health
workouts/sleep, Journal attachments, the Windows extractor/exporter bridge, a
locked-phone `service backup` where the passcode is entered at the prompt
(already verified 2026-12-12 through `idevicebackup2`), restore/erase runs, and
a real-encryption-off backup.

### 4.8. Real music purge + backup run (2026-12-12)

A real-device run to shrink the phone before a new backup produced two
findings that matter for the backup module.

**Music purge (ATC `delete_track`).** The device had 4447 tracks in 430 albums
(62,672,443,021 B). 4437 tracks were removed in 12 ATC batches and only
`Gep — A Gep` was kept (10 tracks, 119,307,446 B). `media verify music` reports
`checked=10, ok_count=10, missing_files=0`. Storage afterwards:
`music_bytes 62,672,443,021 → 119,307,446`, `amount_data_available
166.2 GB → 228.8 GB`. A first 30-track batch showed the free-space delta matches
the removed track sizes, i.e. **iOS deletes the physical
`/iTunes_Control/Music/...` files too**, not only the library rows.

**The backup never contained synced music.** After a successful backup,
`MediaDomain` contains **no** `iTunes_Control/Music/...` objects at all (only
directory entries). iOS backups omit synced media, so the old 72–82 MB backup
size was *not* a music-size artifact, and even the kept `Gep — A Gep` album is
absent from the backup. Music must be restored by re-syncing from the host
library, not from an iOS backup.

**`service backup` runs `idevicebackup2` in a child process (2026-12-12).**
Earlier attempts with the built-in Rust `mobilebackup2` client produced
`MBErrorDomain/102` and then `MBErrorDomain/104`
(`Error saving/uploading properties to snapshot ... Operation not permitted`,
`NSPOSIXErrorDomain/1`), and on a locked phone:

```
Error: backup failed (ErrorCode 208): Cannot fetch BackupAgent:BackupPassword
from keychain while device is locked (MBErrorDomain/208)
```

Analysing libimobiledevice 1.4.0 showed *how* the reference tool avoids this:
it starts `com.apple.mobilebackup2` **with the pairing record's escrow bag**
(`lockdownd_start_service_with_escrow_bag`), posts the
`com.apple.itunes-mobdev.syncWillStart` / `syncLockRequest` / `syncDidStart`
notifications through `notification_proxy`, takes the exclusive
`/com.apple.itunes.lock_sync` AFC lock, and then lets iOS present its device
passcode UI (`com.apple.LocalAuthentication.ui.presented`). Reimplementing that
in Rust (all of the above) got past the 208, but every locked-device attempt
still killed the device's `BackupAgent2`: the phone wrote crash reports
(`NSAssertionHandler` → `abort()` on `com.apple.main-thread` in
`_DLMainThreadMessagePortCallback`, with the `LocalAuthentication` teardown
deadlocked) and closed the TLS connection ~15 s in without a reply.

The reference tool on the same phone and backup directory **works while the
device is locked**: it prints
`*** Waiting for passcode to be entered on the device ***`, iOS shows the
normal device passcode prompt (no Face ID), and after the passcode is entered
the backup completes with `SnapshotState=finished`. So `service backup` no
longer forces the pure-Rust path: `run_backup_streaming` looks for
`idevicebackup2` on `PATH` and, when present, runs

```
idevicebackup2 [-u UDID] backup [--full] <backup dir>
```

as a child process (`run_streaming_cmd`: piped stdout/stderr, non-zero exit =
failure), returning its output. The pure-Rust `mobilebackup2` client stays as
a fallback for hosts without the libimobiledevice tools (it works with the
phone unlocked; it still needs testing/interop work for locked devices).

**Verified 2026-12-12 with the phone locked at start:** `ok: true`, `exit=0`,
`Backup Successful.`, `SnapshotState=finished`, `IsFullBackup=false`. So the
phone only has to be unlocked far enough for the user to **enter the passcode
at the prompt**; it may lock again during the transfer. The earlier failed
attempts left orphan objects in the destination; the successful `Manifest.db`
makes the backup consistent again.

Final state of
`~/Dokumentumok/iPhone_Backup/00008130-001679E9340A001C`: 808 MB,
13,816 `Files` rows, 1,327 domains, and `sms.db`, `AddressBook.sqlitedb`,
`Calendar.sqlitedb`, `Bookmarks.db` all present.
