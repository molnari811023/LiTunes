#!/usr/bin/env python3
"""
LiTunes - Incremental iOS Backup Runner and Encrypted/Plain Category Extractor.

1. `run`: Invokes `idevicebackup2 backup <dir>` (full on first run, automatically
   incremental on subsequent runs when `Status.plist` / `Manifest.plist` /
   `Manifest.db` exist).
2. `extract`: Reads `Manifest.db` (decrypting iOS 10.2+ `BackupKeyBag` via
   PBKDF2-HMAC-SHA256 + PBKDF2-HMAC-SHA1 + RFC 3394 AES Key Wrap + AES-256-CBC
   when `IsEncrypted` is True) and extracts protected SQLite databases & media:
     - messages    (HomeDomain: Library/SMS/sms.db)
     - contacts    (HomeDomain: Library/AddressBook/AddressBook.sqlitedb + Images)
     - calls       (HomeDomain: Library/CallHistoryDB/CallHistory.storedata)
     - voicememos  (AppDomainGroup-group.com.apple.VoiceMemos.shared: Recordings/CloudRecordings.db + *.m4a; legacy iOS < 26: MediaDomain/Library/Recordings/)
     - notes       (AppDomainGroup-group.com.apple.notes: NoteStore.sqlite)
     - whatsapp    (AppDomainGroup-group.net.whatsapp.WhatsApp.shared: ChatStorage.sqlite)
     - safari-bookmarks (HomeDomain: Library/Safari/Bookmarks.db)
     - safari-history   (HomeDomain: Library/Safari/History.db)
     - safari-tabs      (HomeDomain: Library/Safari/SafariTabs.db)
     - calendar         (HomeDomain: Library/Calendar/Calendar.sqlitedb)
     - health           (HealthDomain: Health/healthdb_secure.sqlite + healthdb.sqlite)
     - journal          (AppDomainGroup-group.com.apple.moments: Library/moments.sqlite)
     - books-annotations (AppDomain-com.apple.iBooks: Documents/storeFiles/AEAnnotation_*.sqlite
                          + Documents/BKLibrary/BKLibrary-*.sqlite for title/author lookup)

   Pass `--json` to print one machine-readable manifest instead of human lines.

Requirements:
  - `idevicebackup2` (`libimobiledevice`) for `run`
  - Python `cryptography` package for encrypted backups

Examples:
  ./litunes_backup.py run ./backups
  ./litunes_backup.py extract ./backups ./backup_extracted
  ./litunes_backup.py extract ./backups ./backup_extracted -c contacts -p 1234
"""

from __future__ import annotations

import argparse
import getpass
import hashlib
import json
import os
import plistlib
import shutil
import sqlite3
import struct
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any

from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes
from cryptography.hazmat.primitives.keywrap import aes_key_unwrap


CATEGORY_TARGETS: dict[str, tuple[str, str]] = {
    "messages": ("HomeDomain", "Library/SMS/sms.db"),
    "contacts": ("HomeDomain", "Library/AddressBook/AddressBook.sqlitedb"),
    "contacts-images": ("HomeDomain", "Library/AddressBook/AddressBookImages.sqlitedb"),
    "calls": ("HomeDomain", "Library/CallHistoryDB/CallHistory.storedata"),
    "voicememos": ("AppDomainGroup-group.com.apple.VoiceMemos.shared", "Recordings/CloudRecordings.db"),
    "notes": ("AppDomainGroup-group.com.apple.notes", "NoteStore.sqlite"),
    "whatsapp": ("AppDomainGroup-group.net.whatsapp.WhatsApp.shared", "ChatStorage.sqlite"),
    "safari-bookmarks": ("HomeDomain", "Library/Safari/Bookmarks.db"),
    "safari-history": ("HomeDomain", "Library/Safari/History.db"),
    "safari-tabs": ("HomeDomain", "Library/Safari/SafariTabs.db"),
    "calendar": ("HomeDomain", "Library/Calendar/Calendar.sqlitedb"),
    "health": ("HealthDomain", "Health/healthdb_secure.sqlite"),
    "journal": ("AppDomainGroup-group.com.apple.moments", "Library/moments.sqlite"),
    "books-annotations": ("AppDomain-com.apple.iBooks", "Documents/"),
    "preview-documents": ("HomeDomain", "Library/Mobile Documents/com~apple~Preview/Documents/"),
}

