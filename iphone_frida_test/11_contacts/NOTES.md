# 11 — Contacts — `mobilebackup2` + `com.apple.mobilesync`

> **Date:** 2026-12-03  
> **Test:** Opening Contacts, import attempt (`test_contact.vcf`), then exporting to PC  
> **Test Device:** `iPhone16,2`, iOS `27.2.1` (`24B156`)

---

## 1. Summary — Two Protocols Working Together

When iMazing opens the **Contacts** view (`22:34:51 – 22:35:44`), it executes two consecutive steps:

1. **Incremental `com.apple.mobilebackup2` backup (`22:34:51 – 22:35:44`):**
   - Reads the full contacts database from the backup:
     - **Domain:** `HomeDomain`
     - **Database:** `Library/AddressBook/AddressBook.sqlitedb`
     - **Contact photos:** `Library/AddressBook/AddressBookImages.sqlitedb`
   - This includes **iCloud**, Exchange, Gmail, and local contacts!
2. **`com.apple.mobilesync` (`com.apple.Contacts`, `22:35:44.808`):**
   - Direct USB SyncServices channel for two-way reading/writing of local ("On My iPhone") contacts (`libimobiledevice` supports this natively via `mobilesync_client_t`!).
   - When **iCloud Contacts** is enabled on the phone (no local "On My iPhone" records), `com.apple.mobilesync` returns an empty `{}` record list and will not accept writes into the iCloud account.
3. **Export (`.vcf` / CSV, `22:39`):**
   - **ZERO USB traffic!** iMazing generates the `.vcf` / CSV file purely locally from the already-extracted `AddressBook.sqlitedb` SQLite tables (`ABPerson`, `ABMultiValue`, `ABGroup`, `ABGroupMembers`).

---

## 2. Exact Captured `com.apple.mobilesync` Message Sequence (`22:35:44`)

```text
1. AMDeviceSecureStartService("com.apple.mobilesync")

2. DeviceLink handshake:
   ← ['DLMessageVersionExchange', 400, 100]
   → ['DLMessageVersionExchange', 'DLVersionsOk', 400]
   ← ['DLMessageDeviceReady']

3. Request dataclass sync (version = 106):
   → ['SDMessageSyncDataClassWithDevice', 'com.apple.Contacts', '---', '<timestamp>', 106, '___EmptyParameterString___']
   ← ['SDMessageSyncDataClassWithComputer', 'com.apple.Contacts', '<last_anchor>', '<new_anchor>', 'SDSyncTypeSlow', 106, '___EmptyParameterString___']

4. Fetch records:
   → ['SDMessageGetAllRecordsFromDevice', 'com.apple.Contacts']
   ← ['SDMessageProcessChanges', 'com.apple.Contacts', {<records>}, True/False, '___EmptyParameterString___']  (in chunks)
   → ['SDMessageAcknowledgeChangesFromDevice', 'com.apple.Contacts']

5. Write window (if the PC wants to push new/modified contacts, it sends SDMessageProcessChanges here!):
   ← ['SDMessageDeviceReadyToReceiveChanges', 'com.apple.Contacts']
   → ['SDMessageFinishSessionOnDevice', 'com.apple.Contacts']
   ← ['SDMessageDeviceFinishedSession', 'com.apple.Contacts']
```

---

## 3. Linux Implementation

- **Read + vCard/CSV export (all contacts, including iCloud):**
  1. Shared incremental backup: `idevicebackup2 backup ~/iphone_backup/`
  2. Read `HomeDomain` → `Library/AddressBook/AddressBook.sqlitedb` (+ `AddressBookImages.sqlitedb`) with SQLite → generate `.vcf` / CSV locally!
- **Direct USB sync / write of local contacts (when iCloud Contacts is disabled):**
  - `libimobiledevice` built-in **`mobilesync`** API (`mobilesync_start`, `mobilesync_receive_changes`, `mobilesync_send_changes`, dataclass: `com.apple.Contacts`, version `106`).
