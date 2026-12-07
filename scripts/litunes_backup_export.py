#!/usr/bin/env python3
"""
LiTunes - Backup SQLite Database Exporter (`VCF` / `CSV` / `JSON` / `TXT`).

Converts the decrypted SQLite databases produced by `litunes_backup.py extract`
into portable, human-readable formats completely offline:
  - contacts : `AddressBook.sqlitedb`    -> `contacts.vcf` (vCard 3.0) + `contacts.csv`
  - messages : `sms.db`                  -> `messages.json` + `messages.txt`
  - calls    : `CallHistory.storedata`   -> `calls.csv` + `calls.json`
  - notes    : `NoteStore.sqlite`        -> `notes.json` + `notes.txt`

Requirements:
  - Standard Python 3 (`sqlite3`, `csv`, `json`) — no device connection needed.

Examples:
  ./litunes_backup_export.py all ./backup_extracted ./exported_readable
  ./litunes_backup_export.py contacts ./backup_extracted ./exported_contacts
"""

from __future__ import annotations

import argparse
import csv
import datetime as dt
import gzip
import json
import sqlite3
import sys
from pathlib import Path
from typing import Any

APPLE_EPOCH = 978307200  # 2001-01-01T00:00:00Z


def _fmt_apple_ts(val: Any) -> str:
    if val is None:
        return ""
    try:
        num = float(val)
    except (TypeError, ValueError):
        return ""
    if num == 0:
        return ""
    # iOS 11+ sms.db uses nanoseconds since 2001-01-01
    if abs(num) > 1e12:
        num /= 1e9
    ts = APPLE_EPOCH + num
    return dt.datetime.fromtimestamp(ts, tz=dt.timezone.utc).strftime("%Y-%m-%d %H:%M:%S UTC")


def export_contacts(db_path: Path, out_dir: Path) -> int:
    if not db_path.exists():
        return 0
    out_dir.mkdir(parents=True, exist_ok=True)
    con = sqlite3.connect(str(db_path))
    con.row_factory = sqlite3.Row

    multis: dict[int, dict[str, list[str]]] = {}
    for row in con.execute("SELECT record_id, property, value FROM ABMultiValue WHERE value IS NOT NULL"):
        rid = int(row["record_id"])
        prop = int(row["property"])
        val = str(row["value"]).strip()
        if not val:
            continue
        bucket = multis.setdefault(rid, {"phones": [], "emails": []})
        if prop == 3:
            bucket["phones"].append(val)
        elif prop == 4:
            bucket["emails"].append(val)

    rows = con.execute(
        "SELECT ROWID, First, Middle, Last, Organization, JobTitle, Note FROM ABPerson ORDER BY ROWID"
    ).fetchall()
    con.close()

    vcf_path = out_dir / "contacts.vcf"
    csv_path = out_dir / "contacts.csv"
    with vcf_path.open("w", encoding="utf-8") as fvcf, csv_path.open(
        "w", encoding="utf-8", newline=""
    ) as fcsv:
        writer = csv.writer(fcsv)
        writer.writerow(["First", "Middle", "Last", "Organization", "Phones", "Emails", "Note"])
        for r in rows:
            rid = int(r["ROWID"])
            first = (r["First"] or "").strip()
            middle = (r["Middle"] or "").strip()
            last = (r["Last"] or "").strip()
            org = (r["Organization"] or "").strip()
            title = (r["JobTitle"] or "").strip()
            note = (r["Note"] or "").strip()
            m = multis.get(rid, {"phones": [], "emails": []})
            fn = " ".join(x for x in (first, middle, last) if x) or org or "Unknown"

            fvcf.write("BEGIN:VCARD\nVERSION:3.0\n")
            fvcf.write(f"N:{last};{first};{middle};;\n")
            fvcf.write(f"FN:{fn}\n")
            if org:
                fvcf.write(f"ORG:{org}\n")
            if title:
                fvcf.write(f"TITLE:{title}\n")
            for ph in m["phones"]:
                fvcf.write(f"TEL;TYPE=CELL:{ph}\n")
            for em in m["emails"]:
                fvcf.write(f"EMAIL;TYPE=INTERNET:{em}\n")
            if note:
                fvcf.write(f"NOTE:{note.replace(chr(10), ' ')}\n")
            fvcf.write("END:VCARD\n")

            writer.writerow(
                [first, middle, last, org, "; ".join(m["phones"]), "; ".join(m["emails"]), note]
            )
    return len(rows)