# Legacy iOS (< 26) locations, tried only when the primary target is absent.
CATEGORY_FALLBACKS: dict[str, tuple[str, str]] = {
    "voicememos": ("MediaDomain", "Library/Recordings/CloudRecordings.db"),
}

# SQLite databases are only consistent when their write-ahead log is extracted
# alongside them.
SQLITE_SIBLINGS = ("", "-wal", "-shm")

# Extra files a category needs besides its main database.
AUXILIARY_TARGETS: dict[str, list[tuple[str, str]]] = {
    "health": [("HealthDomain", "Health/healthdb.sqlite")],
}

# `books-annotations` has no fixed file name: iOS ships versioned
# `AEAnnotation_*.sqlite` databases plus a `BKLibrary-*.sqlite` catalogue. We
# search the whole `Documents/` tree of both Books domains and pull every file
# whose basename starts with one of these prefixes.
BOOKS_DOMAINS = (
    "AppDomain-com.apple.iBooks",
    "AppDomainGroup-group.com.apple.iBooks",
)
BOOKS_PREFIXES = ("AEAnnotation_", "BKLibrary-")

# `preview-documents` collects Apple Preview (com.apple.Preview) documents,
# scanned PDFs saved to iCloud Drive, and "On My iPhone" FileProvider files.
# Each tuple is (backup_domain, relative_prefix, output_subdir).
PREVIEW_DOC_SOURCES: tuple[tuple[str, str, str], ...] = (
    ("HomeDomain", "Library/Mobile Documents/com~apple~Preview/Documents/", "Preview"),
    ("HomeDomain", "Library/Mobile Documents/com~apple~CloudDocs/", "iCloudDrive"),
    ("AppDomainGroup-group.com.apple.FileProvider.LocalStorage", "File Provider Storage/", "OnMyiPhone"),
    ("AppDomain-com.apple.Preview", "Documents/", "LocalPreview"),
)


