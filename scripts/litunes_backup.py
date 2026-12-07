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
     - voicememos  (MediaDomain: Library/Recordings/CloudRecordings.db + *.m4a)
     - notes       (AppDomainGroup-group.com.apple.notes: NoteStore.sqlite)
     - whatsapp    (AppDomainGroup-group.net.whatsapp.WhatsApp.shared: ChatStorage.sqlite)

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
    "voicememos": ("MediaDomain", "Library/Recordings/CloudRecordings.db"),
    "notes": ("AppDomainGroup-group.com.apple.notes", "NoteStore.sqlite"),
    "whatsapp": ("AppDomainGroup-group.net.whatsapp.WhatsApp.shared", "ChatStorage.sqlite"),
}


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


def _summarize_extracted(out_dir: Path) -> None:
    sms_db = out_dir / "messages" / "sms.db"
    if sms_db.exists():
        con = sqlite3.connect(str(sms_db))
        msg_cnt = con.execute("SELECT COUNT(*) FROM message").fetchone()[0]
        chat_cnt = con.execute("SELECT COUNT(*) FROM chat").fetchone()[0]
        print(f"  [messages] {msg_cnt} messages across {chat_cnt} chats -> {sms_db}")
        con.close()

    ab_db = out_dir / "contacts" / "AddressBook.sqlitedb"
    if ab_db.exists():
        con = sqlite3.connect(str(ab_db))
        people = con.execute("SELECT COUNT(*) FROM ABPerson").fetchone()[0]
        print(f"  [contacts] {people} contacts -> {ab_db}")
        con.close()

    call_db = out_dir / "calls" / "CallHistory.storedata"
    if call_db.exists():
        con = sqlite3.connect(str(call_db))
        calls = con.execute("SELECT COUNT(*) FROM ZCALLRECORD").fetchone()[0]
        print(f"  [calls] {calls} call records -> {call_db}")
        con.close()

    vm_db = out_dir / "voicememos" / "CloudRecordings.db"
    if vm_db.exists():
        con = sqlite3.connect(str(vm_db))
        cnt = con.execute("SELECT COUNT(*) FROM ZCLOUDRECORDING").fetchone()[0]
        print(f"  [voicememos] {cnt} recordings -> {vm_db}")
        con.close()

    notes_db = out_dir / "notes" / "NoteStore.sqlite"
    if notes_db.exists():
        con = sqlite3.connect(str(notes_db))
        cnt = con.execute("SELECT COUNT(*) FROM ZICCLOUDSYNCINGOBJECT WHERE ZTITLE1 IS NOT NULL").fetchone()[0]
        print(f"  [notes] {cnt} notes -> {notes_db}")
        con.close()

    wa_db = out_dir / "whatsapp" / "ChatStorage.sqlite"
    if wa_db.exists():
        con = sqlite3.connect(str(wa_db))
        cnt = con.execute("SELECT COUNT(*) FROM ZWAMESSAGE").fetchone()[0]
        print(f"  [whatsapp] {cnt} messages -> {wa_db}")
        con.close()


def cmd_extract(args: argparse.Namespace) -> int:
    bkp_dir = _locate_udid_backup(Path(args.backup_dir).expanduser().resolve(), args.udid)
    out_dir = Path(args.output).expanduser().resolve()
    out_dir.mkdir(parents=True, exist_ok=True)

    password = args.password
    mp = plistlib.loads((bkp_dir / "Manifest.plist").read_bytes())
    if mp.get("IsEncrypted") and not password:
        if not sys.stdin.isatty():
            raise RuntimeError("A backup titkosított: nyomj 'p'-t a jelszó megadásához (vagy add meg `-p <jelszó>`-val).")
        password = getpass.getpass("Backup password: ")

    reader = BackupReader(bkp_dir, password=password)
    try:
        cats = list(CATEGORY_TARGETS.keys()) if args.category == "all" else [args.category]
        for cat in cats:
            domain, rel = CATEGORY_TARGETS[cat]
            found = reader.find_file(domain, rel)
            if not found:
                print(f"  [{cat}] not present in backup ({domain}: {rel})")
                continue
            fid, fblob = found
            target_sub = "contacts" if cat == "contacts-images" else cat
            dest = out_dir / target_sub / Path(rel).name
            reader.extract_entry(fid, fblob, dest)

        if args.category in ("all", "voicememos"):
            for fid, rel, fblob in reader.list_domain_files("MediaDomain", "Library/Recordings/"):
                if rel.endswith(".m4a"):
                    reader.extract_entry(fid, fblob, out_dir / "voicememos" / Path(rel).name)

        print("Extraction complete:")
        _summarize_extracted(out_dir)
    finally:
        reader.close()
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

    p_ext = sub.add_parser("extract", help="Extract Messages, Contacts, Calls, Voice Memos, Notes, WhatsApp")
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
    p_ext.set_defaults(func=cmd_extract)

    args = p.parse_args()
    return args.func(args)


if __name__ == "__main__":
    sys.exit(main())
