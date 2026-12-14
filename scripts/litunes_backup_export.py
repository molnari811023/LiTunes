#!/usr/bin/env python3
"""
LiTunes - Backup SQLite Database Exporter (`VCF` / `CSV` / `JSON` / `TXT` / `ICS`).

Converts the decrypted SQLite databases produced by `litunes_backup.py extract`
into portable, human-readable formats completely offline:
  - contacts        : `AddressBook.sqlitedb`    -> `contacts.vcf` (vCard 3.0) + `contacts.csv`
  - messages        : `sms.db`                  -> `messages.json` + `messages.txt`
  - calls           : `CallHistory.storedata`   -> `calls.csv` + `calls.json`
  - notes           : `NoteStore.sqlite`        -> `notes.json` + `notes.txt`
  - voicememos      : `CloudRecordings.db`      -> `recordings.csv/json/html`
  - whatsapp        : `ChatStorage.sqlite`      -> `messages.csv/json`, `chats.csv`, `media.csv`
  - safari          : `Bookmarks.db`            -> `bookmarks.html/csv`, `reading_list.csv/html`
  - safari-history  : `History.db`              -> `history.csv` + `history.html`
  - safari-tabs     : `SafariTabs.db`           -> `tabs.json` + `tabs.html`
  - calendar        : `Calendar.sqlitedb`       -> `calendar.ics` + `events.csv` + `events.json`
  - health          : `healthdb_secure.sqlite`  -> `health.csv`, `workouts.csv`, `export.xml`
  - journal         : `moments.sqlite`          -> `journal.md` + `journal.json`
  - books-annotations: `AEAnnotation_*.sqlite`  -> `highlights.csv/md`, `annotations.json`, `library.csv`

Requirements:
  - Standard Python 3 (`sqlite3`, `csv`, `json`, `plistlib`) - no device connection needed.

Examples:
  ./litunes_backup_export.py all ./backup_extracted ./exported_readable
  ./litunes_backup_export.py contacts ./backup_extracted ./exported_contacts
  ./litunes_backup_export.py safari ./backup_extracted ./exported --json
"""

from __future__ import annotations

import argparse
import base64
import csv
import datetime as dt
import gzip
import hashlib
import html
import io
import json
import plistlib
import re
import shutil
import sqlite3
import sys
from pathlib import Path
from typing import Any
from xml.sax.saxutils import escape as xml_escape

APPLE_EPOCH = 978307200  # 2001-01-01T00:00:00Z
READING_LIST_SPECIAL_ID = 3
READING_LIST_TITLE = "com.apple.ReadingList"

# HealthKit type codes verified against a real iOS 27 backup. Unknown codes are
# exported with a generic name instead of a guessed identifier.
HEALTH_QUANTITY_TYPES: dict[int, tuple[str, str]] = {
    7: ("HKQuantityTypeIdentifierStepCount", "count"),
    8: ("HKQuantityTypeIdentifierDistanceWalkingRunning", "m"),
    9: ("HKQuantityTypeIdentifierBasalEnergyBurned", "kcal"),
    10: ("HKQuantityTypeIdentifierActiveEnergyBurned", "kcal"),
    12: ("HKQuantityTypeIdentifierFlightsClimbed", "count"),
}

EXPORT_CATEGORIES = (
    "all",
    "contacts",
    "messages",
    "calls",
    "notes",
    "voicememos",
    "whatsapp",
    "safari",
    "safari-history",
    "safari-tabs",
    "calendar",
    "health",
    "journal",
    "books-annotations",
    "preview-documents",
)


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


def _fmt_apple_iso(val: Any) -> str:
    text = _fmt_apple_ts(val)
    return text.replace(" UTC", "+00:00").replace(" ", "T") if text else ""


def _apple_datetime(val: Any) -> dt.datetime | None:
    if val is None:
        return None
    try:
        num = float(val)
    except (TypeError, ValueError):
        return None
    if num == 0:
        return None
    if abs(num) > 1e12:
        num /= 1e9
    return dt.datetime.fromtimestamp(APPLE_EPOCH + num, tz=dt.timezone.utc)


def _decode_attributed_body(blob: Any) -> str | None:
    """Best-effort text extraction from an iOS `attributedBody` typedstream blob.

    Modern iOS often leaves `message.text` NULL and stores the body in
    `attributedBody` (an NSMutableAttributedString archive). The UTF-8 string
    follows the first `NSString` class marker, a 5-byte preamble and a
    variable-length size (1 byte, or `0x81`/`0x82`/`0x83` + 2/3/4 bytes).
    """
    if not isinstance(blob, (bytes, bytearray)):
        return None
    data = bytes(blob)
    marker = b"NSString"
    idx = data.find(marker)
    if idx < 0:
        return None
    pos = idx + len(marker) + 5
    if pos >= len(data):
        return None
    first = data[pos]
    pos += 1
    if first < 0x80:
        length = first
    elif first == 0x81:
        length = int.from_bytes(data[pos : pos + 2], "little")
        pos += 2
    elif first == 0x82:
        length = int.from_bytes(data[pos : pos + 3], "little")
        pos += 3
    elif first == 0x83:
        length = int.from_bytes(data[pos : pos + 4], "little")
        pos += 4
    else:
        return None
    if length <= 0 or pos + length > len(data):
        return None
    text = data[pos : pos + length].decode("utf-8", errors="replace").strip("\x00")
    return text or None


def _write_text(path: Path, text: str, fmt: str | None = None, rows: int | None = None) -> dict[str, Any]:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")
    return {
        "path": str(path),
        "format": fmt or path.suffix.lstrip("."),
        "rows": rows,
        "bytes": path.stat().st_size,
    }


def _write_csv(path: Path, header: list[str], rows: list[list[Any]]) -> dict[str, Any]:
    buf = io.StringIO()
    writer = csv.writer(buf)
    writer.writerow(header)
    for row in rows:
        writer.writerow(row)
    return _write_text(path, buf.getvalue(), fmt="csv", rows=len(rows))


def _write_json(path: Path, data: Any, rows: int | None = None) -> dict[str, Any]:
    return _write_text(
        path, json.dumps(data, indent=2, ensure_ascii=False), fmt="json", rows=rows
    )


def _write_binary(path: Path, data: bytes) -> dict[str, Any]:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)
    return {
        "path": str(path),
        "format": path.suffix.lstrip("."),
        "rows": None,
        "bytes": len(data),
        "sha256": hashlib.sha256(data).hexdigest(),
    }


def _image_extension(data: bytes) -> tuple[str, str]:
    """Return `(extension, mime_type)` for the common iOS image formats."""
    if data.startswith(b"\xff\xd8\xff"):
        return ".jpg", "image/jpeg"
    if data.startswith(b"\x89PNG\r\n\x1a\n"):
        return ".png", "image/png"
    if len(data) >= 12 and data[4:8] == b"ftyp":
        brand = data[8:12]
        if brand in (b"heic", b"heix", b"hevc", b"hevx", b"mif1", b"msf1", b"heim", b"heis"):
            return ".heic", "image/heic"
        if brand in (b"avif", b"avis"):
            return ".avif", "image/avif"
    if data.startswith(b"GIF8"):
        return ".gif", "image/gif"
    if data.startswith(b"BM"):
        return ".bmp", "image/bmp"
    return ".img", "application/octet-stream"


def _is_jpeg(data: bytes) -> bool:
    return data.startswith(b"\xff\xd8\xff")


def _vcard_fold(line: str, first: int = 75, rest: int = 74) -> str:
    """Fold a long vCard line (RFC 2426) so photo payloads stay importable."""
    if len(line) <= first:
        return line
    chunks = [line[:first]]
    remaining = line[first:]
    while remaining:
        chunks.append(" " + remaining[:rest])
        remaining = remaining[rest:]
    return "\n".join(chunks)


def _safe_filename(name: str, fallback: str = "attachment") -> str:
    cleaned = re.sub(r"[^A-Za-z0-9._-]+", "_", Path(name).name).strip("._")
    return cleaned or fallback


def _resolve_attachment_path(raw: str, base: Path) -> Path | None:
    """Resolve an `attachment.filename` (e.g. `~/Library/SMS/Attachments/..`).

    The extractor stores the SMS tree under `<extracted>/messages/`, preserving
    the path after `Library/SMS/`, so we strip everything up to that marker.
    """
    if not raw:
        return None
    normalized = raw.replace("\\", "/").strip()
    candidates: list[Path] = []
    marker = "Library/SMS/"
    idx = normalized.find(marker)
    if idx >= 0:
        candidates.append(base / normalized[idx + len(marker) :])
    basename = Path(normalized).name
    if basename:
        candidates.append(base / "Attachments" / basename)
        candidates.append(base / basename)
    if not normalized.startswith(("/", "~")):
        candidates.append(base / normalized)
    for candidate in candidates:
        if candidate.is_file():
            return candidate
    return None


def _table_columns(con: sqlite3.Connection, table: str) -> set[str]:
    return {row[1] for row in con.execute(f"PRAGMA table_info({table})")}


def _has_table(con: sqlite3.Connection, table: str) -> bool:
    return (
        con.execute(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?", (table,)
        ).fetchone()
        is not None
    )


def _decode_cell(value: Any) -> Any:
    """Make a SQLite cell JSON/CSV friendly.

    Core Data stores some attributes as binary plists (workflow actions, map
    payloads). Those are decoded to Python objects; other blobs stay readable
    as UTF-8 text or fall back to hex so no data is silently lost.
    """
    if isinstance(value, (bytes, bytearray, memoryview)):
        raw = bytes(value)
        if raw.startswith(b"bplist00"):
            try:
                return plistlib.loads(raw)
            except Exception:
                pass
        try:
            return raw.decode("utf-8")
        except UnicodeDecodeError:
            return raw.hex()
    return value


def _row_dict(row: sqlite3.Row) -> dict[str, Any]:
    return {key: _decode_cell(row[key]) for key in row.keys()}


def _pick(record: dict[str, Any], *names: str, default: Any = "") -> Any:
    for name in names:
        if name in record and record[name] is not None:
            return record[name]
    return default


def _table_records(con: sqlite3.Connection, table: str) -> list[dict[str, Any]]:
    if not _has_table(con, table):
        return []
    # Core Data gives every entity a monotonically increasing primary key;
    # ordering by it keeps exports stable and roughly chronological.
    order = " ORDER BY Z_PK" if "Z_PK" in _table_columns(con, table) else ""
    return [_row_dict(row) for row in con.execute(f"SELECT * FROM {table}{order}")]


def _records_csv(path: Path, records: list[dict[str, Any]], header: list[str]) -> dict[str, Any]:
    rows: list[list[Any]] = []
    for record in records:
        row: list[Any] = []
        for key in header:
            value = record.get(key)
            if isinstance(value, (dict, list)):
                value = json.dumps(value, ensure_ascii=False)
            row.append(value)
        rows.append(row)
    return _write_csv(path, header, rows)


def _find_workflow_actions(value: Any) -> list[Any] | None:
    """Find a `WFWorkflowActions` list inside decoded Core Data blobs."""
    if isinstance(value, dict):
        actions = value.get("WFWorkflowActions")
        if isinstance(actions, list):
            return actions
        for child in value.values():
            found = _find_workflow_actions(child)
            if found is not None:
                return found
    elif isinstance(value, list):
        for child in value:
            found = _find_workflow_actions(child)
            if found is not None:
                return found
    return None


def _workflow_action_ids(value: Any) -> list[str]:
    """Collect `WFWorkflowActionIdentifier` values from decoded plist data."""
    ids: list[str] = []
    if isinstance(value, dict):
        ident = value.get("WFWorkflowActionIdentifier")
        if isinstance(ident, str):
            ids.append(ident)
        for key, child in value.items():
            if key != "WFWorkflowActionIdentifier":
                ids.extend(_workflow_action_ids(child))
    elif isinstance(value, list):
        for child in value:
            ids.extend(_workflow_action_ids(child))
    return ids