class EncryptedBackupDecryptor:
    """Minimal iOS BackupKeyBag decryptor using `cryptography`."""

    def __init__(self, keybag_blob: bytes, password: str) -> None:
        self.class_keys: dict[int, dict[bytes, Any]] = {}
        self._parse_keybag(keybag_blob)
        self._unlock(password.encode("utf-8"))

    def _parse_keybag(self, blob: bytes) -> None:
        pos = 0
        current_uuid: bytes | None = None
        current: dict[bytes, Any] = {}
        while pos + 8 <= len(blob):
            tag = blob[pos : pos + 4]
            length = struct.unpack(">I", blob[pos + 4 : pos + 8])[0]
            val = blob[pos + 8 : pos + 8 + length]
            pos += 8 + length
            if tag == b"SALT":
                self.salt = val
            elif tag == b"ITER":
                self.iterations = struct.unpack(">I", val)[0]
            elif tag == b"DPSL":
                self.dpsl = val
            elif tag == b"DPIC":
                self.dpic = struct.unpack(">I", val)[0]

            if tag == b"UUID":
                if current_uuid is not None and b"CLAS" in current:
                    clas = struct.unpack(">I", current[b"CLAS"])[0]
                    self.class_keys[clas] = current
                current_uuid = val
                current = {b"UUID": val}
            elif current_uuid is not None:
                current[tag] = val
            else:
                current[tag] = val

        if current_uuid is not None and b"CLAS" in current:
            clas = struct.unpack(">I", current[b"CLAS"])[0]
            self.class_keys[clas] = current

    def _unlock(self, password: bytes) -> None:
        # iOS 10.2+ double-PBKDF2 (SHA-256 then SHA-1) when DPSL/DPIC are present
        if hasattr(self, "dpsl") and hasattr(self, "dpic"):
            pass1 = hashlib.pbkdf2_hmac("sha256", password, self.dpsl, self.dpic, 32)
            passphrase_key = hashlib.pbkdf2_hmac(
                "sha1", pass1, self.salt, self.iterations, 32
            )
        else:
            passphrase_key = hashlib.pbkdf2_hmac(
                "sha1", password, self.salt, self.iterations, 32
            )

        for clas, item in self.class_keys.items():
            wpky = item.get(b"WPKY")
            wrap = struct.unpack(">I", item[b"WRAP"])[0] if b"WRAP" in item else 0
            if wpky and (wrap & 2):
                item[b"KEY"] = aes_key_unwrap(passphrase_key, wpky)

    def unwrap_key_for_file(self, protection_class: int, persistent_key: bytes) -> bytes:
        ck = self.class_keys.get(protection_class, {}).get(b"KEY")
        if not ck:
            raise ValueError(f"Missing unlocked class key for class {protection_class}")
        if len(persistent_key) == 44:
            # 4-byte class prefix + 40-byte wrapped 32-byte key
            wrapped = persistent_key[4:]
        else:
            wrapped = persistent_key
        return aes_key_unwrap(ck, wrapped)

    @staticmethod
    def decrypt_aes_cbc(data: bytes, key: bytes) -> bytes:
        cipher = Cipher(algorithms.AES(key), modes.CBC(b"\x00" * 16))
        dec = cipher.decryptor()
        raw = dec.update(data) + dec.finalize()
        pad = raw[-1]
        if 1 <= pad <= 16:
            return raw[:-pad]
        return raw

    def decrypt_file(
        self, src: Path, dst: Path, protection_class: int, persistent_key: bytes
    ) -> None:
        file_key = self.unwrap_key_for_file(protection_class, persistent_key)
        cipher = Cipher(algorithms.AES(file_key), modes.CBC(b"\x00" * 16))
        dec = cipher.decryptor()
        dst.parent.mkdir(parents=True, exist_ok=True)
        with src.open("rb") as fin, dst.open("wb") as fout:
            prev = b""
            while True:
                chunk = fin.read(65536)
                if not chunk:
                    break
                if prev:
                    fout.write(dec.update(prev))
                prev = chunk
            if prev:
                last = dec.update(prev) + dec.finalize()
                pad = last[-1]
                if 1 <= pad <= 16:
                    last = last[:-pad]
                fout.write(last)


