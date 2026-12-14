#!/usr/bin/env python3
"""Offline regression tests for the backup extractor/exporter.

These build tiny synthetic SQLite fixtures, so they run without a device and
without a real backup:

    python3 -m unittest discover -s scripts -p 'test_*.py'
"""

from __future__ import annotations

import base64
import hashlib
import json
import plistlib
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent
EXTRACT = SCRIPTS / "litunes_backup.py"
EXPORT = SCRIPTS / "litunes_backup_export.py"


def _sqlite(path: Path, script: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    con = sqlite3.connect(path)
    con.executescript(script)
    con.commit()
    con.close()


def _build_extracted(root: Path) -> Path:
    ext = root / "extracted"

    _sqlite(
        ext / "safari-tabs" / "SafariTabs.db",
        """
        CREATE TABLE bookmarks (id INTEGER PRIMARY KEY, parent INTEGER, type INTEGER,
                                title TEXT, url TEXT, order_index INTEGER,
                                hidden INTEGER DEFAULT 0, deleted INTEGER DEFAULT 0,
                                last_modified REAL);
        CREATE TABLE windows_tab_groups (id INTEGER, active_tab_id INTEGER,
                                         tab_group_id INTEGER, window_id INTEGER);
        INSERT INTO bookmarks VALUES (0, NULL, 1, 'Root', '', 0, 0, 0, NULL);
        INSERT INTO bookmarks VALUES (4, NULL, 1, 'recentlyClosed', '', 0, 1, 0, NULL);
        INSERT INTO bookmarks VALUES (6, NULL, 1, 'Local', '', 0, 1, 0, NULL);
        INSERT INTO bookmarks VALUES (7, NULL, 1, 'Private', '', 0, 1, 0, NULL);
        INSERT INTO bookmarks VALUES (8, 6, 0, 'Example', 'https://example.com', 0, 0, 0, 818621079.0);
        INSERT INTO bookmarks VALUES (9, 7, 0, 'Apple', 'https://apple.com', 1, 0, 0, 818621080.0);
        INSERT INTO bookmarks VALUES (10, 4, 0, 'Closed', 'https://closed.example', 0, 0, 0, NULL);
        INSERT INTO windows_tab_groups VALUES (1, 8, 6, 1);
        """,
    )
    _sqlite(
        ext / "books-annotations" / "AEAnnotation_v10312011_1727_local.sqlite",
        """
        CREATE TABLE ZAEANNOTATION (
          Z_PK INTEGER, ZANNOTATIONTYPE INTEGER, ZANNOTATIONSTYLE INTEGER,
          ZANNOTATIONASSETID TEXT, ZANNOTATIONSELECTEDTEXT TEXT, ZANNOTATIONNOTE TEXT,
          ZANNOTATIONREPRESENTATIVETEXT TEXT, ZANNOTATIONCREATIONDATE REAL,
          ZANNOTATIONMODIFICATIONDATE REAL, ZANNOTATIONLOCATION TEXT, ZANNOTATIONUUID TEXT);
        INSERT INTO ZAEANNOTATION VALUES (1,2,1,'ASSET1','Kiemelt szoveg',NULL,'Kiemelt szoveg',818621103.8,818621105.8,'epubcfi(1)','UUID1');
        INSERT INTO ZAEANNOTATION VALUES (2,3,0,'ASSET1',NULL,NULL,NULL,818621079.1,818621110.0,'epubcfi(2)','UUID2');
        INSERT INTO ZAEANNOTATION VALUES (3,2,5,'ASSET2',NULL,'Sajat jegyzet','Repr',818621200.0,818621201.0,'epubcfi(3)','UUID3');
        """,
    )
    _sqlite(
        ext / "books-annotations" / "BKLibrary-1-091020131601.sqlite",
        """
        CREATE TABLE ZBKLIBRARYASSET (Z_PK INTEGER, ZTITLE TEXT, ZAUTHOR TEXT,
                                      ZREADINGPROGRESS REAL, ZCONTENTTYPE INTEGER,
                                      ZPATH TEXT, ZASSETID TEXT);
        INSERT INTO ZBKLIBRARYASSET VALUES (1,'A hollo szava','Wilbur Smith',0.1,1,'/books/a.epub','ASSET1');
        INSERT INTO ZBKLIBRARYASSET VALUES (2,'A halal fia','Rejto Jeno',0,1,'/books/b.epub','ASSET2');
        """,
    )
    _sqlite(
        ext / "contacts" / "AddressBook.sqlitedb",
        """
        CREATE TABLE ABPerson (ROWID INTEGER PRIMARY KEY, First TEXT, Middle TEXT,
                               Last TEXT, Organization TEXT, JobTitle TEXT, Note TEXT);
        CREATE TABLE ABMultiValue (record_id INTEGER, property INTEGER, value TEXT);
        INSERT INTO ABPerson VALUES (1,'Anna','','Kovacs','LiTunes','Tester','Jegyzet');
        INSERT INTO ABMultiValue VALUES (1,3,'+36 30 123 4567');
        INSERT INTO ABMultiValue VALUES (1,4,'anna@example.com');
        """,
    )
    # Real backups store the original photo (often HEIC) plus a JPEG preview.
    heic = b"\x00\x00\x00\x24ftypheix\x00\x00\x00\x00" + b"heic-payload"
    jpeg = b"\xff\xd8\xff\xe0" + b"jpeg-preview-payload" + b"\xff\xd9"
    _sqlite(
        ext / "contacts" / "AddressBookImages.sqlitedb",
        """
        CREATE TABLE ABFullSizeImage (ROWID INTEGER, record_id INTEGER,
                                      crop_x INTEGER, crop_y INTEGER,
                                      crop_width INTEGER, data BLOB);
        CREATE TABLE ABThumbnailImage (ROWID INTEGER, record_id INTEGER,
                                       format INTEGER, derived_from_format INTEGER,
                                       data BLOB);
        INSERT INTO ABFullSizeImage VALUES (1,1,0,0,0,NULL);
        INSERT INTO ABThumbnailImage VALUES (1,1,5,2,NULL);
        """,
    )
    con = sqlite3.connect(ext / "contacts" / "AddressBookImages.sqlitedb")
    con.execute("UPDATE ABFullSizeImage SET data=? WHERE ROWID=1", (heic,))
    con.execute("UPDATE ABThumbnailImage SET data=? WHERE ROWID=1", (jpeg,))
    con.commit()
    con.close()

    _sqlite(
        ext / "messages" / "sms.db",
        """
        CREATE TABLE handle (ROWID INTEGER PRIMARY KEY, id TEXT);
        CREATE TABLE chat (ROWID INTEGER PRIMARY KEY, chat_identifier TEXT);
        CREATE TABLE message (ROWID INTEGER PRIMARY KEY, text TEXT,
                              is_from_me INTEGER, service TEXT, date INTEGER,
                              handle_id INTEGER, is_read INTEGER,
                              date_read INTEGER, attributedBody BLOB);
        CREATE TABLE chat_message_join (chat_id INTEGER, message_id INTEGER);
        CREATE TABLE message_attachment_join (message_id INTEGER, attachment_id INTEGER);
        CREATE TABLE attachment (ROWID INTEGER PRIMARY KEY, filename TEXT,
                                 transfer_name TEXT, mime_type TEXT, uti TEXT,
                                 total_bytes INTEGER, is_outgoing INTEGER,
                                 transfer_state INTEGER);
        INSERT INTO handle VALUES (1,'+36301234567');
        INSERT INTO chat VALUES (1,'+36301234567');
        INSERT INTO message (ROWID,text,is_from_me,service,date,handle_id,is_read,date_read)
            VALUES (1,'Szia, itt egy foto',0,'SMS',818621000000000000,1,0,NULL);
        INSERT INTO message (ROWID,text,is_from_me,service,date,handle_id,is_read,date_read)
            VALUES (2,NULL,1,'iMessage',818621010000000000,NULL,1,818621020000000000);
        INSERT INTO chat_message_join VALUES (1,1);
        INSERT INTO chat_message_join VALUES (1,2);
        INSERT INTO attachment VALUES
            (1,'~/Library/SMS/Attachments/ab/cd/IMG_0001.jpg','IMG_0001.jpg',
             'image/jpeg','public.jpeg',5,0,5);
        INSERT INTO message_attachment_join VALUES (2,1);
        """,
    )
    attributed = (
        b"\x04\x0bstreamtyped\x81\xe8\x03\x84\x01@\x84\x84"
        b"\x84\x19NSMutableAttributedString\x00\x85\x92\x84\x84"
        b"\x84\x0fNSMutableString\x01\x84\x84\x08NSString\x01"
        b"\x95\x84\x01\x2b" + bytes([len(b"Attributed body text")]) + b"Attributed body text"
        b"\x86\x84\x02iI\x01\x0a\x92"
    )
    con = sqlite3.connect(ext / "messages" / "sms.db")
    con.execute(
        """
        INSERT INTO message (ROWID,text,is_from_me,service,date,handle_id,is_read,date_read,attributedBody)
        VALUES (3,NULL,0,'SMS',818621030000000000,1,1,818621040000000000,?)
        """,
        (attributed,),
    )
    con.execute("INSERT INTO chat_message_join VALUES (1,3)")
    con.commit()
    con.close()
    attachment_dir = ext / "messages" / "Attachments" / "ab" / "cd"
    attachment_dir.mkdir(parents=True, exist_ok=True)
    (attachment_dir / "IMG_0001.jpg").write_bytes(b"\xff\xd8\xff\xe0real-attachment\xff\xd9")

    # NoteStore with one text note and two media attachments (image + audio).
    _sqlite(
        ext / "notes" / "NoteStore.sqlite",
        """
        CREATE TABLE ZICCLOUDSYNCINGOBJECT (
          Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, ZTITLE1 TEXT, ZSNIPPET TEXT,
          ZMODIFICATIONDATE1 REAL, ZIDENTIFIER TEXT, ZTYPEUTI TEXT,
          ZFILESIZE INTEGER, ZMEDIA INTEGER, ZNOTE INTEGER);
        CREATE TABLE ZICNOTEDATA (Z_PK INTEGER PRIMARY KEY, ZNOTE INTEGER, ZDATA BLOB);
        INSERT INTO ZICCLOUDSYNCINGOBJECT VALUES
          (10,12,'Jegyzet','Szia',818621000.0,'NOTE-10',NULL,NULL,NULL,NULL);
        INSERT INTO ZICCLOUDSYNCINGOBJECT VALUES
          (12,5,NULL,NULL,NULL,'ATT-IMG','public.jpeg',11,13,10);
        INSERT INTO ZICCLOUDSYNCINGOBJECT VALUES
          (13,11,NULL,NULL,NULL,'MEDIA-IMG',NULL,NULL,NULL,NULL);
        INSERT INTO ZICCLOUDSYNCINGOBJECT VALUES
          (18,5,NULL,NULL,NULL,'ATT-AUD','com.apple.m4a-audio',7,23,10);
        INSERT INTO ZICCLOUDSYNCINGOBJECT VALUES
          (23,11,NULL,NULL,NULL,'MEDIA-AUD',NULL,NULL,NULL,NULL);
        INSERT INTO ZICNOTEDATA VALUES (1,10,NULL);
        """,
    )
    notes_media = ext / "notes" / "Accounts" / "ACC" / "Media"
    img_dir = notes_media / "MEDIA-IMG" / "1"
    img_dir.mkdir(parents=True, exist_ok=True)
    (img_dir / "photo.jpg").write_bytes(b"\xff\xd8\xff\xe0note-image\xff\xd9")
    aud_dir = notes_media / "MEDIA-AUD" / "1"
    aud_dir.mkdir(parents=True, exist_ok=True)
    (aud_dir / "sound.m4a").write_bytes(b"m4a-note-audio")

    # Calendar: a yearly recurring event (3rd Sunday of June) with a relative
    # alarm, URL, note, attendee, an excluded occurrence and a file attachment.
    _sqlite(
        ext / "calendar" / "Calendar.sqlitedb",
        """
        CREATE TABLE Calendar (ROWID INTEGER PRIMARY KEY, title TEXT);
        CREATE TABLE Location (ROWID INTEGER PRIMARY KEY, title TEXT, address TEXT);
        CREATE TABLE CalendarItem (
          ROWID INTEGER PRIMARY KEY, summary TEXT, location_id INTEGER,
          description TEXT, start_date REAL, end_date REAL, all_day INTEGER,
          calendar_id INTEGER, url TEXT, conference_url TEXT, UUID TEXT);
        CREATE TABLE Recurrence (
          ROWID INTEGER PRIMARY KEY, frequency INTEGER, interval INTEGER,
          week_start INTEGER, count INTEGER, cached_end_date REAL,
          cached_end_date_tz TEXT, end_date REAL, specifier TEXT,
          by_month_months INTEGER, owner_id INTEGER, external_id TEXT,
          external_mod_tag TEXT, external_id_tag TEXT, external_rep BLOB, UUID TEXT);
        CREATE TABLE Alarm (
          ROWID INTEGER PRIMARY KEY, trigger_date REAL, trigger_interval INTEGER,
          type INTEGER, calendaritem_owner_id INTEGER, calendar_owner_id INTEGER,
          external_mod_tag TEXT, external_id_tag TEXT, external_rep BLOB,
          UUID TEXT, proximity INTEGER, disabled INTEGER, location_id INTEGER,
          acknowledgedDate REAL, default_alarm INTEGER, orig_alarm_id INTEGER,
          email_address TEXT, bookmark BLOB, has_long_interval INTEGER);
        CREATE TABLE Attachment (
          ROWID INTEGER PRIMARY KEY, owner_id INTEGER, external_rep BLOB, file_id INTEGER);
        CREATE TABLE AttachmentFile (
          ROWID INTEGER PRIMARY KEY, external_id TEXT, external_mod_tag TEXT,
          url TEXT, UUID TEXT, format TEXT, flags INTEGER, filename TEXT,
          local_path TEXT, file_size INTEGER, store_id INTEGER,
          download_start REAL, download_tries INTEGER);
        CREATE TABLE Participant (
          ROWID INTEGER PRIMARY KEY, entity_type INTEGER, type INTEGER,
          status INTEGER, pending_status INTEGER, role INTEGER, identity_id INTEGER,
          owner_id INTEGER, external_rep BLOB, UUID TEXT, email TEXT,
          phone_number TEXT, is_self INTEGER, comment TEXT, schedule_agent INTEGER,
          flags INTEGER, last_modified REAL, proposed_start_date REAL,
          invited_by TEXT, proposed_start_date_status INTEGER,
          schedule_status INTEGER, schedule_force_send INTEGER,
          comment_last_modified REAL);
        CREATE TABLE ExceptionDate (
          ROWID INTEGER PRIMARY KEY, owner_id INTEGER, date REAL, sync_order INTEGER);

        INSERT INTO Calendar VALUES (1, 'Szemelyes');
        INSERT INTO Location VALUES (1, 'Budapest', 'Fo utca 1.');
        INSERT INTO CalendarItem VALUES
          (1, 'Nyari talalkozo', 1, 'Hozz jegyzetet', 
           strftime('%s','2024-06-16 10:00:00') - 978307200,
           strftime('%s','2024-06-16 11:00:00') - 978307200,
           0, 1, 'https://example.com/event', 'https://meet.example.com/room', 'EVENT-UUID-1');
        INSERT INTO Recurrence VALUES
          (1, 4, 1, 7, 3, strftime('%s','2026-06-21 10:00:00') - 978307200,
           'Europe/Berlin', NULL, 'D=+3SU;O=6', 0, 1, '', '', '', NULL, 'REC-UUID-1');
        INSERT INTO Alarm VALUES
          (1, NULL, -300, 0, 1, -1, '', '', NULL, 'ALARM-UUID-1', 0, 0, 0,
           NULL, 0, 0, '', NULL, 0);
        INSERT INTO Attachment VALUES (1, 1, NULL, 1);
        INSERT INTO AttachmentFile VALUES
          (1, '', '', '', 'ATT-UUID-1', 'public.plain-text', 0, 'note.txt',
           'Attachments/ATT-UUID-1/README.txt', 11, 5, NULL, 0);
        INSERT INTO Participant VALUES
          (1, 0, 0, 2, 0, 1, 0, 1, NULL, 'PART-UUID-1', 'anna@example.com',
           '+36301234567', 0, '', 0, 0, NULL, NULL, '', 0, 0, 0, NULL);
        INSERT INTO ExceptionDate VALUES
          (1, 1, strftime('%s','2025-06-15 10:00:00') - 978307200, 0);
        """,
    )
    attachment = ext / "calendar" / "Attachments" / "ATT-UUID-1" / "README.txt"
    attachment.parent.mkdir(parents=True, exist_ok=True)
    attachment.write_bytes(b"hello world")

    p_pdf = ext / "preview-documents" / "iCloudDrive" / "Scanned.pdf"
    p_pdf.parent.mkdir(parents=True, exist_ok=True)
    p_pdf.write_bytes(b"%PDF-1.4 sample")
    p_png = ext / "preview-documents" / "Preview" / "Untitled.png"
    p_png.parent.mkdir(parents=True, exist_ok=True)
    p_png.write_bytes(b"\x89PNG\r\n\x1a\nfake")
    return ext


def _run(*args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, *map(str, args)],
        capture_output=True,
        text=True,
        check=False,
    )


class ExporterTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp(prefix="litunes-export-test-"))
        self.ext = _build_extracted(self.tmp)
        self.out = self.tmp / "out"

    def tearDown(self) -> None:
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_new_categories_export(self) -> None:
        result = _run(EXPORT, "all", self.ext, self.out, "--json")
        self.assertEqual(result.returncode, 0, result.stderr or result.stdout)
        manifest = json.loads(result.stdout)
        by_name = {c["name"]: c for c in manifest["categories"]}
        for name in ("safari-tabs", "books-annotations", "preview-documents"):
            self.assertTrue(by_name[name]["files"], name)
        p_idx = json.loads((self.out / "preview-documents" / "index.json").read_text())
        self.assertEqual(len(p_idx), 2)
        self.assertTrue((self.out / "preview-documents" / "iCloudDrive" / "Scanned.pdf").exists())
        self.assertTrue((self.out / "preview-documents" / "Preview" / "Untitled.png").exists())
        self.assertTrue((self.out / "preview-documents" / "index.csv").exists())

        tabs = json.loads((self.out / "safari-tabs" / "tabs.json").read_text())
        self.assertEqual(len(tabs), 2)
        self.assertEqual(tabs[0]["tab_group"], "Local")
        self.assertTrue(tabs[0]["active"])
        self.assertFalse(tabs[0]["private"])
        self.assertEqual(tabs[1]["tab_group"], "Private")
        self.assertTrue(tabs[1]["private"])
        self.assertNotIn("Closed", [tab["title"] for tab in tabs])

        annotations = json.loads(
            (self.out / "books-annotations" / "annotations.json").read_text()
        )
        self.assertEqual(annotations["count"], 3)
        self.assertEqual(annotations["annotations"][0]["kind"], "highlight")
        self.assertEqual(annotations["annotations"][0]["book_title"], "A hollo szava")
        self.assertEqual(annotations["annotations"][2]["kind"], "note")
        self.assertTrue((self.out / "books-annotations" / "library.csv").exists())
        self.assertTrue((self.out / "books-annotations" / "highlights.md").exists())

        contacts = json.loads(result.stdout)
        contact_cat = next(c for c in contacts["categories"] if c["name"] == "contacts")
        self.assertFalse(contact_cat["warnings"])
        photo = self.out / "contacts" / "photos" / "1.heic"
        self.assertTrue(photo.exists())
        self.assertEqual(photo.read_bytes()[:12], b"\x00\x00\x00\x24ftypheix")
        vcf = (self.out / "contacts" / "contacts.vcf").read_text()
        self.assertIn("X-LITUNES-PHOTO:photos/1.heic", vcf)
        self.assertIn("PHOTO;ENCODING=b;TYPE=JPEG:", vcf)
        unfolded = vcf.replace("\n ", "")
        photo_line = next(
            line for line in unfolded.splitlines() if line.startswith("PHOTO;")
        )
        embedded = base64.b64decode(photo_line.split(":", 1)[1])
        self.assertTrue(embedded.startswith(b"\xff\xd8\xff"))
        self.assertIn("photos/1.heic", (self.out / "contacts" / "contacts.csv").read_text())

        messages = json.loads((self.out / "messages" / "messages.json").read_text())
        self.assertEqual(len(messages), 3)
        with_attachment = next(m for m in messages if m["attachments"])
        self.assertEqual(with_attachment["id"], 2)
        self.assertEqual(with_attachment["attachments"][0]["name"], "IMG_0001.jpg")
        self.assertEqual(with_attachment["attachments"][0]["mime_type"], "image/jpeg")
        self.assertEqual(with_attachment["attachments"][0]["exported_path"],
                         "attachments/2-1-IMG_0001.jpg")
        self.assertFalse(with_attachment["attachments"][0]["missing"])
        exported = self.out / "messages" / "attachments" / "2-1-IMG_0001.jpg"
        self.assertTrue(exported.exists())
        self.assertEqual(exported.read_bytes(), b"\xff\xd8\xff\xe0real-attachment\xff\xd9")
        self.assertTrue((self.out / "messages" / "attachments.csv").exists())

        incoming = next(m for m in messages if m["id"] == 1)
        self.assertFalse(incoming["is_read"])
        self.assertEqual(incoming["date_read"], "")
        decoded = next(m for m in messages if m["id"] == 3)
        self.assertEqual(decoded["text"], "Attributed body text")
        self.assertEqual(decoded["text_source"], "attributedBody")
        self.assertTrue(decoded["is_read"])
        self.assertTrue((self.out / "messages" / "messages.csv").exists())
        messages_txt = (self.out / "messages" / "messages.txt").read_text()
        self.assertIn("[unread]", messages_txt)
        self.assertEqual(messages_txt.count("[unread]"), 1)
        messages_csv = (self.out / "messages" / "messages.csv").read_text()
        self.assertIn("is_read", messages_csv)
        self.assertIn("2026-12-10", messages_csv)

    def test_notes_media_export(self) -> None:
        result = _run(EXPORT, "notes", self.ext, self.out, "--json")
        self.assertEqual(result.returncode, 0, result.stderr or result.stdout)
        notes = json.loads((self.out / "notes" / "notes.json").read_text())
        self.assertEqual(len(notes), 1)
        self.assertEqual(notes[0]["title"], "Jegyzet")
        self.assertEqual(notes[0]["body"], "Szia")
        atts = notes[0]["attachments"]
        self.assertEqual(len(atts), 2)
        self.assertEqual(sorted(a["filename"] for a in atts), ["photo.jpg", "sound.m4a"])
        self.assertEqual(
            sorted(a["uti"] for a in atts),
            ["com.apple.m4a-audio", "public.jpeg"],
        )
        for att in atts:
            self.assertTrue(Path(att["path"]).is_file(), att)
            self.assertTrue(att["relative_path"].startswith("attachments/"))

    def test_calendar_recurrence_alarms_and_attachments(self) -> None:
        result = _run(EXPORT, "calendar", self.ext, self.out, "--json")
        self.assertEqual(result.returncode, 0, result.stderr or result.stdout)

        events = json.loads((self.out / "calendar" / "events.json").read_text())
        self.assertEqual(events["count"], 1)
        event = events["events"][0]
        self.assertEqual(event["summary"], "Nyari talalkozo")
        self.assertEqual(event["url"], "https://example.com/event")
        self.assertEqual(event["description"], "Hozz jegyzetet")
        self.assertEqual(
            event["recurrence"][0]["rrule"],
            "FREQ=YEARLY;COUNT=3;BYDAY=3SU;BYMONTH=6",
        )
        self.assertEqual(event["alarms"][0]["action"], "DISPLAY")
        self.assertEqual(event["alarms"][0]["relative_seconds"], -300)
        self.assertEqual(event["alarms"][0]["trigger"], "-PT5M")
        self.assertEqual(event["attendees"][0]["email"], "anna@example.com")
        attachment = event["attachments"][0]
        self.assertEqual(attachment["filename"], "note.txt")
        self.assertFalse(attachment["missing"])
        self.assertEqual(attachment["exported_path"], "attachments/1-note.txt")
        self.assertEqual(
            (self.out / "calendar" / attachment["exported_path"]).read_bytes(),
            b"hello world",
        )

        ics = (self.out / "calendar" / "calendar.ics").read_text()
        self.assertIn("RRULE:FREQ=YEARLY;COUNT=3;BYDAY=3SU;BYMONTH=6", ics)
        self.assertIn("BEGIN:VALARM", ics)
        self.assertIn("TRIGGER:-PT5M", ics)
        self.assertIn("ACTION:DISPLAY", ics)
        self.assertIn("EXDATE:20250615T100000Z", ics)
        self.assertIn("ATTENDEE;CN=anna@example.com;PARTSTAT=ACCEPTED;ROLE=REQ-PARTICIPANT:mailto:anna@example.com", ics)
        self.assertIn('ATTACH;FILENAME="note.txt":attachments/1-note.txt', ics)
        self.assertIn("URL:https://example.com/event", ics)

        csv_text = (self.out / "calendar" / "events.csv").read_text()
        self.assertIn("recurrence", csv_text)
        self.assertIn("alarms", csv_text)
        self.assertIn("attachments", csv_text)
        self.assertIn("attendees", csv_text)

    def test_legacy_safari_tabs_schema(self) -> None:
        ext = self.tmp / "legacy"
        _sqlite(
            ext / "safari-tabs" / "SafariTabs.db",
            """
            CREATE TABLE tab_groups (uuid TEXT, title TEXT);
            CREATE TABLE tabs (id INTEGER, title TEXT, url TEXT, user_visible_url TEXT,
                               order_index INTEGER, tab_group_uuid TEXT, is_private INTEGER,
                               last_viewed_time REAL);
            INSERT INTO tab_groups VALUES ('g1', 'LiTunes teszt');
            INSERT INTO tabs VALUES (1, 'Example', 'https://example.com', 'example.com', 0, 'g1', 0, 818621079.0);
            """,
        )
        out = self.tmp / "legacy-out"
        result = _run(EXPORT, "safari-tabs", ext, out, "--json")
        self.assertEqual(result.returncode, 0, result.stderr or result.stdout)
        tabs = json.loads((out / "safari-tabs" / "tabs.json").read_text())
        self.assertEqual(len(tabs), 1)
        self.assertEqual(tabs[0]["tab_group"], "LiTunes teszt")
        self.assertTrue(tabs[0]["last_viewed_at"].startswith("2026-"))


class ExtractorTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp(prefix="litunes-extract-test-"))
        self.bkp = self.tmp / "00008130-TEST"
        self.out = self.tmp / "out"
        self.bkp.mkdir(parents=True)
        (self.bkp / "Manifest.plist").write_bytes(plistlib.dumps({"IsEncrypted": False}))
        con = sqlite3.connect(self.bkp / "Manifest.db")
        con.execute(
            "CREATE TABLE Files (fileID TEXT PRIMARY KEY, domain TEXT, relativePath TEXT, file BLOB, flags INTEGER)"
        )
        files = {
            ("AppDomain-com.apple.iBooks", "Documents/storeFiles/AEAnnotation_v1_local.sqlite"): b"a",
            ("AppDomain-com.apple.iBooks", "Documents/storeFiles/AEAnnotation_v1_local.sqlite-wal"): b"w",
            ("AppDomain-com.apple.iBooks", "Documents/BKLibrary/BKLibrary-1-091020131601.sqlite"): b"b",
            ("HomeDomain", "Library/Safari/SafariTabs.db"): b"t",
            ("HomeDomain", "Library/SMS/sms.db"): b"sms",
            (
                "HomeDomain",
                "Library/SMS/Attachments/ab/cd/IMG_0001.jpg",
            ): b"attachment-one",
            (
                "MediaDomain",
                "Library/SMS/Attachments/ef/01/IMG_0002.jpg",
            ): b"attachment-two",
            ("HomeDomain", "Library/AddressBook/AddressBook.sqlitedb"): b"ab",
            (
                "HomeDomain",
                "Library/AddressBook/AddressBookImages.sqlitedb",
            ): b"abimg",
        }
        for (domain, rel), payload in files.items():
            fid = hashlib.sha1(f"{domain}:{rel}".encode()).hexdigest()
            obj = self.bkp / fid[:2] / fid
            obj.parent.mkdir(parents=True, exist_ok=True)
            obj.write_bytes(payload)
            con.execute(
                "INSERT INTO Files VALUES (?, ?, ?, ?, 1)",
                (fid, domain, rel, plistlib.dumps({})),
            )
        con.commit()
        con.close()

    def tearDown(self) -> None:
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_new_categories_extract(self) -> None:
        result = _run(EXTRACT, "extract", self.bkp, self.out, "-c", "all", "--json")
        self.assertEqual(result.returncode, 0, result.stderr or result.stdout)
        manifest = json.loads(result.stdout)
        by_name = {c["name"]: c for c in manifest["categories"]}
        for name in ("books-annotations", "safari-tabs"):
            self.assertTrue(by_name[name]["present"], by_name[name])

        # SMS attachments keep their `Library/SMS/`-relative layout under
        # `messages/`, both from HomeDomain and MediaDomain.
        self.assertTrue(
            (self.out / "messages" / "Attachments" / "ab" / "cd" / "IMG_0001.jpg").exists()
        )
        self.assertTrue(
            (self.out / "messages" / "Attachments" / "ef" / "01" / "IMG_0002.jpg").exists()
        )
        self.assertTrue((self.out / "contacts" / "AddressBookImages.sqlitedb").exists())

        # The `-wal`/`-shm` siblings are asserted through the manifest: the
        # extractor probes each database with SQLite, and SQLite may drop an
        # invalid WAL (the fixture payload is not a real database).
        extracted = {
            f["relative_path"]
            for category in manifest["categories"]
            for f in category["files"]
        }
        expected = {
            "books-annotations/AEAnnotation_v1_local.sqlite",
            "books-annotations/AEAnnotation_v1_local.sqlite-wal",
            "books-annotations/BKLibrary-1-091020131601.sqlite",
            "safari-tabs/SafariTabs.db",
        }
        self.assertEqual(expected - extracted, set())
        for rel in (
            "books-annotations/AEAnnotation_v1_local.sqlite",
            "books-annotations/BKLibrary-1-091020131601.sqlite",
            "safari-tabs/SafariTabs.db",
        ):
            self.assertTrue((self.out / rel).exists(), rel)