def export_contacts(db_path: Path, out_dir: Path) -> tuple[int, list[str], list[dict[str, Any]]]:
    if not db_path.exists():
        return 0, [f"missing: {db_path}"], []
    out_dir.mkdir(parents=True, exist_ok=True)
    con = sqlite3.connect(f"file:{db_path}?mode=ro", uri=True)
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

    # Contact photos live in a sibling SQLite database: ABFullSizeImage holds
    # the original (often HEIC) image, ABThumbnailImage the JPEG previews.
    images_db = db_path.parent / "AddressBookImages.sqlitedb"
    full_images: dict[int, bytes] = {}
    thumbnails: dict[int, list[tuple[int, bytes]]] = {}
    warnings: list[str] = []
    if images_db.exists():
        icon = sqlite3.connect(f"file:{images_db}?mode=ro", uri=True)
        icon.row_factory = sqlite3.Row
        if _has_table(icon, "ABFullSizeImage"):
            for row in icon.execute(
                "SELECT record_id, data FROM ABFullSizeImage WHERE data IS NOT NULL"
            ):
                full_images[int(row["record_id"])] = bytes(row["data"])
        if _has_table(icon, "ABThumbnailImage"):
            for row in icon.execute(
                "SELECT record_id, format, data FROM ABThumbnailImage WHERE data IS NOT NULL"
            ):
                thumbnails.setdefault(int(row["record_id"]), []).append(
                    (int(row["format"]), bytes(row["data"]))
                )
        icon.close()
    elif rows:
        warnings.append(
            "AddressBookImages.sqlitedb not extracted; contact photos are missing"
        )

    vcf_lines: list[str] = []
    csv_rows: list[list[Any]] = []
    photo_files: list[dict[str, Any]] = []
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

        photo_rel = ""
        photo_data = full_images.get(rid)
        thumbs = thumbnails.get(rid, [])
        if not photo_data and thumbs:
            photo_data = max(thumbs, key=lambda item: len(item[1]))[1]
        if photo_data:
            ext, _mime = _image_extension(photo_data)
            photo_path = out_dir / "photos" / f"{rid}{ext}"
            photo_files.append(_write_binary(photo_path, photo_data))
            photo_rel = photo_path.relative_to(out_dir).as_posix()

        # vCard 3.0 has no reliable HEIC support, so embed a JPEG preview when
        # one exists and always point at the exported original file.
        embed = next((data for _fmt, data in thumbs if _is_jpeg(data)), None)
        if embed is None and photo_data and (
            _is_jpeg(photo_data) or photo_data.startswith(b"\x89PNG")
        ):
            embed = photo_data

        vcf_lines.append("BEGIN:VCARD\nVERSION:3.0\n")
        vcf_lines.append(f"N:{last};{first};{middle};;\n")
        vcf_lines.append(f"FN:{fn}\n")
        if org:
            vcf_lines.append(f"ORG:{org}\n")
        if title:
            vcf_lines.append(f"TITLE:{title}\n")
        for ph in m["phones"]:
            vcf_lines.append(f"TEL;TYPE=CELL:{ph}\n")
        for em in m["emails"]:
            vcf_lines.append(f"EMAIL;TYPE=INTERNET:{em}\n")
        if note:
            vcf_lines.append(f"NOTE:{note.replace(chr(10), ' ')}\n")
        if photo_rel:
            vcf_lines.append(f"X-LITUNES-PHOTO:{photo_rel}\n")
        if embed:
            encoded = base64.b64encode(embed).decode("ascii")
            vcf_lines.append(
                _vcard_fold(f"PHOTO;ENCODING=b;TYPE=JPEG:{encoded}") + "\n"
            )
        vcf_lines.append("END:VCARD\n")

        csv_rows.append(
            [
                first,
                middle,
                last,
                org,
                "; ".join(m["phones"]),
                "; ".join(m["emails"]),
                note,
                photo_rel,
            ]
        )

    files = [
        _write_text(out_dir / "contacts.vcf", "".join(vcf_lines), fmt="vcf", rows=len(rows)),
        _write_csv(
            out_dir / "contacts.csv",
            ["First", "Middle", "Last", "Organization", "Phones", "Emails", "Note", "Photo"],
            csv_rows,
        ),
        *photo_files,
    ]
    return len(rows), warnings, files


def export_messages(db_path: Path, out_dir: Path) -> tuple[int, list[str], list[dict[str, Any]]]:
    if not db_path.exists():
        return 0, [f"missing: {db_path}"], []
    out_dir.mkdir(parents=True, exist_ok=True)
    con = sqlite3.connect(f"file:{db_path}?mode=ro", uri=True)
    con.row_factory = sqlite3.Row
    msg_cols = _table_columns(con, "message")
    chat_cols = _table_columns(con, "chat")

    def msg_col(name: str, alias: str) -> str:
        return f"{f'm.{name}' if name in msg_cols else 'NULL'} AS {alias}"

    display_expr = "NULLIF(c.display_name, '')" if "display_name" in chat_cols else "NULL"
    rows = con.execute(
        f"""
        SELECT m.ROWID AS ROWID,
               {msg_col('text', 'text')},
               {msg_col('attributedBody', 'attributed_body')},
               {msg_col('is_from_me', 'is_from_me')},
               {msg_col('service', 'service')},
               {msg_col('date', 'date')},
               {msg_col('is_read', 'is_read')},
               {msg_col('date_read', 'date_read')},
               {msg_col('subject', 'subject')},
               {msg_col('guid', 'guid')},
               COALESCE({display_expr}, c.chat_identifier, h.id, 'unknown') AS peer
        FROM message m
        LEFT JOIN chat_message_join cmj ON cmj.message_id = m.ROWID
        LEFT JOIN chat c ON c.ROWID = cmj.chat_id
        LEFT JOIN handle h ON h.ROWID = m.handle_id
        GROUP BY m.ROWID
        ORDER BY m.date ASC
        """
    ).fetchall()

    attachments_by_message: dict[int, list[dict[str, Any]]] = {}
    if _has_table(con, "attachment") and _has_table(con, "message_attachment_join"):
        att_cols = _table_columns(con, "attachment")

        def att_col(name: str) -> str:
            return f"a.{name}" if name in att_cols else f"NULL AS {name}"

        for row in con.execute(
            f"""
            SELECT maj.message_id,
                   a.ROWID AS attachment_id,
                   {att_col('filename')},
                   {att_col('transfer_name')},
                   {att_col('mime_type')},
                   {att_col('uti')},
                   {att_col('total_bytes')},
                   {att_col('is_outgoing')},
                   {att_col('transfer_state')}
            FROM message_attachment_join maj
            JOIN attachment a ON a.ROWID = maj.attachment_id
            ORDER BY maj.message_id, a.ROWID
            """
        ):
            raw_filename = str(row["filename"] or "")
            name = (
                str(row["transfer_name"] or "")
                or Path(raw_filename).name
                or f"attachment-{row['attachment_id']}"
            )
            attachments_by_message.setdefault(int(row["message_id"]), []).append(
                {
                    "id": row["attachment_id"],
                    "filename": raw_filename,
                    "name": name,
                    "mime_type": row["mime_type"] or "",
                    "uti": row["uti"] or "",
                    "size": row["total_bytes"] or None,
                    "is_outgoing": bool(row["is_outgoing"]),
                    "transfer_state": row["transfer_state"],
                }
            )
    con.close()

    items: list[dict[str, Any]] = []
    txt_lines: list[str] = []
    attachment_files: list[dict[str, Any]] = []
    attachment_csv: list[list[Any]] = []
    message_csv: list[list[Any]] = []
    missing_attachments = 0
    for r in rows:
        ts = _fmt_apple_ts(r["date"])
        date_read = _fmt_apple_ts(r["date_read"])
        is_read = None if r["is_read"] is None else bool(r["is_read"])
        text = r["text"]
        text_source = "text"
        if text is None:
            text = _decode_attributed_body(r["attributed_body"])
            if text is not None:
                text_source = "attributedBody"
        direction = "Me" if r["is_from_me"] else r["peer"]
        attachments: list[dict[str, Any]] = []
        for index, attachment in enumerate(
            attachments_by_message.get(int(r["ROWID"]), []), start=1
        ):
            entry = dict(attachment)
            source = _resolve_attachment_path(attachment["filename"], db_path.parent)
            entry["exported_path"] = ""
            entry["missing"] = source is None
            if source is not None:
                data = source.read_bytes()
                name = f"{r['ROWID']}-{index}-{_safe_filename(attachment['name'])}"
                dest = out_dir / "attachments" / name
                attachment_files.append(_write_binary(dest, data))
                entry["exported_path"] = dest.relative_to(out_dir).as_posix()
                if not entry["size"]:
                    entry["size"] = len(data)
            else:
                missing_attachments += 1
            attachments.append(entry)
            attachment_csv.append(
                [
                    r["ROWID"],
                    ts,
                    direction,
                    entry["name"],
                    entry["mime_type"] or entry["uti"],
                    entry["size"],
                    entry["exported_path"],
                    entry["missing"],
                ]
            )

        attachment_note = " ".join(
            f"[melléklet: {a['name']}{' (hiányzik)' if a['missing'] else ''}]"
            for a in attachments
        )
        if text:
            body = str(text)
            if attachment_note:
                body = f"{body}  {attachment_note}"
        elif attachments:
            body = attachment_note
        else:
            body = "<non-text/attachment>"

        unread_marker = " [unread]" if r["is_from_me"] == 0 and is_read is False else ""

        items.append(
            {
                "id": r["ROWID"],
                "timestamp": ts,
                "peer": r["peer"],
                "is_from_me": bool(r["is_from_me"]),
                "service": r["service"],
                "text": text,
                "text_source": text_source,
                "subject": r["subject"],
                "guid": r["guid"],
                "is_read": is_read,
                "date_read": date_read,
                "attachments": attachments,
            }
        )
        message_csv.append(
            [
                r["ROWID"],
                ts,
                direction,
                r["service"],
                is_read,
                date_read,
                body,
                len(attachments),
            ]
        )
        txt_lines.append(f"[{ts}] ({r['service']}) {direction}: {body}{unread_marker}\n")

    files = [
        _write_json(out_dir / "messages.json", items, rows=len(items)),
        _write_text(out_dir / "messages.txt", "".join(txt_lines), fmt="txt", rows=len(items)),
        _write_csv(
            out_dir / "messages.csv",
            [
                "id",
                "timestamp",
                "direction",
                "service",
                "is_read",
                "date_read",
                "text",
                "attachments",
            ],
            message_csv,
        ),
    ]
    warnings: list[str] = []
    if attachment_csv:
        files.append(
            _write_csv(
                out_dir / "attachments.csv",
                [
                    "message_id",
                    "timestamp",
                    "peer",
                    "name",
                    "mime_type",
                    "size",
                    "exported_path",
                    "missing",
                ],
                attachment_csv,
            )
        )
    if missing_attachments:
        warnings.append(
            f"{missing_attachments} attachment file(s) were not found in the extracted SMS tree"
        )
    files.extend(attachment_files)
    return len(items), warnings, files


def export_calls(db_path: Path, out_dir: Path) -> tuple[int, list[str], list[dict[str, Any]]]:
    if not db_path.exists():
        return 0, [f"missing: {db_path}"], []
    out_dir.mkdir(parents=True, exist_ok=True)
    con = sqlite3.connect(f"file:{db_path}?mode=ro", uri=True)
    con.row_factory = sqlite3.Row
    cols = _table_columns(con, "ZCALLRECORD")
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
    csv_rows: list[list[Any]] = []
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
        csv_rows.append([r["Z_PK"], ts, addr, direction, ans, dur])

    files = [
        _write_csv(
            out_dir / "calls.csv",
            ["ID", "Timestamp", "Address", "Direction", "Answered", "DurationSec"],
            csv_rows,
        ),
        _write_json(out_dir / "calls.json", items, rows=len(items)),
    ]
    return len(items), [], files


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


def _collect_note_attachments(
    con: sqlite3.Connection, db_path: Path, out_dir: Path
) -> tuple[dict[int, list[dict[str, Any]]], list[dict[str, Any]]]:
    """Copy NoteStore media (images/audio) next to the exported notes.

    Attachment rows point at a media object via `ZMEDIA`; that object's
    `ZIDENTIFIER` is the directory name under `Accounts/<account>/Media/`.
    The extractor preserves those paths, so the media can be resolved offline.
    """
    cols = _table_columns(con, "ZICCLOUDSYNCINGOBJECT")
    if not {"ZNOTE", "ZTYPEUTI", "ZMEDIA", "ZIDENTIFIER"} <= cols:
        return {}, []
    rows = con.execute(
        """
        SELECT Z_PK, ZNOTE, ZIDENTIFIER, ZTYPEUTI, ZMEDIA
        FROM ZICCLOUDSYNCINGOBJECT
        WHERE ZNOTE IS NOT NULL AND ZTYPEUTI IS NOT NULL AND ZMEDIA IS NOT NULL
        ORDER BY ZNOTE, Z_PK
        """
    ).fetchall()
    media_ids: dict[int, str] = {}
    by_note: dict[int, list[dict[str, Any]]] = {}
    files: list[dict[str, Any]] = []
    seen: set[tuple[int, str]] = set()
    accounts_dir = db_path.parent / "Accounts"
    for row in rows:
        note_id = int(row["ZNOTE"])
        media_pk = int(row["ZMEDIA"])
        if media_pk not in media_ids:
            media = con.execute(
                "SELECT ZIDENTIFIER FROM ZICCLOUDSYNCINGOBJECT WHERE Z_PK = ?",
                (media_pk,),
            ).fetchone()
            media_ids[media_pk] = str(media["ZIDENTIFIER"] or "") if media else ""
        media_id = media_ids[media_pk]
        if not media_id or (note_id, media_id) in seen:
            continue
        seen.add((note_id, media_id))
        candidates = (
            [p for p in accounts_dir.glob(f"*/Media/{media_id}/**/*") if p.is_file()]
            if accounts_dir.is_dir()
            else []
        )
        for src in candidates:
            name = _safe_filename(src.name, fallback=f"attachment-{row['Z_PK']}")
            idx = len(by_note.get(note_id, [])) + 1
            dest = out_dir / "attachments" / f"{note_id}-{idx}-{name}"
            dest.parent.mkdir(parents=True, exist_ok=True)
            meta = _write_binary(dest, src.read_bytes())
            by_note.setdefault(note_id, []).append(
                {
                    "identifier": str(row["ZIDENTIFIER"] or ""),
                    "uti": str(row["ZTYPEUTI"] or ""),
                    "media_identifier": media_id,
                    "filename": src.name,
                    "path": str(dest),
                    "relative_path": str(dest.relative_to(out_dir)),
                    "bytes": meta["bytes"],
                }
            )
            files.append(meta)
    return by_note, files