class BackupReader:
    def __init__(self, backup_dir: Path, password: str | None = None) -> None:
        self.backup_dir = backup_dir
        manifest_plist_path = backup_dir / "Manifest.plist"
        if not manifest_plist_path.exists():
            raise FileNotFoundError(f"Manifest.plist not found in {backup_dir}")
        self.manifest_plist = plistlib.loads(manifest_plist_path.read_bytes())
        self.is_encrypted = bool(self.manifest_plist.get("IsEncrypted", False))
        self.decryptor: EncryptedBackupDecryptor | None = None
        if self.is_encrypted:
            if not password:
                raise ValueError(
                    "Backup is encrypted. Provide --password (or enter interactively)."
                )
            self.decryptor = EncryptedBackupDecryptor(
                self.manifest_plist["BackupKeyBag"], password
            )

        self._tmp_dir = Path(tempfile.mkdtemp(prefix="litunes_bkp_"))
        self.manifest_db_path = self._prepare_manifest_db()
        self.conn = sqlite3.connect(str(self.manifest_db_path))

    def _prepare_manifest_db(self) -> Path:
        raw_db = self.backup_dir / "Manifest.db"
        if not raw_db.exists():
            raise FileNotFoundError(f"Manifest.db not found in {self.backup_dir}")
        if not self.is_encrypted:
            return raw_db
        assert self.decryptor is not None
        mkey = self.manifest_plist["ManifestKey"]
        clas = struct.unpack("<I", mkey[:4])[0]
        wrapped = mkey[4:]
        db_key = self.decryptor.unwrap_key_for_file(clas, wrapped)
        decrypted_db = self._tmp_dir / "Manifest.db"
        cipher = Cipher(algorithms.AES(db_key), modes.CBC(b"\x00" * 16))
        dec = cipher.decryptor()
        data = raw_db.read_bytes()
        plain = dec.update(data) + dec.finalize()
        pad = plain[-1]
        if 1 <= pad <= 16:
            plain = plain[:-pad]
        decrypted_db.write_bytes(plain)
        return decrypted_db

    def find_file(self, domain: str, relative_path: str) -> tuple[str, bytes] | None:
        row = self.conn.execute(
            "SELECT fileID, file FROM Files WHERE domain = ? AND relativePath = ?",
            (domain, relative_path),
        ).fetchone()
        return (row[0], row[1]) if row else None

    def list_domain_files(self, domain: str, like_prefix: str) -> list[tuple[str, str, bytes]]:
        rows = self.conn.execute(
            "SELECT fileID, relativePath, file FROM Files WHERE domain = ? AND relativePath LIKE ? AND flags = 1",
            (domain, f"{like_prefix}%"),
        ).fetchall()
        return [(r[0], r[1], r[2]) for r in rows]

    def extract_entry(self, file_id: str, file_blob: bytes, dest: Path) -> Path:
        src = self.backup_dir / file_id[:2] / file_id
        if not src.exists():
            raise FileNotFoundError(f"Backup object missing: {src}")
        dest.parent.mkdir(parents=True, exist_ok=True)
        if not self.is_encrypted:
            shutil.copy2(src, dest)
            return dest

        assert self.decryptor is not None
        meta = plistlib.loads(file_blob)
        objects = meta.get("$objects", [])
        enc_key = None
        prot_class = None
        for obj in objects:
            if isinstance(obj, dict):
                if "EncryptionKey" in obj and "ProtectionClass" in obj:
                    prot_class = obj["ProtectionClass"]
                    ek_ref = obj["EncryptionKey"]
                    # UID object in NSKeyedArchiver
                    idx = getattr(ek_ref, "data", None)
                    if idx is not None and idx < len(objects):
                        ek_obj = objects[idx]
                        if isinstance(ek_obj, dict) and "NS.data" in ek_obj:
                            enc_key = ek_obj["NS.data"]
                        elif isinstance(ek_obj, bytes):
                            enc_key = ek_obj
        if enc_key is None or prot_class is None:
            # Unencrypted file inside encrypted backup
            shutil.copy2(src, dest)
            return dest
        self.decryptor.decrypt_file(src, dest, prot_class, enc_key)
        return dest

    def close(self) -> None:
        self.conn.close()
        shutil.rmtree(self._tmp_dir, ignore_errors=True)


def _locate_udid_backup(root: Path, udid: str | None) -> Path:
    if (root / "Manifest.plist").exists():
        return root
    if udid and (root / udid / "Manifest.plist").exists():
        return root / udid
    candidates = [p for p in root.iterdir() if p.is_dir() and (p / "Manifest.plist").exists()]
    if len(candidates) == 1:
        return candidates[0]
    raise FileNotFoundError(
        f"Could not locate a unique backup directory under {root}; pass --udid or point directly to <root>/<UDID>"
    )


def _sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def _manifest_file(out_dir: Path, path: Path) -> dict[str, Any]:
    return {
        "relative_path": path.relative_to(out_dir).as_posix(),
        "size": path.stat().st_size,
        "sha256": _sha256(path),
    }