def export_messages(db_path: Path, out_dir: Path) -> int:
    if not db_path.exists():
        return 0
    out_dir.mkdir(parents=True, exist_ok=True)
    con = sqlite3.connect(str(db_path))
    con.row_factory = sqlite3.Row
    rows = con.execute(
        """
        SELECT m.ROWID, m.text, m.is_from_me, m.service, m.date,
               COALESCE(c.chat_identifier, h.id, 'unknown') AS peer
        FROM message m
        LEFT JOIN chat_message_join cmj ON cmj.message_id = m.ROWID
        LEFT JOIN chat c ON c.ROWID = cmj.chat_id
        LEFT JOIN handle h ON h.ROWID = m.handle_id
        ORDER BY m.date ASC
        """
    ).fetchall()
    con.close()

    items: list[dict[str, Any]] = []
    txt_path = out_dir / "messages.txt"
    with txt_path.open("w", encoding="utf-8") as ftxt:
        for r in rows:
            ts = _fmt_apple_ts(r["date"])
            direction = "Me" if r["is_from_me"] else r["peer"]
            body = r["text"] or "<non-text/attachment>"
            items.append(
                {
                    "id": r["ROWID"],
                    "timestamp": ts,
                    "peer": r["peer"],
                    "is_from_me": bool(r["is_from_me"]),
                    "service": r["service"],
                    "text": r["text"],
                }
            )
            ftxt.write(f"[{ts}] ({r['service']}) {direction}: {body}\n")

    (out_dir / "messages.json").write_text(
        json.dumps(items, indent=2, ensure_ascii=False), encoding="utf-8"
    )
    return len(items)


def export_calls(db_path: Path, out_dir: Path) -> int:
    if not db_path.exists():
        return 0
    out_dir.mkdir(parents=True, exist_ok=True)
    con = sqlite3.connect(str(db_path))
    con.row_factory = sqlite3.Row
    cols = {r[1] for r in con.execute("PRAGMA table_info(ZCALLRECORD)")}
    addr_expr = "ZADDRESS" if "ZADDRESS" in cols else "''"
    dur_expr = "ZDURATION" if "ZDURATION" in cols else "0"
    date_expr = "ZDATE" if "ZDATE" in cols else "0"
    ans_expr = "ZANSWERED" if "ZANSWERED" in cols else "0"
    orig_expr = "ZORIGINATED" if "ZORIGINATED" in cols else "0"

    rows = con.execute(
        f"""
        SELECT Z_PK, {addr_expr} AS addr, {date_expr} AS dt,
               {dur_expr} AS dur, {ans_expr} AS ans, {orig_expr} AS orig
        FROM ZCALLRECORD
        ORDER BY dt DESC
        """
    ).fetchall()
    con.close()

    items: list[dict[str, Any]] = []
    csv_path = out_dir / "calls.csv"
    with csv_path.open("w", encoding="utf-8", newline="") as fcsv:
        writer = csv.writer(fcsv)
        writer.writerow(["ID", "Timestamp", "Address", "Direction", "Answered", "DurationSec"])
        for r in rows:
            ts = _fmt_apple_ts(r["dt"])
            direction = "Outgoing" if r["orig"] else "Incoming"
            ans = bool(r["ans"])
            dur = float(r["dur"] or 0)
            addr = str(r["addr"] or "")
            items.append(
                {
                    "id": r["Z_PK"],
                    "timestamp": ts,
                    "address": addr,
                    "direction": direction,
                    "answered": ans,
                    "duration_sec": dur,
                }
            )
            writer.writerow([r["Z_PK"], ts, addr, direction, ans, dur])

    (out_dir / "calls.json").write_text(
        json.dumps(items, indent=2, ensure_ascii=False), encoding="utf-8"
    )
    return len(items)


def _read_pb_varint(buf: bytes, pos: int) -> tuple[int, int]:
    val = 0
    shift = 0
    while pos < len(buf):
        b = buf[pos]
        pos += 1
        val |= (b & 0x7F) << shift
        if not (b & 0x80):
            return val, pos
        shift += 7
    raise ValueError("Truncated protobuf varint")


def _pb_iter_fields(buf: bytes):
    pos = 0
    while pos < len(buf):
        tag, pos = _read_pb_varint(buf, pos)
        field_num = tag >> 3
        wire_type = tag & 0x07
        if wire_type == 0:
            val, pos = _read_pb_varint(buf, pos)
            yield field_num, wire_type, val
        elif wire_type == 1:
            yield field_num, wire_type, buf[pos : pos + 8]
            pos += 8
        elif wire_type == 2:
            length, pos = _read_pb_varint(buf, pos)
            yield field_num, wire_type, buf[pos : pos + length]
            pos += length
        elif wire_type == 5:
            yield field_num, wire_type, buf[pos : pos + 4]
            pos += 4
        else:
            break