def export_notes(db_path: Path, out_dir: Path) -> tuple[int, list[str], list[dict[str, Any]]]:
    if not db_path.exists():
        return 0, [f"missing: {db_path}"], []
    out_dir.mkdir(parents=True, exist_ok=True)
    con = sqlite3.connect(f"file:{db_path}?mode=ro", uri=True)
    con.row_factory = sqlite3.Row
    cols = _table_columns(con, "ZICCLOUDSYNCINGOBJECT")
    snip_expr = "o.ZSNIPPET" if "ZSNIPPET" in cols else "''"
    mod_expr = "o.ZMODIFICATIONDATE1" if "ZMODIFICATIONDATE1" in cols else "0"
    has_notedata = _has_table(con, "ZICNOTEDATA")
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
    attachments_by_note, attachment_files = _collect_note_attachments(
        con, db_path, out_dir
    )
    con.close()

    items: list[dict[str, Any]] = []
    txt_lines: list[str] = []
    for r in rows:
        ts = _fmt_apple_ts(r["mod_dt"])
        title = str(r["title"] or "")
        snippet = str(r["snippet"] or "")
        body = _decode_apple_note_zdata(r["zdata"]) or snippet
        items.append(
            {
                "id": r["Z_PK"],
                "modified": ts,
                "title": title,
                "body": body,
                "snippet": snippet,
                "attachments": attachments_by_note.get(int(r["Z_PK"]), []),
            }
        )
        txt_lines.append(f"=== {title} ({ts}) ===\n{body}\n\n")

    files = [
        _write_json(out_dir / "notes.json", items, rows=len(items)),
        _write_text(out_dir / "notes.txt", "".join(txt_lines), fmt="txt", rows=len(items)),
        *attachment_files,
    ]
    return len(items), [], files


def export_voicememos(db_path: Path, out_dir: Path) -> tuple[int, list[str], list[dict[str, Any]]]:
    if not db_path.exists():
        return 0, [f"missing: {db_path}"], []
    out_dir.mkdir(parents=True, exist_ok=True)
    con = sqlite3.connect(f"file:{db_path}?mode=ro", uri=True)
    con.row_factory = sqlite3.Row
    if not _has_table(con, "ZCLOUDRECORDING"):
        con.close()
        return 0, ["CloudRecordings.db has no ZCLOUDRECORDING table"], []
    cols = _table_columns(con, "ZCLOUDRECORDING")

    def pick(*names: str) -> str:
        for name in names:
            if name in cols:
                return name
        return "NULL"

    title_expr = pick("ZENCRYPTEDTITLE", "ZCUSTOMLABELFORSORTING", "ZCUSTOMLABEL")
    trashed_expr = pick("ZEVICTIONDATE")
    rows = con.execute(
        f"""
        SELECT Z_PK, ZPATH, ZDATE, ZDURATION, {title_expr} AS title, {trashed_expr} AS trashed
        FROM ZCLOUDRECORDING
        ORDER BY ZDATE DESC
        """
    ).fetchall()
    con.close()

    items: list[dict[str, Any]] = []
    csv_rows: list[list[Any]] = []
    html_rows: list[str] = []
    audio_dir = db_path.parent
    for r in rows:
        filename = str(r["ZPATH"] or "")
        title = str(r["title"] or "").strip() or Path(filename).stem or "(untitled)"
        recorded = _fmt_apple_ts(r["ZDATE"])
        duration = float(r["ZDURATION"] or 0)
        trashed = r["trashed"] is not None
        present = bool(filename) and (audio_dir / filename).is_file()
        items.append(
            {
                "id": r["Z_PK"],
                "filename": filename,
                "recorded_at": recorded,
                "duration_sec": duration,
                "title": title,
                "trashed": trashed,
                "file_present": present,
            }
        )
        csv_rows.append([r["Z_PK"], filename, recorded, f"{duration:.2f}", title, trashed])
        html_rows.append(
            f"<li><strong>{html.escape(title)}</strong> - {html.escape(recorded)} "
            f"({duration:.1f}s) <code>{html.escape(filename)}</code></li>"
        )

    files = [
        _write_csv(
            out_dir / "recordings.csv",
            ["id", "filename", "recorded_at", "duration_sec", "title", "trashed"],
            csv_rows,
        ),
        _write_json(out_dir / "recordings.json", items, rows=len(items)),
        _write_text(
            out_dir / "recordings.html",
            "<!doctype html><meta charset='utf-8'><title>Voice Memos</title>\n"
            f"<h1>Voice Memos ({len(items)})</h1>\n<ul>\n" + "\n".join(html_rows) + "\n</ul>\n",
            fmt="html",
            rows=len(items),
        ),
    ]
    warnings = []
    missing = sum(1 for item in items if not item["file_present"])
    if missing:
        warnings.append(f"{missing} recording(s) have no extracted audio file")
    return len(items), warnings, files


def export_safari(db_path: Path, out_dir: Path) -> tuple[int, list[str], list[dict[str, Any]]]:
    if not db_path.exists():
        return 0, [f"missing: {db_path}"], []
    out_dir.mkdir(parents=True, exist_ok=True)
    con = sqlite3.connect(f"file:{db_path}?mode=ro", uri=True)
    con.row_factory = sqlite3.Row
    rows = {r["id"]: dict(r) for r in con.execute("SELECT * FROM bookmarks")}
    con.close()

    def attrs(row: dict) -> dict:
        blob = row.get("extra_attributes")
        if not blob:
            return {}
        try:
            value = plistlib.loads(blob)
        except Exception:
            return {}
        if isinstance(value, dict) and len(value) == 1:
            inner = next(iter(value.values()))
            if isinstance(inner, dict):
                return inner
        return value if isinstance(value, dict) else {}

    def fmt_dt(value: Any) -> str:
        if isinstance(value, dt.datetime):
            return value.strftime("%Y-%m-%d %H:%M:%S")
        return ""

    def unix_ts(value: Any) -> int:
        if isinstance(value, dt.datetime):
            return int(value.timestamp())
        return 0

    def is_folder(row: dict) -> bool:
        return not (row.get("url") or "")

    def folder_path(row: dict) -> str:
        parts: list[str] = []
        seen: set[int] = set()
        cur = row
        while cur and cur["id"] not in seen:
            seen.add(cur["id"])
            parent = cur.get("parent")
            if parent is not None and parent in rows:
                cur = rows[parent]
                if cur["id"] == 0 and (cur.get("title") or "") == "Root":
                    break
                parts.append(cur.get("title") or "")
            else:
                break
        return " / ".join(reversed([p for p in parts if p]))

    roots = [
        r["id"]
        for r in rows.values()
        if r.get("special_id") == READING_LIST_SPECIAL_ID
        or (r.get("title") or "") == READING_LIST_TITLE
    ]
    rl_ids: set[int] = set(roots)
    stack = list(roots)
    while stack:
        rid = stack.pop()
        for r in rows.values():
            if r.get("parent") == rid and r["id"] not in rl_ids:
                rl_ids.add(r["id"])
                if is_folder(r):
                    stack.append(r["id"])

    def render(items: list[dict], indent: int, excluded: set[int]) -> list[str]:
        pad = "    " * indent
        lines: list[str] = []
        for r in sorted(items, key=lambda x: (x.get("order_index") or 0, x["id"])):
            if r["id"] in excluded or r.get("deleted"):
                continue
            a = attrs(r)
            title = html.escape(r.get("title") or "")
            if is_folder(r):
                if r["id"] == 0 or r.get("special_id") in (0, 6):
                    continue
                lines.append(f"{pad}<DT><H3>{title}</H3>")
                lines.append(f"{pad}<DL><p>")
                lines += render(
                    [c for c in rows.values() if c.get("parent") == r["id"]],
                    indent + 1,
                    excluded,
                )
                lines.append(f"{pad}</DL><p>")
            else:
                url = html.escape(r.get("url") or "")
                ts = unix_ts(a.get("DateAdded"))
                add = f' ADD_DATE="{ts}"' if ts else ""
                lines.append(f'{pad}<DT><A HREF="{url}"{add}>{title}</A>')
        return lines

    top = [r for r in rows.values() if r.get("parent") == 0 and r["id"] != 0]
    body = render(top, 1, rl_ids)
    bookmarks_html = "\n".join(
        [
            "<!DOCTYPE NETSCAPE-Bookmark-file-1>",
            '<META HTTP-EQUIV="Content-Type" CONTENT="text/html; charset=UTF-8">',
            "<TITLE>Bookmarks</TITLE>",
            "<H1>Bookmarks</H1>",
            "<DL><p>",
            *body,
            "</DL><p>",
            "",
        ]
    )

    normal = [
        r
        for r in rows.values()
        if not is_folder(r) and r["id"] not in rl_ids and not r.get("deleted")
    ]
    bookmark_csv: list[list[Any]] = []
    for r in sorted(normal, key=lambda x: (folder_path(x), x["id"])):
        a = attrs(r)
        bookmark_csv.append(
            [
                folder_path(r),
                r.get("title") or "",
                r.get("url") or "",
                fmt_dt(a.get("DateAdded")),
                a.get("PreviewText") or "",
            ]
        )

    rl_rows = [r for r in rows.values() if r["id"] in rl_ids and not is_folder(r)]
    reading_csv: list[list[Any]] = []
    reading_items: list[str] = []
    for r in sorted(rl_rows, key=lambda x: x["id"]):
        a = attrs(r)
        reading_csv.append(
            [
                r.get("title") or "",
                r.get("url") or "",
                fmt_dt(a.get("DateAdded")),
                fmt_dt(a.get("DateLastFetched")),
                a.get("PreviewText") or "",
            ]
        )
        reading_items.append(
            f'<li><a href="{html.escape(r.get("url") or "")}">'
            f"{html.escape(r.get('title') or '')}</a> "
            f"<small>{fmt_dt(a.get('DateAdded'))}</small></li>"
        )

    files = [
        _write_text(out_dir / "bookmarks.html", bookmarks_html, fmt="html", rows=len(normal)),
        _write_csv(
            out_dir / "bookmarks.csv",
            ["folder", "title", "url", "date_added", "preview"],
            bookmark_csv,
        ),
        _write_csv(
            out_dir / "reading_list.csv",
            ["title", "url", "date_added", "date_last_fetched", "preview"],
            reading_csv,
        ),
        _write_text(
            out_dir / "reading_list.html",
            "<!doctype html><meta charset='utf-8'><title>Reading List</title>\n"
            f"<h1>Reading List ({len(rl_rows)})</h1>\n<ul>\n"
            + "\n".join(reading_items)
            + "\n</ul>\n",
            fmt="html",
            rows=len(rl_rows),
        ),
    ]
    return len(normal), [], files