class JournalAssetsTests(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def test_journal_exports_photo_location_and_reflection_assets(self) -> None:
        db = self.root / "moments.sqlite"
        att_file = self.root / "Attachments" / "EFFB9113" / "85245F43_resized.heic"
        att_file.parent.mkdir(parents=True, exist_ok=True)
        att_file.write_bytes(b"fake-heic-bytes")

        con = sqlite3.connect(db)
        con.executescript(
            """
            CREATE TABLE ZJOURNALENTRYMO (
                Z_PK INTEGER PRIMARY KEY,
                ZTITLE TEXT,
                ZTEXT TEXT,
                ZENTRYDATE REAL,
                ZFLAGGED INTEGER,
                ZISDRAFT INTEGER,
                ZRECENTLYDELETED INTEGER
            );
            CREATE TABLE ZJOURNALENTRYASSETMO (
                Z_PK INTEGER PRIMARY KEY,
                ZENTRY INTEGER,
                ZASSETTYPE TEXT,
                ZCONTENTTYPE TEXT,
                ZFILEATTACHMENT TEXT,
                ZASSETMETADATA BLOB,
                ZTITLE TEXT
            );
            CREATE TABLE ZJOURNALENTRYASSETFILEATTACHMENTMO (
                Z_PK INTEGER PRIMARY KEY,
                ZASSET INTEGER,
                ZFILEPATH TEXT,
                ZNAME TEXT
            );
            """
        )
        con.execute(
            "INSERT INTO ZJOURNALENTRYMO VALUES (1, 'Trip', 'Great day!', 790000000.0, 1, 0, 0)"
        )
        photo_meta = b"\x01" + json.dumps(
            {
                "lat": 49.4374355,
                "lon": 7.7660707,
                "placeName": "Kaiserslautern",
            }
        ).encode("utf-8")
        map_meta = b"\x01" + json.dumps(
            {
                "places": [
                    {
                        "lat": 49.437489,
                        "lon": 7.76546,
                        "placeName": "Bella",
                        "typeOfPlace": "Vacation",
                    }
                ]
            }
        ).encode("utf-8")
        refl_meta = b"\x01" + json.dumps(
            {"prompt": r"{\rtf1\ansi What made you smile today?}"}
        ).encode("utf-8")
        con.execute(
            "INSERT INTO ZJOURNALENTRYASSETMO VALUES (10, 1, 'photo', 'public.heic', NULL, ?, NULL)",
            (photo_meta,),
        )
        con.execute(
            "INSERT INTO ZJOURNALENTRYASSETFILEATTACHMENTMO VALUES (100, 10, 'Library/Attachments/EFFB9113/85245F43_resized.heic', '85245F43_resized.heic')"
        )
        con.execute(
            "INSERT INTO ZJOURNALENTRYASSETMO VALUES (11, 1, 'multiPinMap', NULL, NULL, ?, NULL)",
            (map_meta,),
        )
        con.execute(
            "INSERT INTO ZJOURNALENTRYASSETMO VALUES (12, 1, 'reflection', NULL, NULL, ?, NULL)",
            (refl_meta,),
        )
        con.commit()
        con.close()

        if str(SCRIPTS) not in sys.path:
            sys.path.insert(0, str(SCRIPTS))
        import litunes_backup_export as export_mod

        out_dir = self.root / "out"
        count, warnings, _files = export_mod.export_journal(db, out_dir)
        self.assertEqual(count, 1)
        self.assertTrue((out_dir / "attachments" / "EFFB9113" / "85245F43_resized.heic").is_file())
        data = json.loads((out_dir / "journal.json").read_text(encoding="utf-8"))
        self.assertEqual(len(data), 1)
        assets = data[0]["assets"]
        self.assertEqual(len(assets), 3)
        self.assertEqual(assets[0]["files"][0]["exported_path"], "attachments/EFFB9113/85245F43_resized.heic")
        self.assertEqual(assets[0]["locations"][0]["place_name"], "Kaiserslautern")
        self.assertEqual(assets[1]["locations"][0]["type_of_place"], "Vacation")
        self.assertIn("What made you smile today?", assets[2]["reflection"])
        md = (out_dir / "journal.md").read_text(encoding="utf-8")
        self.assertIn("![85245F43_resized.heic](attachments/EFFB9113/85245F43_resized.heic)", md)
        self.assertIn("Kaiserslautern", md)
        self.assertIn("What made you smile today?", md)

    def test_safe_dest_rejects_path_traversal(self) -> None:
        if str(SCRIPTS) not in sys.path:
            sys.path.insert(0, str(SCRIPTS))
        import litunes_backup as backup_mod

        base = self.root / "extract_out"
        base.mkdir(parents=True, exist_ok=True)
        self.assertIsNone(backup_mod._safe_dest(base, "../escape.txt"))
        self.assertIsNone(backup_mod._safe_dest(base, "/etc/passwd"))
        self.assertIsNone(backup_mod._safe_dest(base, "a/../../escape.txt"))
        self.assertIsNone(backup_mod._safe_dest(base, r"..\escape.txt"))
        ok = backup_mod._safe_dest(base, "Library/Attachments/photo.heic")
        self.assertEqual(ok, base / "Library" / "Attachments" / "photo.heic")

    def test_whatsapp_exports_media_attachments_and_filters_empty_rows(self) -> None:
        if str(SCRIPTS) not in sys.path:
            sys.path.insert(0, str(SCRIPTS))
        import litunes_backup_export as export_mod

        wa_dir = self.root / "whatsapp"
        media_dir = wa_dir / "Media" / "123@s.whatsapp.net" / "a" / "b"
        media_dir.mkdir(parents=True, exist_ok=True)
        (media_dir / "photo.jpg").write_bytes(b"\xff\xd8\xff\xe0FAKEJPG")
        (media_dir / "voice.opus").write_bytes(b"OggSFAKEOPUS")

        db_path = wa_dir / "ChatStorage.sqlite"
        con = sqlite3.connect(db_path)
        con.executescript(
            """
            CREATE TABLE ZWACHATSESSION (
                Z_PK INTEGER PRIMARY KEY, ZCONTACTJID TEXT, ZPARTNERNAME TEXT,
                ZLASTMESSAGEDATE REAL, ZARCHIVED INTEGER, ZMESSAGECOUNTER INTEGER
            );
            CREATE TABLE ZWAMEDIAITEM (
                Z_PK INTEGER PRIMARY KEY, ZMEDIALOCALPATH TEXT, ZMEDIAURL TEXT,
                ZMIMETYPE TEXT, ZTITLE TEXT, ZFILESIZE INTEGER
            );
            CREATE TABLE ZWAMESSAGE (
                Z_PK INTEGER PRIMARY KEY, ZISFROMME INTEGER, ZTEXT TEXT,
                ZMESSAGEDATE REAL, ZFROMJID TEXT, ZTOJID TEXT,
                ZCHATSESSION INTEGER, ZMEDIAITEM INTEGER
            );
            INSERT INTO ZWACHATSESSION VALUES (1, '123@s.whatsapp.net', 'Test Chat', 787000000.0, 0, 3);
            INSERT INTO ZWAMEDIAITEM VALUES (1, '', '', '', '', 0);
            INSERT INTO ZWAMEDIAITEM VALUES (2, 'Media/123@s.whatsapp.net/a/b/photo.jpg', 'https://example/p', 'image/jpeg', '', 11);
            INSERT INTO ZWAMEDIAITEM VALUES (3, 'Media/123@s.whatsapp.net/a/b/voice.opus', 'https://example/v', 'audio/ogg', '', 12);
            INSERT INTO ZWAMESSAGE VALUES (10, 1, 'Plain text', 787000001.0, 'me', '123', 1, 1);
            INSERT INTO ZWAMESSAGE VALUES (11, 1, '', 787000002.0, 'me', '123', 1, 2);
            INSERT INTO ZWAMESSAGE VALUES (12, 1, '', 787000003.0, 'me', '123', 1, 3);
            """
        )
        con.close()

        out_dir = self.root / "whatsapp_out"
        count, warnings, _files = export_mod.export_whatsapp(db_path, out_dir)
        self.assertEqual(count, 3)
        self.assertTrue(any("copied 2 attachment(s)" in w for w in warnings))
        self.assertEqual((out_dir / "attachments" / "2_photo.jpg").read_bytes(), b"\xff\xd8\xff\xe0FAKEJPG")
        self.assertEqual((out_dir / "attachments" / "3_voice.opus").read_bytes(), b"OggSFAKEOPUS")

        media_lines = (out_dir / "media.csv").read_text(encoding="utf-8").strip().splitlines()
        # Header + 2 real media rows (empty placeholder row 1 filtered out)
        self.assertEqual(len(media_lines), 3)
        self.assertIn("attachments/2_photo.jpg", media_lines[1])
        self.assertIn("attachments/3_voice.opus", media_lines[2])

        msgs = json.loads((out_dir / "messages.json").read_text(encoding="utf-8"))
        self.assertNotIn("attachment", msgs[0])
        self.assertEqual(msgs[1]["attachment"], "attachments/2_photo.jpg")
        self.assertEqual(msgs[2]["attachment"], "attachments/3_voice.opus")


if __name__ == "__main__":
    unittest.main()