def _summarize_extracted(out_dir: Path, human=print) -> None:
    def count(db: Path, sql: str) -> int | None:
        if not db.exists():
            return None
        con = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
        try:
            return int(con.execute(sql).fetchone()[0])
        except sqlite3.Error:
            return None
        finally:
            con.close()

    for rel, label, sql in [
        ("messages/sms.db", "messages", "SELECT COUNT(*) FROM message"),
        ("contacts/AddressBook.sqlitedb", "contacts", "SELECT COUNT(*) FROM ABPerson"),
        ("calls/CallHistory.storedata", "calls", "SELECT COUNT(*) FROM ZCALLRECORD"),
        ("voicememos/CloudRecordings.db", "voicememos", "SELECT COUNT(*) FROM ZCLOUDRECORDING"),
        ("notes/NoteStore.sqlite", "notes", "SELECT COUNT(*) FROM ZICCLOUDSYNCINGOBJECT WHERE ZTITLE1 IS NOT NULL"),
        ("whatsapp/ChatStorage.sqlite", "whatsapp", "SELECT COUNT(*) FROM ZWAMESSAGE"),
        ("safari-bookmarks/Bookmarks.db", "safari-bookmarks", "SELECT COUNT(*) FROM bookmarks"),
        ("safari-history/History.db", "safari-history", "SELECT COUNT(*) FROM history_items"),
        ("safari-tabs/SafariTabs.db", "safari-tabs", "SELECT COUNT(*) FROM tabs"),
        ("calendar/Calendar.sqlitedb", "calendar", "SELECT COUNT(*) FROM CalendarItem"),
        ("health/healthdb_secure.sqlite", "health", "SELECT COUNT(*) FROM samples"),
        ("journal/Library/moments.sqlite", "journal", "SELECT COUNT(*) FROM ZJOURNALENTRYMO"),
    ]:
        db = out_dir / rel
        value = count(db, sql)
        if value is not None:
            human(f"  [{label}] {value} record(s) -> {db}")

    for db in sorted((out_dir / "books-annotations").glob("AEAnnotation*.sqlite")):
        value = count(db, "SELECT COUNT(*) FROM ZAEANNOTATION")
        if value is not None:
            human(f"  [books-annotations] {value} record(s) -> {db}")

    pdir = out_dir / "preview-documents"
    if pdir.is_dir():
        pfiles = [p for p in pdir.rglob("*") if p.is_file()]
        if pfiles:
            human(f"  [preview-documents] {len(pfiles)} file(s) -> {pdir}")


def _extract_with_siblings(
    reader: BackupReader,
    out_dir: Path,
    domain: str,
    rel: str,
    target_sub: str,
    entry: dict[str, Any],
    human=print,
) -> bool:
    """Extract a SQLite database and its -wal/-shm siblings, if present."""
    parent = Path(rel).parent
    base = Path(rel).name
    copied = False
    for suffix in SQLITE_SIBLINGS:
        candidate = (parent / (base + suffix)).as_posix() if parent.parts else base + suffix
        found = reader.find_file(domain, candidate)
        if not found:
            continue
        fid, fblob = found
        dest = out_dir / target_sub / (base + suffix)
        reader.extract_entry(fid, fblob, dest)
        entry["files"].append(_manifest_file(out_dir, dest))
        human(f"    + {dest.relative_to(out_dir)} ({dest.stat().st_size} B)")
        copied = True
    return copied


def _safe_dest(base_dir: Path, rel_path: str | Path) -> Path | None:
    """Resolve `base_dir / rel_path` while rejecting path traversal (`..`, absolute paths)."""
    raw = str(rel_path).replace("\\", "/")
    if not raw or raw.startswith("/"):
        return None
    parts = [p for p in Path(raw).parts if p not in ("", ".")]
    if not parts or any(p == ".." or ":" in p for p in parts):
        return None
    base_resolved = base_dir.resolve()
    candidate = (base_resolved / Path(*parts)).resolve()
    try:
        candidate.relative_to(base_resolved)
    except ValueError:
        return None
    return base_dir / Path(*parts)