def export_safari_history(db_path: Path, out_dir: Path) -> tuple[int, list[str], list[dict[str, Any]]]:
    if not db_path.exists():
        return 0, [f"missing: {db_path}"], []
    out_dir.mkdir(parents=True, exist_ok=True)
    con = sqlite3.connect(f"file:{db_path}?mode=ro", uri=True)
    con.row_factory = sqlite3.Row
    rows = con.execute(
        """
        SELECT v.id, i.url, v.visit_time, v.title
        FROM history_visits v
        JOIN history_items i ON i.id = v.history_item
        ORDER BY v.visit_time DESC
        """
    ).fetchall()
    con.close()

    items: list[dict[str, Any]] = []
    csv_rows: list[list[Any]] = []
    html_rows: list[str] = []
    for r in rows:
        ts = _fmt_apple_ts(r["visit_time"])
        title = str(r["title"] or "")
        url = str(r["url"] or "")
        items.append({"id": r["id"], "visited_at": ts, "title": title, "url": url})
        csv_rows.append([ts, title, url])
        html_rows.append(
            f'<li><a href="{html.escape(url)}">{html.escape(title or url)}</a> '
            f"<small>{html.escape(ts)}</small></li>"
        )

    files = [
        _write_csv(out_dir / "history.csv", ["visited_at", "title", "url"], csv_rows),
        _write_text(
            out_dir / "history.html",
            "<!doctype html><meta charset='utf-8'><title>Safari History</title>\n"
            f"<h1>Safari History ({len(items)})</h1>\n<ol>\n"
            + "\n".join(html_rows)
            + "\n</ol>\n",
            fmt="html",
            rows=len(items),
        ),
    ]
    return len(items), [], files


def _ics_escape(text: str) -> str:
    return (
        text.replace("\\", "\\\\")
        .replace(";", "\\;")
        .replace(",", "\\,")
        .replace("\r\n", "\\n")
        .replace("\n", "\\n")
    )


def _ics_dt(value: dt.datetime) -> str:
    return value.astimezone(dt.timezone.utc).strftime("%Y%m%dT%H%M%SZ")


_RRULE_FREQUENCIES = {1: "DAILY", 2: "WEEKLY", 3: "MONTHLY", 4: "YEARLY"}
_ALARM_ACTIONS = {0: "DISPLAY", 1: "AUDIO", 2: "PROCEDURE", 3: "EMAIL"}
_PARTSTAT = {
    1: "NEEDS-ACTION",
    2: "ACCEPTED",
    3: "DECLINED",
    4: "TENTATIVE",
    5: "DELEGATED",
    6: "COMPLETED",
    7: "IN-PROCESS",
}
_PARTROLE = {1: "REQ-PARTICIPANT", 2: "OPT-PARTICIPANT", 3: "CHAIR", 4: "NON-PARTICIPANT"}


def _ics_duration(seconds: int) -> str:
    """Render an EventKit relative trigger (seconds, negative = before) as an RFC 5545 duration."""
    sign = "-" if seconds < 0 else ""
    total = abs(int(seconds))
    days, rem = divmod(total, 86400)
    hours, rem = divmod(rem, 3600)
    minutes, secs = divmod(rem, 60)
    out = f"{sign}P"
    if days:
        out += f"{days}D"
    if hours or minutes or secs or not days:
        out += "T"
        if hours:
            out += f"{hours}H"
        if minutes:
            out += f"{minutes}M"
        if secs:
            out += f"{secs}S"
        if not (hours or minutes or secs):
            out += "0S"
    return out


def _recurrence_specifier(specifier: str) -> tuple[list[str], list[str]]:
    """Parse EventKit's `D=+3SU;O=6` specifier into BYDAY / BYMONTH values."""
    byday: list[str] = []
    bymonth: list[str] = []
    for token in (specifier or "").split(";"):
        key, _, value = token.partition("=")
        key = key.strip().upper()
        for part in value.split(","):
            part = part.strip()
            if not part:
                continue
            if key == "D":
                normalized = part.lstrip("+")
                if re.fullmatch(r"-?\d{1,2}(MO|TU|WE|TH|FR|SA|SU)", normalized):
                    byday.append(normalized)
            elif key == "O" and part.isdigit():
                bymonth.append(part)
    return byday, bymonth


def _recurrence_to_rrule(
    frequency: Any,
    interval: Any,
    count: Any,
    end_date: Any,
    cached_end_date: Any,
    specifier: str,
    all_day: bool,
) -> str:
    freq = _RRULE_FREQUENCIES.get(int(frequency or 0))
    if not freq:
        return ""
    parts = [f"FREQ={freq}"]
    step = int(interval or 1)
    if step > 1:
        parts.append(f"INTERVAL={step}")
    occurrences = int(count or 0)
    until = _apple_datetime(end_date) or _apple_datetime(cached_end_date)
    if occurrences > 0:
        parts.append(f"COUNT={occurrences}")
    elif until is not None:
        parts.append("UNTIL=" + (until.strftime("%Y%m%d") if all_day else _ics_dt(until)))
    byday, bymonth = _recurrence_specifier(specifier)
    if byday:
        parts.append("BYDAY=" + ",".join(byday))
    if bymonth:
        parts.append("BYMONTH=" + ",".join(bymonth))
    return ";".join(parts)


def _alarm_to_ics(alarm: sqlite3.Row, summary: str) -> list[str]:
    action = _ALARM_ACTIONS.get(int(alarm["type"] or 0), "DISPLAY")
    lines = ["BEGIN:VALARM", f"ACTION:{action}"]
    triggered = _apple_datetime(alarm["trigger_date"])
    if triggered is not None:
        lines.append(f"TRIGGER;VALUE=DATE-TIME:{_ics_dt(triggered)}")
    else:
        lines.append(f"TRIGGER:{_ics_duration(int(alarm['trigger_interval'] or 0))}")
    lines.append(f"DESCRIPTION:{_ics_escape(summary)}")
    if action == "EMAIL":
        lines.append(f"SUMMARY:{_ics_escape(summary)}")
        email = str(alarm["email_address"] or "")
        if email:
            lines.append(f"ATTENDEE:mailto:{email}")
    proximity = int(alarm["proximity"] or 0)
    if proximity:
        lines.append(f"X-APPLE-PROXIMITY:{'ENTER' if proximity == 1 else 'LEAVE'}")
    lines.append("END:VALARM")
    return lines


def _alarm_to_dict(alarm: sqlite3.Row) -> dict[str, Any]:
    action = _ALARM_ACTIONS.get(int(alarm["type"] or 0), "DISPLAY")
    triggered = _apple_datetime(alarm["trigger_date"])
    return {
        "action": action,
        "type": int(alarm["type"] or 0),
        "relative_seconds": int(alarm["trigger_interval"] or 0),
        "absolute": _fmt_apple_iso(alarm["trigger_date"]),
        "proximity": int(alarm["proximity"] or 0),
        "default": bool(alarm["default_alarm"]),
        "disabled": bool(alarm["disabled"]),
        "email": str(alarm["email_address"] or ""),
        "trigger": (
            _ics_dt(triggered)
            if triggered is not None
            else _ics_duration(int(alarm["trigger_interval"] or 0))
        ),
    }


def export_calendar(db_path: Path, out_dir: Path) -> tuple[int, list[str], list[dict[str, Any]]]:
    if not db_path.exists():
        return 0, [f"missing: {db_path}"], []
    out_dir.mkdir(parents=True, exist_ok=True)
    warnings: list[str] = []
    con = sqlite3.connect(f"file:{db_path}?mode=ro", uri=True)
    con.row_factory = sqlite3.Row
    calendars = {r["ROWID"]: r["title"] for r in con.execute("SELECT ROWID, title FROM Calendar")}
    locations = {
        r["ROWID"]: (r["title"] or "", r["address"] or "")
        for r in con.execute("SELECT ROWID, title, address FROM Location")
    }
    cols = _table_columns(con, "CalendarItem")
    desc_expr = "description" if "description" in cols else "''"
    url_expr = "url" if "url" in cols else "''"
    uuid_expr = "UUID" if "UUID" in cols else "''"
    loc_expr = "location_id" if "location_id" in cols else "0"
    conf_expr = "conference_url" if "conference_url" in cols else "''"
    rows = con.execute(
        f"""
        SELECT ROWID, summary, start_date, end_date, all_day, calendar_id,
               {uuid_expr} AS uuid, {desc_expr} AS description, {url_expr} AS url,
               {loc_expr} AS location_id, {conf_expr} AS conference_url
        FROM CalendarItem
        WHERE start_date IS NOT NULL AND summary IS NOT NULL AND summary <> ''
        ORDER BY start_date
        """
    ).fetchall()

    recurrences: dict[int, list[sqlite3.Row]] = {}
    if _has_table(con, "Recurrence"):
        for recurrence in con.execute("SELECT * FROM Recurrence ORDER BY owner_id, ROWID"):
            recurrences.setdefault(int(recurrence["owner_id"] or 0), []).append(recurrence)

    alarms: dict[int, list[sqlite3.Row]] = {}
    if _has_table(con, "Alarm"):
        for alarm in con.execute(
            "SELECT * FROM Alarm WHERE disabled = 0 ORDER BY calendaritem_owner_id, ROWID"
        ):
            alarms.setdefault(int(alarm["calendaritem_owner_id"] or 0), []).append(alarm)

    attachments: dict[int, list[sqlite3.Row]] = {}
    if _has_table(con, "Attachment") and _has_table(con, "AttachmentFile"):
        for attachment in con.execute(
            """
            SELECT a.owner_id AS owner_id, f.filename AS filename,
                   f.local_path AS local_path, f.file_size AS file_size,
                   f.url AS url, f.format AS format, f.UUID AS file_uuid
            FROM Attachment a
            LEFT JOIN AttachmentFile f ON f.ROWID = a.file_id
            ORDER BY a.owner_id, a.ROWID
            """
        ):
            attachments.setdefault(int(attachment["owner_id"] or 0), []).append(attachment)

    participants: dict[int, list[sqlite3.Row]] = {}
    if _has_table(con, "Participant"):
        for participant in con.execute(
            """
            SELECT owner_id, email, phone_number, is_self, status, role, type
            FROM Participant
            ORDER BY owner_id, ROWID
            """
        ):
            participants.setdefault(int(participant["owner_id"] or 0), []).append(participant)

    exception_dates: dict[int, list[Any]] = {}
    if _has_table(con, "ExceptionDate"):
        for exception in con.execute(
            "SELECT owner_id, date FROM ExceptionDate ORDER BY owner_id, date"
        ):
            exception_dates.setdefault(int(exception["owner_id"] or 0), []).append(exception["date"])
    con.close()

    now = _ics_dt(dt.datetime.now(dt.timezone.utc))
    ics_lines = [
        "BEGIN:VCALENDAR",
        "VERSION:2.0",
        "PRODID:-//LiTunes//Calendar Export//EN",
        "CALSCALE:GREGORIAN",
    ]
    items: list[dict[str, Any]] = []
    csv_rows: list[list[Any]] = []
    for r in rows:
        start = _apple_datetime(r["start_date"])
        end = _apple_datetime(r["end_date"])
        if start is None:
            continue
        all_day = bool(r["all_day"])
        title = str(r["summary"] or "")
        location_title, location_address = locations.get(r["location_id"], ("", ""))
        location = ", ".join(p for p in (location_title, location_address) if p)
        uid = str(r["uuid"] or f"litunes-event-{r['ROWID']}")
        calendar = calendars.get(r["calendar_id"], "")
        owner_id = int(r["ROWID"])

        recurrence_entries: list[dict[str, Any]] = []
        rrules: list[str] = []
        for recurrence in recurrences.get(owner_id, []):
            rrule = _recurrence_to_rrule(
                recurrence["frequency"],
                recurrence["interval"],
                recurrence["count"],
                recurrence["end_date"],
                recurrence["cached_end_date"],
                str(recurrence["specifier"] or ""),
                all_day,
            )
            if not rrule:
                continue
            rrules.append(rrule)
            recurrence_entries.append(
                {
                    "frequency": _RRULE_FREQUENCIES.get(int(recurrence["frequency"] or 0), ""),
                    "interval": int(recurrence["interval"] or 1),
                    "count": int(recurrence["count"] or 0),
                    "until": _fmt_apple_iso(recurrence["end_date"]),
                    "specifier": str(recurrence["specifier"] or ""),
                    "rrule": rrule,
                    "uuid": str(recurrence["UUID"] or ""),
                }
            )

        alarm_entries: list[dict[str, Any]] = []
        alarm_blocks: list[str] = []
        for alarm in alarms.get(owner_id, []):
            alarm_entries.append(_alarm_to_dict(alarm))
            alarm_blocks += _alarm_to_ics(alarm, title)

        attachment_entries: list[dict[str, Any]] = []
        attach_lines: list[str] = []
        for attachment in attachments.get(owner_id, []):
            filename = str(attachment["filename"] or "")
            local_path = str(attachment["local_path"] or "")
            entry: dict[str, Any] = {
                "filename": filename,
                "local_path": local_path,
                "size": attachment["file_size"],
                "url": str(attachment["url"] or ""),
                "format": str(attachment["format"] or ""),
                "uuid": str(attachment["file_uuid"] or ""),
                "exported_path": "",
                "missing": True,
            }
            source = (db_path.parent / local_path) if local_path else None
            if source is not None and source.is_file():
                dest = out_dir / "attachments" / f"{owner_id}-{_safe_filename(filename)}"
                _write_binary(dest, source.read_bytes())
                entry["exported_path"] = dest.relative_to(out_dir).as_posix()
                entry["missing"] = False
                if not entry["size"]:
                    entry["size"] = dest.stat().st_size
            else:
                warnings.append(f"attachment not present in backup: {filename or local_path}")
            attachment_entries.append(entry)

            param_name = filename.replace('"', "")
            if entry["url"]:
                attach_lines.append(f'ATTACH;FILENAME="{param_name}":{entry["url"]}')
            elif entry["exported_path"]:
                attach_lines.append(
                    f'ATTACH;FILENAME="{param_name}":{entry["exported_path"]}'
                )
            else:
                attach_lines.append(f'X-LITUNES-ATTACHMENT;FILENAME="{param_name}":missing')

        attendee_entries: list[dict[str, Any]] = []
        attendee_lines: list[str] = []
        for participant in participants.get(owner_id, []):
            email = str(participant["email"] or "")
            phone = str(participant["phone_number"] or "")
            if not email and not phone:
                continue
            attendee_entries.append(
                {
                    "email": email,
                    "phone": phone,
                    "is_self": bool(participant["is_self"]),
                    "status": int(participant["status"] or 0),
                    "role": int(participant["role"] or 0),
                    "type": int(participant["type"] or 0),
                }
            )
            params = []
            if email:
                params.append(f"CN={email}")
            partstat = _PARTSTAT.get(int(participant["status"] or 0))
            if partstat:
                params.append(f"PARTSTAT={partstat}")
            role = _PARTROLE.get(int(participant["role"] or 0))
            if role:
                params.append(f"ROLE={role}")
            target = f"mailto:{email}" if email else f"tel:{phone}"
            attendee_lines.append(
                ("ATTENDEE;" + ";".join(params) + ":" if params else "ATTENDEE:") + target
            )

        exdates = [
            value
            for value in exception_dates.get(owner_id, [])
            if _apple_datetime(value) is not None
        ]

        ics_lines += [
            "BEGIN:VEVENT",
            f"UID:{uid}",
            f"DTSTAMP:{now}",
        ]
        if all_day:
            ics_lines.append(f"DTSTART;VALUE=DATE:{start.strftime('%Y%m%d')}")
            exclusive_end = (end or start).date() + dt.timedelta(days=1)
            ics_lines.append(f"DTEND;VALUE=DATE:{exclusive_end.strftime('%Y%m%d')}")
        else:
            ics_lines.append(f"DTSTART:{_ics_dt(start)}")
            if end is not None:
                ics_lines.append(f"DTEND:{_ics_dt(end)}")
        ics_lines.append(f"SUMMARY:{_ics_escape(title)}")
        if calendar:
            ics_lines.append(f"CATEGORIES:{_ics_escape(calendar)}")
        if location:
            ics_lines.append(f"LOCATION:{_ics_escape(location)}")
        if r["description"]:
            ics_lines.append(f"DESCRIPTION:{_ics_escape(str(r['description']))}")
        if r["url"]:
            ics_lines.append(f"URL:{_ics_escape(str(r['url']))}")
        if r["conference_url"]:
            ics_lines.append(f"X-LITUNES-CONFERENCE-URL:{_ics_escape(str(r['conference_url']))}")
        ics_lines += attendee_lines
        ics_lines += attach_lines
        for rrule in rrules:
            ics_lines.append(f"RRULE:{rrule}")
        if exdates:
            if all_day:
                values = [value.strftime("%Y%m%d") for value in map(_apple_datetime, exdates) if value]
                ics_lines.append("EXDATE;VALUE=DATE:" + ",".join(values))
            else:
                values = [_ics_dt(value) for value in map(_apple_datetime, exdates) if value]
                ics_lines.append("EXDATE:" + ",".join(values))
        ics_lines += alarm_blocks
        ics_lines += ["END:VEVENT"]

        items.append(
            {
                "id": owner_id,
                "start": _fmt_apple_iso(r["start_date"]),
                "end": _fmt_apple_iso(r["end_date"]),
                "all_day": all_day,
                "calendar": calendar,
                "summary": title,
                "location": location,
                "description": str(r["description"] or ""),
                "url": str(r["url"] or ""),
                "conference_url": str(r["conference_url"] or ""),
                "uuid": uid,
                "recurrence": recurrence_entries,
                "alarms": alarm_entries,
                "attachments": attachment_entries,
                "attendees": attendee_entries,
            }
        )
        csv_rows.append(
            [
                owner_id,
                _fmt_apple_iso(r["start_date"]),
                _fmt_apple_iso(r["end_date"]),
                all_day,
                calendar,
                title,
                location,
                str(r["url"] or ""),
                str(r["description"] or ""),
                uid,
                ";".join(rrules),
                ";".join(f"{entry['action']}:{entry['trigger']}" for entry in alarm_entries),
                ";".join(entry["filename"] for entry in attachment_entries),
                ";".join(
                    entry["email"] or entry["phone"] for entry in attendee_entries
                ),
                str(r["conference_url"] or ""),
            ]
        )
    ics_lines.append("END:VCALENDAR")

    files = [
        _write_text(out_dir / "calendar.ics", "\r\n".join(ics_lines) + "\r\n", fmt="ics", rows=len(items)),
        _write_json(
            out_dir / "events.json",
            {"schema": "litunes.calendar.events", "count": len(items), "events": items},
            rows=len(items),
        ),
        _write_csv(
            out_dir / "events.csv",
            [
                "id",
                "start",
                "end",
                "all_day",
                "calendar",
                "summary",
                "location",
                "url",
                "description",
                "uuid",
                "recurrence",
                "alarms",
                "attachments",
                "attendees",
                "conference_url",
            ],
            csv_rows,
        ),
    ]
    return len(items), warnings, files