def _decode_apple_note_zdata(zdata: bytes | None) -> str:
    if not zdata:
        return ""
    try:
        raw = gzip.decompress(zdata)
        for fn1, wt1, v1 in _pb_iter_fields(raw):
            if fn1 == 2 and wt1 == 2:
                for fn2, wt2, v2 in _pb_iter_fields(v1):
                    if fn2 == 3 and wt2 == 2:
                        for fn3, wt3, v3 in _pb_iter_fields(v2):
                            if fn3 == 2 and wt3 == 2:
                                return v3.decode("utf-8", errors="replace").strip()
    except Exception:
        pass
    return ""


def export_notes(db_path: Path, out_dir: Path) -> int:
    if not db_path.exists():
        return 0
    out_dir.mkdir(parents=True, exist_ok=True)
    con = sqlite3.connect(str(db_path))
    con.row_factory = sqlite3.Row
    cols = {r[1] for r in con.execute("PRAGMA table_info(ZICCLOUDSYNCINGOBJECT)")}
    snip_expr = "o.ZSNIPPET" if "ZSNIPPET" in cols else "''"
    mod_expr = "o.ZMODIFICATIONDATE1" if "ZMODIFICATIONDATE1" in cols else "0"
    has_notedata = bool(
        con.execute(
            "SELECT name FROM sqlite_master WHERE type='table' AND name='ZICNOTEDATA'"
        ).fetchone()
    )
    if has_notedata:
        rows = con.execute(
            f"""
            SELECT o.Z_PK, o.ZTITLE1 AS title, {snip_expr} AS snippet, {mod_expr} AS mod_dt, nd.ZDATA AS zdata
            FROM ZICCLOUDSYNCINGOBJECT o
            LEFT JOIN ZICNOTEDATA nd ON nd.ZNOTE = o.Z_PK
            WHERE o.ZTITLE1 IS NOT NULL
            ORDER BY mod_dt DESC
            """
        ).fetchall()
    else:
        rows = con.execute(
            f"""
            SELECT o.Z_PK, o.ZTITLE1 AS title, {snip_expr} AS snippet, {mod_expr} AS mod_dt, NULL AS zdata
            FROM ZICCLOUDSYNCINGOBJECT o
            WHERE o.ZTITLE1 IS NOT NULL
            ORDER BY mod_dt DESC
            """
        ).fetchall()
    con.close()

    items: list[dict[str, Any]] = []
    txt_path = out_dir / "notes.txt"
    with txt_path.open("w", encoding="utf-8") as ftxt:
        for r in rows:
            ts = _fmt_apple_ts(r["mod_dt"])
            title = str(r["title"] or "")
            snippet = str(r["snippet"] or "")
            body = _decode_apple_note_zdata(r["zdata"]) or snippet
            items.append(
                {"id": r["Z_PK"], "modified": ts, "title": title, "body": body, "snippet": snippet}
            )
            ftxt.write(f"=== {title} ({ts}) ===\n{body}\n\n")

    (out_dir / "notes.json").write_text(
        json.dumps(items, indent=2, ensure_ascii=False), encoding="utf-8"
    )
    return len(items)


def main() -> int:
    p = argparse.ArgumentParser(
        description="LiTunes extracted backup SQLite -> VCF/CSV/JSON/TXT exporter (offline).",
        formatter_class=argparse.RawDescriptionHelpFormatter,
        epilog=(
            "Examples:\n"
            "  litunes_backup_export.py all ./backup_extracted ./exported\n"
            "  litunes_backup_export.py contacts ./backup_extracted ./exported\n"
            "  litunes_backup_export.py messages ./backup_extracted ./exported"
        ),
    )
    p.add_argument(
        "category",
        choices=["all", "contacts", "messages", "calls", "notes"],
        help="Category to export",
    )
    p.add_argument("extracted_dir", help="Directory created by `litunes_backup.py extract`")
    p.add_argument("output_dir", help="Destination directory for exported readable files")
    args = p.parse_args()

    ext_dir = Path(args.extracted_dir).expanduser().resolve()
    out_dir = Path(args.output_dir).expanduser().resolve()

    if args.category in ("all", "contacts"):
        n = export_contacts(ext_dir / "contacts" / "AddressBook.sqlitedb", out_dir / "contacts")
        print(f"  [contacts] exported {n} contacts -> {out_dir / 'contacts'}")
    if args.category in ("all", "messages"):
        n = export_messages(ext_dir / "messages" / "sms.db", out_dir / "messages")
        print(f"  [messages] exported {n} messages -> {out_dir / 'messages'}")
    if args.category in ("all", "calls"):
        n = export_calls(ext_dir / "calls" / "CallHistory.storedata", out_dir / "calls")
        print(f"  [calls] exported {n} call records -> {out_dir / 'calls'}")
    if args.category in ("all", "notes"):
        n = export_notes(ext_dir / "notes" / "NoteStore.sqlite", out_dir / "notes")
        print(f"  [notes] exported {n} notes -> {out_dir / 'notes'}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