def cmd_extract(args: argparse.Namespace) -> int:
    bkp_dir = _locate_udid_backup(Path(args.backup_dir).expanduser().resolve(), args.udid)
    out_dir = Path(args.output).expanduser().resolve()
    out_dir.mkdir(parents=True, exist_ok=True)

    json_mode = bool(getattr(args, "json", False))

    def human(*parts: Any) -> None:
        print(*parts, file=sys.stderr if json_mode else sys.stdout)

    password = args.password or os.environ.get("BACKUP_PASSWORD")
    mp = plistlib.loads((bkp_dir / "Manifest.plist").read_bytes())
    if mp.get("IsEncrypted") and not password:
        if not sys.stdin.isatty():
            raise RuntimeError("A backup titkosított: nyomj 'p'-t a jelszó megadásához (vagy add meg `-p <jelszó>`-val).")
        password = getpass.getpass("Backup password: ")

    manifest: dict[str, Any] = {
        "backup_dir": str(bkp_dir),
        "output_dir": str(out_dir),
        "udid": bkp_dir.name,
        "encrypted": bool(mp.get("IsEncrypted")),
        "categories": [],
    }

    reader = BackupReader(bkp_dir, password=password)
    try:
        cats = list(CATEGORY_TARGETS.keys()) if args.category == "all" else [args.category]
        for cat in cats:
            entry: dict[str, Any] = {"name": cat, "present": False, "files": [], "warnings": []}
            manifest["categories"].append(entry)

            domain, rel = CATEGORY_TARGETS[cat]
            target_sub = "contacts" if cat == "contacts-images" else cat

            if cat == "books-annotations":
                # Versioned Core Data stores: match by basename across both
                # Books containers, not by a fixed relativePath.
                seen: set[str] = set()
                for bdomain in BOOKS_DOMAINS:
                    for _fid, child, _fblob in reader.list_domain_files(bdomain, rel):
                        name = Path(child).name
                        if name in seen or not name.endswith(".sqlite"):
                            continue
                        if not name.startswith(BOOKS_PREFIXES):
                            continue
                        seen.add(name)
                        _extract_with_siblings(
                            reader, out_dir, bdomain, child, target_sub, entry, human
                        )
                if seen:
                    entry["present"] = True
                else:
                    entry["warnings"].append(
                        "no AEAnnotation*/BKLibrary* database found"
                    )
                    human(f"  [{cat}] not present in backup ({domain}: {rel})")
                continue

            if cat == "preview-documents":
                copied_docs = 0
                skipped_stubs = 0
                for pdomain, prefix, subdir in PREVIEW_DOC_SOURCES:
                    for fid, child, fblob in reader.list_domain_files(pdomain, prefix):
                        rel_after = child[len(prefix):] if child.startswith(prefix) else child
                        parts = Path(rel_after).parts
                        if not parts or any(part.startswith(".") for part in parts):
                            continue
                        # Skip 0-byte iCloud-only placeholder stubs.
                        try:
                            meta_plist = plistlib.loads(fblob)
                            fsize = next(
                                (
                                    o.get("Size", 0)
                                    for o in meta_plist.get("$objects", [])
                                    if isinstance(o, dict) and "Size" in o
                                ),
                                None,
                            )
                            if fsize == 0:
                                skipped_stubs += 1
                                continue
                        except Exception:
                            pass
                        dest = _safe_dest(out_dir / target_sub / subdir, rel_after)
                        if dest is None:
                            entry["warnings"].append(f"skipped unsafe path: {child}")
                            continue
                        reader.extract_entry(fid, fblob, dest)
                        entry["files"].append(_manifest_file(out_dir, dest))
                        copied_docs += 1
                if copied_docs:
                    entry["present"] = True
                    human(f"    + {copied_docs} preview/document file(s)")
                    if skipped_stubs:
                        entry["warnings"].append(
                            f"skipped {skipped_stubs} 0-byte iCloud-only stub file(s)"
                        )
                else:
                    entry["warnings"].append("no Preview or local document files found in backup")
                    human(f"  [{cat}] not present in backup")
                continue

            found = reader.find_file(domain, rel)
            if not found and cat in CATEGORY_FALLBACKS:
                fdomain, frel = CATEGORY_FALLBACKS[cat]
                found = reader.find_file(fdomain, frel)
                if found:
                    domain, rel = fdomain, frel
            if not found:
                entry["warnings"].append(f"not found: {domain}: {rel}")
                human(f"  [{cat}] not present in backup ({domain}: {rel})")
                continue
            entry["present"] = True

            if cat == "journal":
                # The journal keeps entries, attachments and external support
                # data in one app-group container; copy all of it, preserving
                # relative paths.
                for fid, child, fblob in reader.list_domain_files(domain, ""):
                    dest = _safe_dest(out_dir / target_sub, child)
                    if dest is None:
                        entry["warnings"].append(f"skipped unsafe path: {child}")
                        continue
                    reader.extract_entry(fid, fblob, dest)
                    entry["files"].append(_manifest_file(out_dir, dest))
                    human(f"    + {dest.relative_to(out_dir)} ({dest.stat().st_size} B)")
            else:
                if not _extract_with_siblings(
                    reader, out_dir, domain, rel, target_sub, entry, human
                ):
                    entry["warnings"].append(f"empty extraction: {domain}: {rel}")
                for aux_domain, aux_rel in AUXILIARY_TARGETS.get(cat, []):
                    _extract_with_siblings(
                        reader, out_dir, aux_domain, aux_rel, target_sub, entry, human
                    )

            if cat == "calendar":
                # Calendar file attachments live beside the database under
                # `Library/Calendar/Attachments/...`; `AttachmentFile.local_path`
                # stores them relative to the database (`Attachments/...`).
                calendar_dir = Path("Library/Calendar")
                for fid, child, fblob in reader.list_domain_files(
                    domain, "Library/Calendar/Attachments/"
                ):
                    try:
                        relative = Path(child).relative_to(calendar_dir)
                    except ValueError:
                        relative = Path(child).name
                    dest = _safe_dest(out_dir / target_sub, relative)
                    if dest is None:
                        entry["warnings"].append(f"skipped unsafe path: {child}")
                        continue
                    reader.extract_entry(fid, fblob, dest)
                    entry["files"].append(_manifest_file(out_dir, dest))
                    human(f"    + {dest.relative_to(out_dir)} ({dest.stat().st_size} B)")

            if cat == "voicememos":
                # iOS 26+ stores recordings in the VoiceMemos app-group domain;
                # fall back to the old MediaDomain path for older backups.
                vm_sources = [
                    ("AppDomainGroup-group.com.apple.VoiceMemos.shared", "Recordings/"),
                    ("MediaDomain", "Library/Recordings/"),
                ]
                seen: set[str] = set()
                copied_audio = 0
                for vm_domain, vm_prefix in vm_sources:
                    for fid, audio_rel, fblob in reader.list_domain_files(vm_domain, vm_prefix):
                        rel_path = Path(audio_rel)
                        if rel_path.suffix.lower() not in {".m4a", ".qta", ".caf", ".wav", ".aac"}:
                            continue
                        # `ApplicationAssets/<UUID>/composedAsset.m4a` is byte-identical
                        # to the main recording; extract it only if the edited version
                        # is explicitly wanted.
                        if "ApplicationAssets" in rel_path.parts:
                            continue
                        name = rel_path.name
                        if name in seen:
                            continue
                        seen.add(name)
                        dest = out_dir / "voicememos" / name
                        reader.extract_entry(fid, fblob, dest)
                        entry["files"].append(_manifest_file(out_dir, dest))
                        human(f"    + {dest.relative_to(out_dir)} ({dest.stat().st_size} B)")
                        copied_audio += 1
                if copied_audio == 0:
                    entry["warnings"].append("no Voice Memos audio files found")

            if cat == "messages":
                # SMS/iMessage attachments live next to the database in
                # `Library/SMS/Attachments/` (modern) or `Library/SMS/Parts/`
                # (legacy). Preserve their relative paths so the exporter can
                # resolve the `attachment.filename` values from sms.db.
                copied_attachments = 0
                for att_domain in (
                    domain,
                    "MediaDomain",
                ):
                    for prefix in ("Library/SMS/Attachments/", "Library/SMS/Parts/"):
                        for fid, child, fblob in reader.list_domain_files(att_domain, prefix):
                            rel_after = child[len("Library/SMS/") :]
                            if not rel_after:
                                continue
                            dest = _safe_dest(out_dir / target_sub, rel_after)
                            if dest is None:
                                entry["warnings"].append(f"skipped unsafe path: {child}")
                                continue
                            reader.extract_entry(fid, fblob, dest)
                            entry["files"].append(_manifest_file(out_dir, dest))
                            copied_attachments += 1
                if copied_attachments:
                    human(f"    + {copied_attachments} message attachment(s)")

            if cat == "notes":
                # Notes attachments live under
                # `Accounts/<account>/Media/<media-uuid>/<version>/<file>` in
                # the notes app-group. The exporter resolves them through
                # `ZICCLOUDSYNCINGOBJECT.ZMEDIA -> ZIDENTIFIER`.
                copied_media = 0
                for fid, child, fblob in reader.list_domain_files(domain, "Accounts/"):
                    if "Media" not in Path(child).parts:
                        continue
                    dest = _safe_dest(out_dir / target_sub, child)
                    if dest is None:
                        entry["warnings"].append(f"skipped unsafe path: {child}")
                        continue
                    reader.extract_entry(fid, fblob, dest)
                    entry["files"].append(_manifest_file(out_dir, dest))
                    copied_media += 1
                if copied_media:
                    human(f"    + {copied_media} note media file(s)")

            if cat == "whatsapp":
                # WhatsApp attachments live under `Message/Media/...` in the
                # WhatsApp app-group, matching `ZWAMEDIAITEM.ZMEDIALOCALPATH`
                # (`Media/...`) once the leading `Message/` prefix is stripped.
                copied_wa_media = 0
                for fid, child, fblob in reader.list_domain_files(domain, "Message/Media/"):
                    lower = child.lower()
                    if lower.endswith(".thumb") or lower.endswith(".mmsthumb"):
                        continue
                    rel_after = child[len("Message/"):] if child.startswith("Message/") else child
                    dest = _safe_dest(out_dir / target_sub, rel_after)
                    if dest is None:
                        entry["warnings"].append(f"skipped unsafe path: {child}")
                        continue
                    reader.extract_entry(fid, fblob, dest)
                    entry["files"].append(_manifest_file(out_dir, dest))
                    copied_wa_media += 1
                if copied_wa_media:
                    human(f"    + {copied_wa_media} whatsapp media file(s)")

        human("Extraction complete:")
        _summarize_extracted(out_dir, human)
    finally:
        reader.close()

    if json_mode:
        print(json.dumps(manifest, indent=2, ensure_ascii=False))
    return 0