def _health_type(code: int) -> tuple[str, str]:
    if code in HEALTH_QUANTITY_TYPES:
        return HEALTH_QUANTITY_TYPES[code]
    return (f"HKHealthDataType{code}", "")


def _health_date(value: dt.datetime) -> str:
    return value.strftime("%Y-%m-%d %H:%M:%S +0000")


def export_health(db_path: Path, out_dir: Path) -> tuple[int, list[str], list[dict[str, Any]]]:
    if not db_path.exists():
        return 0, [f"missing: {db_path}"], []
    out_dir.mkdir(parents=True, exist_ok=True)
    con = sqlite3.connect(f"file:{db_path}?mode=ro", uri=True)
    con.row_factory = sqlite3.Row
    warnings: list[str] = []

    samples: list[tuple[Any, ...]] = []
    if _has_table(con, "samples"):
        samples = con.execute(
            """
            SELECT s.data_id, s.start_date, s.end_date, s.data_type, q.quantity
            FROM samples s
            LEFT JOIN quantity_samples q ON q.data_id = s.data_id
            ORDER BY s.start_date
            """
        ).fetchall()

    health_rows: list[list[Any]] = []
    records: list[dict[str, Any]] = []
    for r in samples:
        start = _apple_datetime(r["start_date"])
        end = _apple_datetime(r["end_date"]) or start
        if start is None:
            continue
        type_id = int(r["data_type"] or 0)
        type_name, unit = _health_type(type_id)
        value = r["quantity"]
        if value is None:
            continue
        records.append(
            {
                "type": type_name,
                "unit": unit,
                "value": value,
                "start": _health_date(start),
                "end": _health_date(end),
            }
        )
        health_rows.append(
            [_fmt_apple_iso(r["start_date"]), _fmt_apple_iso(r["end_date"]), type_id, type_name, value, unit]
        )

    # Category samples (sleep, mindfulness, ...) carry a value instead of a
    # quantity; export them with a generic identifier when the code is unknown.
    if _has_table(con, "category_samples"):
        category_rows = con.execute(
            """
            SELECT s.start_date, s.end_date, s.data_type, c.value
            FROM samples s
            JOIN category_samples c ON c.data_id = s.data_id
            ORDER BY s.start_date
            """
        ).fetchall()
        for r in category_rows:
            start = _apple_datetime(r["start_date"])
            end = _apple_datetime(r["end_date"]) or start
            if start is None:
                continue
            type_id = int(r["data_type"] or 0)
            health_rows.append(
                [
                    _fmt_apple_iso(r["start_date"]),
                    _fmt_apple_iso(r["end_date"]),
                    type_id,
                    f"HKCategoryType{type_id}",
                    r["value"],
                    "",
                ]
            )

    workout_rows: list[list[Any]] = []
    if _has_table(con, "workout_activities") and _has_table(con, "workout_statistics"):
        for r in con.execute(
            """
            SELECT ROWID, activity_type, start_date, end_date, duration
            FROM workout_activities ORDER BY start_date
            """
        ):
            workout_rows.append(
                [
                    r["ROWID"],
                    f"HKWorkoutActivityType{r['activity_type']}",
                    _fmt_apple_iso(r["start_date"]),
                    _fmt_apple_iso(r["end_date"]),
                    r["duration"],
                ]
            )
    con.close()

    export_date = _health_date(dt.datetime.now(dt.timezone.utc))
    xml_lines = [
        '<?xml version="1.0" encoding="UTF-8"?>',
        '<HealthData locale="en_US">',
        f' <ExportDate value="{xml_escape(export_date)}"/>',
    ]
    for rec in records:
        xml_lines.append(
            ' <Record type="{type}" unit="{unit}" value="{value}" startDate="{start}" endDate="{end}"/>'.format(
                type=xml_escape(rec["type"]),
                unit=xml_escape(rec["unit"]),
                value=xml_escape(str(rec["value"])),
                start=xml_escape(rec["start"]),
                end=xml_escape(rec["end"]),
            )
        )
    for row in workout_rows:
        xml_lines.append(
            ' <Workout workoutActivityType="{activity}" startDate="{start}" endDate="{end}"/>'.format(
                activity=xml_escape(str(row[1])),
                start=xml_escape(str(row[2])),
                end=xml_escape(str(row[3])),
            )
        )
    xml_lines.append("</HealthData>")

    files = [
        _write_csv(
            out_dir / "health.csv",
            ["start", "end", "type_id", "type", "value", "unit"],
            health_rows,
        ),
        _write_csv(
            out_dir / "workouts.csv",
            ["id", "activity", "start", "end", "duration_sec"],
            workout_rows,
        ),
        _write_text(
            out_dir / "export.xml", "\n".join(xml_lines) + "\n", fmt="xml", rows=len(records)
        ),
    ]
    if len(records) == 0:
        warnings.append("no quantity samples found (Health data may be iCloud-only)")
    unknown = {
        int(row[2])
        for row in health_rows
        if str(row[3]).startswith("HKHealthDataType")
    }
    if unknown:
        warnings.append(
            "unknown HealthKit type id(s): "
            + ", ".join(str(code) for code in sorted(unknown))
            + "; exported with generic identifiers"
        )
    return len(records), warnings, files


# RTF destination groups that only carry styling metadata, never user text.
_RTF_SKIP_DESTINATIONS = {
    "fonttbl",
    "colortbl",
    "expandedcolortbl",
    "stylesheet",
    "info",
    "pict",
    "object",
    "header",
    "footer",
    "listtable",
    "listoverridetable",
    "generator",
    "themedata",
    "colorschememapping",
    "latentstyles",
    "datastore",
    "xmlnstbl",
}


def _rtf_to_text(blob: Any) -> str:
    """Decode the small RTF subset Apple's Journal and Notes write.

    This is a tokenizer rather than a regex pass: it drops metadata groups
    (`{\\fonttbl...}`, `{\\*\\expandedcolortbl...}`) so their font and colour
    names never leak into the title/body, and it keeps `\\par`, `\\tab` and
    escaped characters.
    """
    if not blob:
        return ""
    if isinstance(blob, bytes):
        text = blob.decode("latin-1", errors="replace")
    else:
        text = str(blob)

    out: list[str] = []
    depths: list[bool] = []  # True when the group is a skipped destination
    skip_depth: int | None = None
    i = 0
    length = len(text)
    while i < length:
        ch = text[i]
        if ch == "{":
            i += 1
            skip = False
            if i < length and text[i] == "\\" and i + 1 < length and text[i + 1] == "*":
                # `{\*\destination ...}` - an ignorable destination group.
                skip = True
                i += 2
            match = re.match(r"\\([a-zA-Z]+)", text[i:])
            if match and match.group(1) in _RTF_SKIP_DESTINATIONS:
                skip = True
            depths.append(skip)
            if skip:
                skip_depth = len(depths)
            continue
        if ch == "}":
            if depths:
                if skip_depth == len(depths):
                    skip_depth = None
                depths.pop()
            i += 1
            continue
        if ch == "\\":
            if i + 1 >= length:
                i += 1
                continue
            nxt = text[i + 1]
            if nxt in "\\{}":
                out.append(nxt)
                i += 2
                continue
            if nxt == "'":
                hex_pair = text[i + 2 : i + 4]
                try:
                    out.append(bytes([int(hex_pair, 16)]).decode("cp1252", "replace"))
                except ValueError:
                    pass
                i += 4
                continue
            match = re.match(r"\\([a-zA-Z]+)(-?\d+)? ?", text[i:])
            if match:
                word = match.group(1)
                number = match.group(2)
                i += match.end()
                if skip_depth is None:
                    if word in ("par", "line"):
                        out.append("\n")
                    elif word == "tab":
                        out.append("\t")
                    elif word == "u" and number is not None:
                        out.append(chr(int(number) % 65536))
                        # Skip the single ASCII fallback character RTF allows.
                        if i < length and text[i] not in "\\{}":
                            i += 1
                continue
            i += 2
            continue
        if skip_depth is None:
            out.append(ch)
        i += 1

    result = "".join(out)
    result = result.replace("\r", "")
    # Collapse runs of blank lines produced by paragraph control words.
    result = re.sub(r"\n{3,}", "\n\n", result)
    return result.strip()


