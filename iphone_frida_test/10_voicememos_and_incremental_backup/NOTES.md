# 10 — Voice Memos and Incremental `mobilebackup2` Backup

> **Date:** 2026-12-03  
> **Test:** Drag-and-drop attempt of `test_voicememo.m4a` (not supported) + loading / refreshing Voice Memos in iMazing (`22:28:09 – 22:29:14`)  
> **Test Device:** `iPhone16,2`, iOS `27.2.1` (`24B156`)

---

## 1. Summary — Two Big Questions Answered at Once

1. **Voice Memos:**
   - **Upload is not supported** (on modern iOS, Voice Memos live in a protected container rather than plain AFC / `VoiceMemo` USB sync).
   - Although iMazing still checks the legacy `/iTunes_Control/iTunes/VoiceMemos.plist` file over AFC (`22:28:10`), it reads the actual records and `.m4a` recordings from a **`com.apple.mobilebackup2` backup**!
   - Location of Voice Memos inside the backup (`Manifest.db`):
     - **Domain:** `MediaDomain`
     - **Database:** `Library/Recordings/CloudRecordings.db` (SQLite: titles, dates, duration, filename)
     - **Audio files:** `Library/Recordings/*.m4a`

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
| **Voice Memos** | `MediaDomain` | `Library/Recordings/CloudRecordings.db` + `Library/Recordings/*.m4a` |
| **Messages (SMS / iMessage)** | `HomeDomain` | `Library/SMS/sms.db` + `Library/SMS/Attachments/...` |
| **Call History** | `HomeDomain` | `Library/CallHistoryDB/CallHistory.storedata` |
| **Notes** | `AppDomainGroup-group.com.apple.notes` | `NoteStore.sqlite` |
| **Contacts** | `HomeDomain` | `Library/AddressBook/AddressBook.sqlitedb` |
| **WhatsApp** | `AppDomainGroup-group.net.whatsapp.WhatsApp.shared` | `ChatStorage.sqlite` + `Message/Media/...` |