def cmd_run(args: argparse.Namespace) -> int:
    bdir = Path(args.backup_dir).expanduser().resolve()
    bdir.mkdir(parents=True, exist_ok=True)
    cmd = ["idevicebackup2"]
    if args.udid:
        cmd.extend(["-u", args.udid])
    cmd.extend(["backup", str(bdir)])
    return subprocess.call(cmd)


def main() -> int:
    p = argparse.ArgumentParser(
        description="LiTunes incremental backup runner and encrypted category extractor.",
        formatter_class=argparse.RawDescriptionHelpFormatter,
        epilog=(
            "Examples:\n"
            "  litunes_backup.py run ./backups\n"
            "  litunes_backup.py extract ./backups ./backup_extracted\n"
            "  litunes_backup.py extract ./backups ./backup_extracted -c messages -p SECRET"
        ),
    )
    p.add_argument("-u", "--udid", help="Target device UDID (optional)")
    sub = p.add_subparsers(dest="command", required=True)

    p_run = sub.add_parser("run", help="Run incremental idevicebackup2 backup")
    p_run.add_argument("backup_dir", help="Backup root directory")
    p_run.set_defaults(func=cmd_run)

    p_ext = sub.add_parser(
        "extract",
        help=(
            "Extract Messages, Contacts, Calls, Voice Memos, Notes, WhatsApp, "
            "Safari (bookmarks/history/tabs), Calendar, Health, Journal and "
            "Books annotations"
        ),
    )
    p_ext.add_argument("backup_dir", help="Backup root or <root>/<UDID> directory")
    p_ext.add_argument("output", help="Destination directory for extracted SQLite/media")
    p_ext.add_argument(
        "-c",
        "--category",
        choices=["all", *CATEGORY_TARGETS.keys()],
        default="all",
        help="Category to extract (default: %(default)s)",
    )
    p_ext.add_argument("-p", "--password", help="Backup encryption password (prompted interactively if omitted)")
    p_ext.add_argument("-j", "--json", action="store_true", help="Print one JSON manifest instead of human lines")
    p_ext.set_defaults(func=cmd_extract)

    args = p.parse_args()
    try:
        return args.func(args)
    except KeyboardInterrupt:
        print("\nCancelled.", file=sys.stderr)
        return 130
    except Exception as exc:  # noqa: BLE001 - CLI boundary
        if getattr(args, "json", False):
            print(
                json.dumps(
                    {
                        "ok": False,
                        "error": {"code": type(exc).__name__, "message": str(exc)},
                    },
                    indent=2,
                    ensure_ascii=False,
                )
            )
            return 1
        print(f"Error: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    try:
        sys.exit(main())
    except KeyboardInterrupt:
        sys.exit(130)