def _parse_journal_metadata(raw: Any) -> dict[str, Any]:
    """Parse Apple Journal ZASSETMETADATA (often prefixed with a 0x01 version byte)."""
    if raw is None:
        return {}
    if isinstance(raw, (bytes, bytearray, memoryview)):
        text = bytes(raw).decode("utf-8", errors="replace")
    else:
        text = str(raw)
    idx = text.find("{")
    if idx < 0:
        return {}
    try:
        parsed = json.loads(text[idx:])
        return parsed if isinstance(parsed, dict) else {}
    except Exception:
        return {}


def _extract_journal_locations(meta: dict[str, Any]) -> list[dict[str, Any]]:
    """Collect lat/lon/placeName/typeOfPlace entries from flat or nested Journal metadata."""
    found: list[dict[str, Any]] = []

    def _visit(obj: Any) -> None:
        if isinstance(obj, dict):
            lat = obj.get("lat") if obj.get("lat") is not None else obj.get("latitude")
            lon = obj.get("lon") if obj.get("lon") is not None else obj.get("longitude")
            place = obj.get("placeName") or obj.get("place_name")
            place_type = obj.get("typeOfPlace") or obj.get("type_of_place")
            if lat is not None or lon is not None or place or place_type:
                loc: dict[str, Any] = {}
                if lat is not None:
                    loc["lat"] = lat
                if lon is not None:
                    loc["lon"] = lon
                if place:
                    loc["place_name"] = str(place)
                if place_type:
                    loc["type_of_place"] = str(place_type)
                if loc and loc not in found:
                    found.append(loc)
            for v in obj.values():
                if isinstance(v, (dict, list)):
                    _visit(v)
        elif isinstance(obj, list):
            for item in obj:
                if isinstance(item, (dict, list)):
                    _visit(item)

    _visit(meta)
    return found


def _extract_journal_reflection(meta: dict[str, Any]) -> str:
    """Decode reflection prompt text (plain or RTF) from Journal asset metadata."""
    for key in ("prompt", "reflectionPrompt", "promptText", "reflection", "text"):
        val = meta.get(key)
        if isinstance(val, str) and val.strip():
            decoded = _rtf_to_text(val) if val.lstrip().startswith("{\\rtf") else val.strip()
            if decoded:
                return decoded
    return ""


def export_journal(db_path: Path, out_dir: Path) -> tuple[int, list[str], list[dict[str, Any]]]:
    if not db_path.exists():
        return 0, [f"missing: {db_path}"], []
    out_dir.mkdir(parents=True, exist_ok=True)
    con = sqlite3.connect(f"file:{db_path}?mode=ro", uri=True)
    con.row_factory = sqlite3.Row
    if not _has_table(con, "ZJOURNALENTRYMO"):
        con.close()
        return 0, ["moments.sqlite has no ZJOURNALENTRYMO table"], []
    cols = _table_columns(con, "ZJOURNALENTRYMO")
    title_expr = "ZTITLE" if "ZTITLE" in cols else "NULL"
    flag_expr = "ZFLAGGED" if "ZFLAGGED" in cols else "0"
    draft_expr = "ZISDRAFT" if "ZISDRAFT" in cols else "0"
    deleted_expr = "ZRECENTLYDELETED" if "ZRECENTLYDELETED" in cols else "0"
    rows = con.execute(
        f"""
        SELECT Z_PK, {title_expr} AS title, ZTEXT AS text, ZENTRYDATE AS entry_date,
               {flag_expr} AS flagged, {draft_expr} AS draft, {deleted_expr} AS deleted
        FROM ZJOURNALENTRYMO
        ORDER BY ZENTRYDATE
        """
    ).fetchall()

    # Load file attachments indexed by ZASSET (when table exists).
    file_att_by_asset: dict[int, list[dict[str, Any]]] = {}
    if _has_table(con, "ZJOURNALENTRYASSETFILEATTACHMENTMO"):
        fcols = _table_columns(con, "ZJOURNALENTRYASSETFILEATTACHMENTMO")
        asset_col = "ZASSET" if "ZASSET" in fcols else "NULL"
        fpath_col = "ZFILEPATH" if "ZFILEPATH" in fcols else "NULL"
        fname_col = "ZNAME" if "ZNAME" in fcols else "NULL"
        for fr in con.execute(
            f"SELECT Z_PK, {asset_col} AS asset_pk, {fpath_col} AS fpath, {fname_col} AS fname "
            "FROM ZJOURNALENTRYASSETFILEATTACHMENTMO"
        ):
            apk = fr["asset_pk"]
            if apk is None:
                continue
            file_att_by_asset.setdefault(int(apk), []).append(
                {"path": fr["fpath"], "name": fr["fname"]}
            )

    # Copy any extracted attachment files from Library/Attachments into out_dir/attachments/.
    attachments_src = db_path.parent / "Attachments"
    copied_by_rel: dict[str, str] = {}
    copied_by_name: dict[str, str] = {}
    attachment_count = 0
    if attachments_src.is_dir():
        for src in sorted(attachments_src.rglob("*")):
            if not src.is_file():
                continue
            rel = src.relative_to(attachments_src)
            dest = out_dir / "attachments" / rel
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_bytes(src.read_bytes())
            rel_out = f"attachments/{rel.as_posix()}"
            copied_by_rel[rel.as_posix()] = rel_out
            copied_by_rel[f"Attachments/{rel.as_posix()}"] = rel_out
            copied_by_rel[f"Library/Attachments/{rel.as_posix()}"] = rel_out
            copied_by_name[src.name] = rel_out
            attachment_count += 1

    # Load assets indexed by ZENTRY (when table exists).
    assets_by_entry: dict[int, list[dict[str, Any]]] = {}
    if _has_table(con, "ZJOURNALENTRYASSETMO"):
        acols = _table_columns(con, "ZJOURNALENTRYASSETMO")
        entry_col = "ZENTRY" if "ZENTRY" in acols else "NULL"
        type_col = "ZASSETTYPE" if "ZASSETTYPE" in acols else "NULL"
        ctype_col = "ZCONTENTTYPE" if "ZCONTENTTYPE" in acols else "NULL"
        meta_col = "ZASSETMETADATA" if "ZASSETMETADATA" in acols else "NULL"
        atitle_col = "ZTITLE" if "ZTITLE" in acols else "NULL"
        fatt_col = "ZFILEATTACHMENT" if "ZFILEATTACHMENT" in acols else "NULL"
        for ar in con.execute(
            f"SELECT Z_PK, {entry_col} AS entry_pk, {type_col} AS asset_type, "
            f"{ctype_col} AS content_type, {meta_col} AS metadata, "
            f"{atitle_col} AS asset_title, {fatt_col} AS file_att "
            "FROM ZJOURNALENTRYASSETMO ORDER BY Z_PK"
        ):
            epk = ar["entry_pk"]
            if epk is None:
                continue
            meta = _parse_journal_metadata(ar["metadata"])
            locations = _extract_journal_locations(meta)
            reflection = _extract_journal_reflection(meta)
            asset_files: list[dict[str, str]] = []
            raw_files = list(file_att_by_asset.get(int(ar["Z_PK"]), []))
            if ar["file_att"]:
                raw_files.append({"path": str(ar["file_att"]), "name": Path(str(ar["file_att"])).name})
            for rf in raw_files:
                raw_p = str(rf.get("path") or "").lstrip("/")
                fname = str(rf.get("name") or (Path(raw_p).name if raw_p else ""))
                resolved = copied_by_rel.get(raw_p) or (copied_by_name.get(fname) if fname else None)
                entry_file: dict[str, str] = {}
                if fname:
                    entry_file["name"] = fname
                if raw_p:
                    entry_file["source_path"] = raw_p
                if resolved:
                    entry_file["exported_path"] = resolved
                if entry_file:
                    asset_files.append(entry_file)

            asset_obj: dict[str, Any] = {
                "id": ar["Z_PK"],
                "type": ar["asset_type"] or "unknown",
            }
            if ar["content_type"]:
                asset_obj["content_type"] = ar["content_type"]
            atitle = _rtf_to_text(ar["asset_title"]) if ar["asset_title"] else ""
            if atitle:
                asset_obj["title"] = atitle
            if locations:
                asset_obj["locations"] = locations
            if reflection:
                asset_obj["reflection"] = reflection
            if asset_files:
                asset_obj["files"] = asset_files
            if meta:
                asset_obj["metadata"] = meta
            assets_by_entry.setdefault(int(epk), []).append(asset_obj)

    con.close()

    items: list[dict[str, Any]] = []
    md_lines = ["# Apple Journal export", ""]
    for r in rows:
        title = _rtf_to_text(r["title"]) or "(untitled)"
        body = _rtf_to_text(r["text"])
        when = _fmt_apple_ts(r["entry_date"])
        entry_assets = assets_by_entry.get(int(r["Z_PK"]), [])
        item: dict[str, Any] = {
            "id": r["Z_PK"],
            "date": when,
            "title": title,
            "text": body,
            "flagged": bool(r["flagged"]),
            "draft": bool(r["draft"]),
            "deleted": bool(r["deleted"]),
        }
        if entry_assets:
            item["assets"] = entry_assets
        items.append(item)

        md_lines += [f"## {title}", "", f"*{when}*", ""]
        if body:
            md_lines += [body, ""]
        for asset in entry_assets:
            if asset.get("reflection"):
                md_lines += [f"> **Reflection:** {asset['reflection']}", ""]
            for loc in asset.get("locations", []):
                parts = []
                if loc.get("place_name"):
                    parts.append(loc["place_name"])
                if loc.get("type_of_place"):
                    parts.append(f"({loc['type_of_place']})")
                if loc.get("lat") is not None and loc.get("lon") is not None:
                    parts.append(f"[{loc['lat']}, {loc['lon']}]")
                if parts:
                    md_lines.append(f"- Location: {' '.join(parts)}")
            for f in asset.get("files", []):
                rel_p = f.get("exported_path") or f.get("source_path") or ""
                fname = f.get("name") or Path(rel_p).name or "attachment"
                if rel_p:
                    ext = Path(rel_p).suffix.lower()
                    if ext in {".jpg", ".jpeg", ".png", ".heic", ".webp", ".gif"}:
                        md_lines.append(f"![{fname}]({rel_p})")
                    else:
                        md_lines.append(f"- Attachment: [{fname}]({rel_p})")
        if entry_assets:
            md_lines.append("")
        md_lines += ["---", ""]

    files = [
        _write_json(out_dir / "journal.json", items, rows=len(items)),
        _write_text(out_dir / "journal.md", "\n".join(md_lines), fmt="md", rows=len(items)),
    ]
    warnings = []
    if attachment_count:
        warnings.append(f"copied {attachment_count} attachment(s) to attachments/")
    return len(items), warnings, files


def export_whatsapp(db_path: Path, out_dir: Path) -> tuple[int, list[str], list[dict[str, Any]]]:
    if not db_path.exists():
        return 0, [f"missing: {db_path}"], []
    out_dir.mkdir(parents=True, exist_ok=True)
    con = sqlite3.connect(f"file:{db_path}?mode=ro", uri=True)
    con.row_factory = sqlite3.Row
    warnings: list[str] = []

    chats: dict[int, dict[str, Any]] = {}
    chat_rows: list[list[Any]] = []
    if _has_table(con, "ZWACHATSESSION"):
        for r in con.execute(
            "SELECT Z_PK, ZCONTACTJID, ZPARTNERNAME, ZLASTMESSAGEDATE, ZARCHIVED, ZMESSAGECOUNTER "
            "FROM ZWACHATSESSION ORDER BY ZLASTMESSAGEDATE DESC"
        ):
            chats[r["Z_PK"]] = dict(r)
            chat_rows.append(
                [
                    r["Z_PK"],
                    r["ZCONTACTJID"] or "",
                    r["ZPARTNERNAME"] or "",
                    _fmt_apple_ts(r["ZLASTMESSAGEDATE"]),
                    bool(r["ZARCHIVED"]),
                    r["ZMESSAGECOUNTER"] or 0,
                ]
            )
    else:
        warnings.append("ChatStorage.sqlite has no ZWACHATSESSION table")

    media_rows: list[list[Any]] = []
    media_exported_by_id: dict[int, str] = {}
    attachment_count = 0
    if _has_table(con, "ZWAMEDIAITEM"):
        cols = _table_columns(con, "ZWAMEDIAITEM")
        path_expr = "ZMEDIALOCALPATH" if "ZMEDIALOCALPATH" in cols else "''"
        url_expr = "ZMEDIAURL" if "ZMEDIAURL" in cols else "''"
        mime_expr = "ZMIMETYPE" if "ZMIMETYPE" in cols else "''"
        title_expr = "ZTITLE" if "ZTITLE" in cols else "''"
        size_expr = "ZFILESIZE" if "ZFILESIZE" in cols else "0"
        base_root = db_path.parent.resolve()
        attach_dir = out_dir / "attachments"
        for r in con.execute(
            f"SELECT Z_PK, {path_expr} AS local_path, {url_expr} AS url, {mime_expr} AS mime, "
            f"{title_expr} AS title, {size_expr} AS size FROM ZWAMEDIAITEM ORDER BY Z_PK"
        ):
            local_path = (r["local_path"] or "").strip()
            url = (r["url"] or "").strip()
            mime = (r["mime"] or "").strip()
            title = (r["title"] or "").strip()
            size = r["size"] or 0
            # Skip empty placeholder rows WhatsApp creates for plain text messages.
            if not local_path and not url and not mime and not title and size == 0:
                continue
            exported_rel = ""
            if local_path:
                cand = (base_root / local_path.lstrip("/")).resolve()
                try:
                    cand.relative_to(base_root)
                except ValueError:
                    cand = None
                if cand is not None and cand.is_file():
                    attach_dir.mkdir(parents=True, exist_ok=True)
                    safe_name = f"{r['Z_PK']}_{cand.name}"
                    dst = attach_dir / safe_name
                    shutil.copy2(cand, dst)
                    exported_rel = f"attachments/{safe_name}"
                    media_exported_by_id[r["Z_PK"]] = exported_rel
                    attachment_count += 1
            media_rows.append([r["Z_PK"], local_path, exported_rel, url, mime, size, title])

    message_rows: list[list[Any]] = []
    messages: list[dict[str, Any]] = []
    if _has_table(con, "ZWAMESSAGE"):
        cols = _table_columns(con, "ZWAMESSAGE")
        media_expr = "ZMEDIAITEM" if "ZMEDIAITEM" in cols else "NULL"
        text_expr = "ZTEXT" if "ZTEXT" in cols else "''"
        for r in con.execute(
            f"""
            SELECT Z_PK, ZISFROMME, {text_expr} AS text, ZMESSAGEDATE,
                   ZFROMJID, ZTOJID, ZCHATSESSION, {media_expr} AS media_item
            FROM ZWAMESSAGE ORDER BY ZMESSAGEDATE
            """
        ):
            chat = chats.get(r["ZCHATSESSION"], {})
            ts = _fmt_apple_ts(r["ZMESSAGEDATE"])
            exported_file = media_exported_by_id.get(r["media_item"], "") if r["media_item"] is not None else ""
            message_rows.append(
                [
                    r["Z_PK"],
                    chat.get("ZPARTNERNAME") or "",
                    chat.get("ZCONTACTJID") or "",
                    ts,
                    bool(r["ZISFROMME"]),
                    r["text"] or "",
                    r["media_item"],
                    exported_file,
                ]
            )
            msg_obj: dict[str, Any] = {
                "id": r["Z_PK"],
                "chat": chat.get("ZPARTNERNAME") or "",
                "timestamp": ts,
                "is_from_me": bool(r["ZISFROMME"]),
                "from_jid": r["ZFROMJID"],
                "to_jid": r["ZTOJID"],
                "text": r["text"],
                "media_item": r["media_item"],
            }
            if exported_file:
                msg_obj["attachment"] = exported_file
            messages.append(msg_obj)
    else:
        warnings.append("ChatStorage.sqlite has no ZWAMESSAGE table")
    con.close()

    if attachment_count:
        warnings.append(f"copied {attachment_count} attachment(s) to attachments/")

    files = [
        _write_csv(
            out_dir / "chats.csv",
            ["id", "jid", "name", "last_message_at", "archived", "message_count"],
            chat_rows,
        ),
        _write_csv(
            out_dir / "messages.csv",
            ["id", "chat", "jid", "timestamp", "is_from_me", "text", "media_item", "attachment"],
            message_rows,
        ),
        _write_json(out_dir / "messages.json", messages, rows=len(messages)),
        _write_csv(
            out_dir / "media.csv",
            ["id", "local_path", "exported_file", "url", "mime_type", "size", "title"],
            media_rows,
        ),
    ]
    return len(messages), warnings, files


def _safari_tabs_from_table(con: sqlite3.Connection) -> tuple[list[dict[str, Any]], list[dict[str, Any]]]:
    """Legacy/alternate schema: dedicated `tabs` (+ optional `tab_groups`) table."""
    groups: dict[str, dict[str, Any]] = {}
    for record in _table_records(con, "tab_groups"):
        key = str(record.get("uuid") or record.get("ZUUID") or record.get("Z_PK") or "")
        groups[key] = record

    items: list[dict[str, Any]] = []
    for record in _table_records(con, "tabs"):
        url = str(_pick(record, "url", "user_visible_url", "ZURL", "ZUSER_VISIBLE_URL") or "")
        title = str(_pick(record, "title", "ZTITLE") or url)
        group_id = str(
            _pick(
                record,
                "tab_group_uuid",
                "tabGroupUUID",
                "group_uuid",
                "ZGROUPUUID",
                "ZTABGROUP",
                default="",
            )
            or ""
        )
        group = groups.get(group_id, {})
        items.append(
            {
                "id": _pick(record, "id", "Z_PK"),
                "title": title,
                "url": url,
                "display_url": _pick(record, "user_visible_url", "display_url"),
                "order_index": _pick(record, "order_index", "ZORDERINDEX"),
                "tab_group": _pick(group, "title", "ZTITLE") if groups else "",
                "tab_group_uuid": group_id,
                "private": bool(_pick(record, "is_private", "ZISPRIVATE", default=False)),
                "last_viewed_at": _fmt_apple_iso(
                    _pick(record, "last_viewed_time", "ZLASTVIEWEDTIME", default=None)
                ),
            }
        )
    return items, [record for record in groups.values()]


def _safari_tabs_from_bookmarks(
    con: sqlite3.Connection,
) -> tuple[list[dict[str, Any]], list[dict[str, Any]]]:
    """iOS 26+/27 schema: tabs live in the `bookmarks` table.

    `type=1` rows are containers (Root, Local, Private, pinned, recentlyClosed,
    profiles, ...), `type=0` rows are the actual tabs/bookmarks. Open tabs are
    the visible, non-deleted `type=0` rows under the current window groups.
    """
    records = _table_records(con, "bookmarks")
    by_id = {record.get("id"): record for record in records}
    group_titles = {
        record.get("id"): str(record.get("title") or "")
        for record in records
        if record.get("type") == 1
    }

    def ancestry_names(record: dict[str, Any]) -> list[str]:
        names: list[str] = []
        parent = record.get("parent")
        seen = set()
        while parent is not None and parent in by_id and parent not in seen:
            seen.add(parent)
            names.append(group_titles.get(parent, ""))
            parent = by_id[parent].get("parent")
        return names

    # `windows` knows which tab is active; `windows_tab_groups` maps groups.
    active_ids: set[Any] = set()
    if _has_table(con, "windows_tab_groups"):
        for row in _table_records(con, "windows_tab_groups"):
            if row.get("active_tab_id") is not None:
                active_ids.add(row["active_tab_id"])

    closed_groups = {"recentlyclosed", "recovered"}
    items: list[dict[str, Any]] = []
    for record in records:
        if record.get("type") != 0 or record.get("deleted") or record.get("hidden"):
            continue
        ancestors = ancestry_names(record)
        if any(name.strip().lower() in closed_groups for name in ancestors):
            continue
        url = str(record.get("url") or "")
        title = str(record.get("title") or url)
        group = next((name for name in ancestors if name.strip()), "")
        items.append(
            {
                "id": record.get("id"),
                "title": title,
                "url": url,
                "display_url": url,
                "order_index": record.get("order_index"),
                "tab_group": group,
                "tab_group_uuid": record.get("parent"),
                "private": group.strip().lower().startswith("private")
                or any(name.strip().lower() == "privatepinned" for name in ancestors),
                "active": record.get("id") in active_ids,
                "added_at": _fmt_apple_iso(record.get("last_modified")),
                "last_viewed_at": _fmt_apple_iso(record.get("last_modified")),
            }
        )
    groups = [
        {
            "id": record.get("id"),
            "title": record.get("title"),
            "parent": record.get("parent"),
            "hidden": bool(record.get("hidden")),
            "type": record.get("type"),
        }
        for record in records
        if record.get("type") == 1
    ]
    return items, groups


def export_safari_tabs(db_path: Path, out_dir: Path) -> tuple[int, list[str], list[dict[str, Any]]]:
    if not db_path.exists():
        return 0, [f"missing: {db_path}"], []
    out_dir.mkdir(parents=True, exist_ok=True)
    con = sqlite3.connect(f"file:{db_path}?mode=ro", uri=True)
    con.row_factory = sqlite3.Row
    if _has_table(con, "tabs"):
        items, groups = _safari_tabs_from_table(con)
    elif _has_table(con, "bookmarks"):
        items, groups = _safari_tabs_from_bookmarks(con)
    else:
        con.close()
        return 0, ["SafariTabs.db has neither a tabs nor a bookmarks table"], []
    con.close()

    html_rows = []
    for item in items:
        label = html.escape(item["title"] or item["url"] or "(üres lap)")
        if item["url"]:
            label = f'<a href="{html.escape(item["url"])}">{label}</a>'
        extra = []
        if item["tab_group"]:
            extra.append(html.escape(str(item["tab_group"])))
        if item.get("active"):
            extra.append("aktív")
        if item["last_viewed_at"]:
            extra.append(html.escape(item["last_viewed_at"]))
        html_rows.append(
            f"<li>{label}"
            + (f" <small>· {' · '.join(extra)}</small>" if extra else "")
            + "</li>"
        )
    files = [
        _write_json(out_dir / "tabs.json", items, rows=len(items)),
        _write_text(
            out_dir / "tabs.html",
            "<!doctype html><meta charset='utf-8'><title>Safari Tabs</title>\n"
            f"<h1>Safari open tabs ({len(items)})</h1>\n<ul>\n"
            + "\n".join(html_rows)
            + "\n</ul>\n",
            fmt="html",
            rows=len(items),
        ),
    ]
    if groups:
        files.append(_write_json(out_dir / "tab_groups.json", groups, rows=len(groups)))
    return len(items), [], files


def export_books_annotations(
    extract_dir: Path, out_dir: Path
) -> tuple[int, list[str], list[dict[str, Any]]]:
    """Export Apple Books highlights/notes/bookmarks and the book catalogue.

    `extract_dir` is the `books-annotations/` category directory, which may hold
    several versioned `AEAnnotation_*.sqlite` stores plus `BKLibrary-*.sqlite`.
    """
    if not extract_dir.exists():
        return 0, [f"missing: {extract_dir}"], []
    annotation_dbs = sorted(
        p for p in extract_dir.glob("*.sqlite") if p.name.startswith("AEAnnotation")
    )
    library_dbs = sorted(
        p for p in extract_dir.glob("*.sqlite") if p.name.startswith("BKLibrary")
    )
    if not annotation_dbs:
        return 0, ["no AEAnnotation*.sqlite extracted"], []

    # asset id -> (title, author) from the Books catalogue.
    assets: dict[str, tuple[str, str]] = {}
    library_rows: list[dict[str, Any]] = []
    for db in library_dbs:
        con = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
        con.row_factory = sqlite3.Row
        try:
            for record in _table_records(con, "ZBKLIBRARYASSET"):
                asset_id = str(_pick(record, "ZASSETID", "ZASSETID1") or "")
                title = str(_pick(record, "ZTITLE", "ZTITLE1") or "")
                author = str(_pick(record, "ZAUTHOR", "ZAUTHOR1") or "")
                if asset_id:
                    assets[asset_id] = (title, author)
                library_rows.append(
                    {
                        "title": title,
                        "author": author,
                        "reading_progress": _pick(record, "ZREADINGPROGRESS"),
                        "content_type": _pick(record, "ZCONTENTTYPE"),
                        "path": _pick(record, "ZPATH"),
                        "asset_id": asset_id,
                    }
                )
        finally:
            con.close()

    out_dir.mkdir(parents=True, exist_ok=True)
    items: list[dict[str, Any]] = []
    warnings: list[str] = []
    for db in annotation_dbs:
        con = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
        con.row_factory = sqlite3.Row
        try:
            if not _has_table(con, "ZAEANNOTATION"):
                warnings.append(f"{db.name}: no ZAEANNOTATION table")
                continue
            for record in _table_records(con, "ZAEANNOTATION"):
                asset_id = str(_pick(record, "ZANNOTATIONASSETID") or "")
                selected = str(_pick(record, "ZANNOTATIONSELECTEDTEXT") or "").strip()
                note = str(_pick(record, "ZANNOTATIONNOTE") or "").strip()
                if selected:
                    kind = "highlight"
                elif note:
                    kind = "note"
                else:
                    kind = "bookmark"
                title, author = assets.get(asset_id, ("", ""))
                items.append(
                    {
                        "kind": kind,
                        "book_title": title,
                        "book_author": author,
                        "selected_text": selected,
                        "note": note,
                        "representative_text": _pick(record, "ZANNOTATIONREPRESENTATIVETEXT"),
                        "style": _pick(record, "ZANNOTATIONSTYLE"),
                        "created_at": _fmt_apple_iso(_pick(record, "ZANNOTATIONCREATIONDATE")),
                        "modified_at": _fmt_apple_iso(
                            _pick(record, "ZANNOTATIONMODIFICATIONDATE")
                        ),
                        "location": _pick(record, "ZANNOTATIONLOCATION"),
                        "asset_id": asset_id,
                        "uuid": _pick(record, "ZANNOTATIONUUID"),
                    }
                )
        finally:
            con.close()

    header = [
        "kind",
        "book_title",
        "book_author",
        "selected_text",
        "note",
        "style",
        "created_at",
        "modified_at",
        "location",
        "asset_id",
        "uuid",
    ]
    files = [
        _write_json(
            out_dir / "annotations.json",
            {
                "schema": "litunes.books.annotations",
                "count": len(items),
                "annotations": items,
            },
            rows=len(items),
        ),
        _records_csv(out_dir / "highlights.csv", items, header),
    ]

    # Markdown grouped per book, mirrors the style used by the Notes exporter.
    by_book: dict[tuple[str, str], list[dict[str, Any]]] = {}
    for item in items:
        key = (
            item["book_title"] or "(ismeretlen könyv)",
            item["book_author"] or "",
        )
        by_book.setdefault(key, []).append(item)
    md = ["# Apple Books kiemelések", ""]
    for (title, author), entries in by_book.items():
        md.append(f"## {title}")
        if author:
            md.append(f"*{author}*")
        md.append("")
        for entry in entries:
            if entry["selected_text"]:
                md.append(f"> {entry['selected_text']}")
                md.append("")
            if entry["note"]:
                md.append(f"**Jegyzet:** {entry['note']}")
                md.append("")
            if not entry["selected_text"] and not entry["note"]:
                md.append("_(könyvjelző)_")
                md.append("")
            meta = f"_{entry['created_at']}_"
            if entry["style"] not in (None, ""):
                meta += f" · style={entry['style']}"
            if entry["location"]:
                meta += f" · `{entry['location']}`"
            md.append(meta)
            md.append("")
    files.append(
        _write_text(out_dir / "highlights.md", "\n".join(md).rstrip() + "\n", fmt="md", rows=len(items))
    )

    if library_rows:
        files.append(
            _records_csv(
                out_dir / "library.csv",
                library_rows,
                ["title", "author", "reading_progress", "content_type", "path", "asset_id"],
            )
        )
    if not library_dbs:
        warnings.append("BKLibrary-*.sqlite not extracted; book titles/authors are empty")
    return len(items), warnings, files


def _first_existing(ext_dir: Path, candidates: list[str]) -> Path:
    for rel in candidates:
        path = ext_dir / rel
        if path.exists():
            return path
    return ext_dir / candidates[0]


def export_preview_documents(
    extract_dir: Path, out_dir: Path
) -> tuple[int, list[str], list[dict[str, Any]]]:
    """Export extracted Apple Preview / Files documents with a CSV + JSON index."""
    warnings: list[str] = []
    if not extract_dir.is_dir():
        return 0, warnings, []

    src_files = sorted(p for p in extract_dir.rglob("*") if p.is_file())
    if not src_files:
        return 0, warnings, []

    cat_out = out_dir
    cat_out.mkdir(parents=True, exist_ok=True)
    records: list[dict[str, Any]] = []
    written: list[dict[str, Any]] = []

    for src in src_files:
        rel = src.relative_to(extract_dir)
        parts = rel.parts
        source_bucket = parts[0] if len(parts) > 1 else "Preview"
        dst = cat_out / rel
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(src, dst)
        size = dst.stat().st_size
        records.append(
            {
                "source": source_bucket,
                "relative_path": rel.as_posix(),
                "filename": src.name,
                "extension": src.suffix.lstrip(".").lower(),
                "size_bytes": size,
            }
        )
        written.append({"path": str(dst), "bytes": size})

    csv_path = cat_out / "index.csv"
    with csv_path.open("w", newline="", encoding="utf-8") as fh:
        w = csv.DictWriter(
            fh, fieldnames=["source", "relative_path", "filename", "extension", "size_bytes"]
        )
        w.writeheader()
        w.writerows(records)
    written.append({"path": str(csv_path), "bytes": csv_path.stat().st_size})

    json_path = cat_out / "index.json"
    json_path.write_text(json.dumps(records, indent=2, ensure_ascii=False), encoding="utf-8")
    written.append({"path": str(json_path), "bytes": json_path.stat().st_size})

    return len(records), warnings, written


def _report_category(
    name: str,
    extractor,
    db_path: Path,
    out_dir: Path,
    manifest: dict[str, Any],
    human,
) -> None:
    entry: dict[str, Any] = {
        "name": name,
        "records": 0,
        "files": [],
        "warnings": [],
    }
    if not db_path.exists():
        entry["warnings"].append(f"not extracted: {db_path}")
        human(f"  [{name}] skipped (not extracted: {db_path})")
        manifest["categories"].append(entry)
        return
    count, warnings, files = extractor(db_path, out_dir / name)
    entry.update(records=count, files=files, warnings=warnings + entry["warnings"])
    manifest["categories"].append(entry)
    for file in files:
        human(f"  [{name}] {file['path']} ({file['bytes']} B)")
    for warning in entry["warnings"]:
        human(f"  [{name}] warning: {warning}")


def _report_dir_category(
    name: str,
    extractor,
    category_dir: Path,
    out_dir: Path,
    manifest: dict[str, Any],
    human,
) -> None:
    entry: dict[str, Any] = {
        "name": name,
        "records": 0,
        "files": [],
        "warnings": [],
    }
    if not category_dir.exists():
        entry["warnings"].append(f"not extracted: {category_dir}")
        human(f"  [{name}] skipped (not extracted: {category_dir})")
        manifest["categories"].append(entry)
        return
    count, warnings, files = extractor(category_dir, out_dir / name)
    entry.update(records=count, files=files, warnings=warnings + entry["warnings"])
    manifest["categories"].append(entry)
    for file in files:
        human(f"  [{name}] {file['path']} ({file['bytes']} B)")
    for warning in entry["warnings"]:
        human(f"  [{name}] warning: {warning}")


def main() -> int:
    p = argparse.ArgumentParser(
        description="LiTunes extracted backup SQLite -> VCF/CSV/JSON/TXT/ICS/XML exporter (offline).",
        formatter_class=argparse.RawDescriptionHelpFormatter,
        epilog=(
            "Examples:\n"
            "  litunes_backup_export.py all ./backup_extracted ./exported\n"
            "  litunes_backup_export.py contacts ./backup_extracted ./exported\n"
            "  litunes_backup_export.py safari ./backup_extracted ./exported --json"
        ),
    )
    p.add_argument("category", choices=EXPORT_CATEGORIES, help="Category to export")
    p.add_argument("extracted_dir", help="Directory created by `litunes_backup.py extract`")
    p.add_argument("output_dir", help="Destination directory for exported readable files")
    p.add_argument("-j", "--json", action="store_true", help="Print one JSON manifest instead of human lines")
    args = p.parse_args()

    json_mode = bool(args.json)

    def human(*parts: Any) -> None:
        print(*parts, file=sys.stderr if json_mode else sys.stdout)

    manifest: dict[str, Any] = {
        "kind": args.category,
        "extracted_dir": str(Path(args.extracted_dir).expanduser().resolve()),
        "output_dir": str(Path(args.output_dir).expanduser().resolve()),
        "categories": [],
    }
    try:
        ext_dir = Path(args.extracted_dir).expanduser().resolve()
        out_dir = Path(args.output_dir).expanduser().resolve()

        selected = [c for c in EXPORT_CATEGORIES if c != "all"]
        if args.category != "all":
            selected = [args.category]

        if "contacts" in selected:
            _report_category(
                "contacts",
                export_contacts,
                _first_existing(ext_dir, ["contacts/AddressBook.sqlitedb"]),
                out_dir,
                manifest,
                human,
            )
        if "messages" in selected:
            _report_category(
                "messages",
                export_messages,
                _first_existing(ext_dir, ["messages/sms.db"]),
                out_dir,
                manifest,
                human,
            )
        if "calls" in selected:
            _report_category(
                "calls",
                export_calls,
                _first_existing(ext_dir, ["calls/CallHistory.storedata"]),
                out_dir,
                manifest,
                human,
            )
        if "notes" in selected:
            _report_category(
                "notes",
                export_notes,
                _first_existing(ext_dir, ["notes/NoteStore.sqlite"]),
                out_dir,
                manifest,
                human,
            )
        if "voicememos" in selected:
            _report_category(
                "voicememos",
                export_voicememos,
                _first_existing(ext_dir, ["voicememos/CloudRecordings.db"]),
                out_dir,
                manifest,
                human,
            )
        if "whatsapp" in selected:
            _report_category(
                "whatsapp",
                export_whatsapp,
                _first_existing(ext_dir, ["whatsapp/ChatStorage.sqlite"]),
                out_dir,
                manifest,
                human,
            )
        if "safari" in selected:
            _report_category(
                "safari",
                export_safari,
                _first_existing(ext_dir, ["safari-bookmarks/Bookmarks.db"]),
                out_dir,
                manifest,
                human,
            )
        if "safari-history" in selected:
            _report_category(
                "safari-history",
                export_safari_history,
                _first_existing(ext_dir, ["safari-history/History.db"]),
                out_dir,
                manifest,
                human,
            )
        if "safari-tabs" in selected:
            _report_category(
                "safari-tabs",
                export_safari_tabs,
                _first_existing(ext_dir, ["safari-tabs/SafariTabs.db"]),
                out_dir,
                manifest,
                human,
            )
        if "calendar" in selected:
            _report_category(
                "calendar",
                export_calendar,
                _first_existing(ext_dir, ["calendar/Calendar.sqlitedb"]),
                out_dir,
                manifest,
                human,
            )
        if "health" in selected:
            _report_category(
                "health",
                export_health,
                _first_existing(ext_dir, ["health/healthdb_secure.sqlite"]),
                out_dir,
                manifest,
                human,
            )
        if "journal" in selected:
            _report_category(
                "journal",
                export_journal,
                _first_existing(ext_dir, ["journal/Library/moments.sqlite"]),
                out_dir,
                manifest,
                human,
            )
        if "books-annotations" in selected:
            _report_dir_category(
                "books-annotations",
                export_books_annotations,
                ext_dir / "books-annotations",
                out_dir,
                manifest,
                human,
            )
        if "preview-documents" in selected:
            _report_dir_category(
                "preview-documents",
                export_preview_documents,
                ext_dir / "preview-documents",
                out_dir,
                manifest,
                human,
            )

        if json_mode:
            print(json.dumps(manifest, indent=2, ensure_ascii=False))
        else:
            human(f"Export complete -> {out_dir}")
        return 0
    except KeyboardInterrupt:
        print("\nCancelled.", file=sys.stderr)
        return 130
    except Exception as exc:  # noqa: BLE001 - CLI boundary
        if json_mode:
            print(
                json.dumps(
                    {"ok": False, "error": {"code": type(exc).__name__, "message": str(exc)}},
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
