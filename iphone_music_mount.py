#!/usr/bin/env python3
"""
LiTunes - Virtual iPhone Media Drive (`ifuse` + `MediaLibrary.sqlitedb` + AFC)

Mounts the iPhone's AFC filesystem via `ifuse` and builds a clean, read-only
symlink tree organized by category so Linux players (`mpv`, `VLC`) and file
managers can browse and stream all media directly over USB without copying:
  - `Music/`        (`MediaLibrary.sqlitedb` `media_type = 8`)
  - `Audiobooks/`   (`MediaLibrary.sqlitedb` `media_type = 2`)
  - `Podcasts/`     (`MediaLibrary.sqlitedb` `media_type = 4`)
  - `Movies/`       (`MediaLibrary.sqlitedb` `media_type IN (32, 2048)`)
  - `Ringtones/`    (`/iTunes_Control/iTunes/Ringtones.plist`)
  - `Books/`        (`/Books/Books.plist`, PDF files & EPUB bundles)
  - `Camera/`       (`/DCIM/*`)
  - `SyncedPhotos/` (`/PhotoData/Sync/*`)
  - `VoiceMemos/`   (`/Recordings/*.m4a`)

Requirements:
  - `ifuse` and `fusermount3` (or `fusermount` / `umount`)
  - Paired and trusted iOS device (`idevicepair validate`)

Examples:
  ./iphone_music_mount.py
  ./iphone_music_mount.py --music-only --out-dir /tmp/iphone-music
  ./iphone_music_mount.py --afc-mount /tmp/afc --out-dir /tmp/iphone-media
  ./iphone_music_mount.py --unmount
"""

from __future__ import annotations

import argparse
import os
import plistlib
import shutil
import sqlite3
import subprocess
import sys

AFC_MNT = os.environ.get("IPHONE_AFC_MNT", "/tmp/iphone-afc")
MEDIA_DIR = os.environ.get("IPHONE_MEDIA_DIR") or os.environ.get("IPHONE_MUSIC_DIR", "/tmp/iphone_media")

MEDIA_TYPES = {
    8: "Music",
    2: "Audiobooks",
    4: "Podcasts",
    2048: "Movies",
    32: "Movies",
}


def safe_name(s: str) -> str:
    return (s or "").replace("/", "_").replace("\0", "").strip() or "Unknown"


def _unique_symlink(src: str, dst: str) -> bool:
    if not os.path.exists(src):
        return False
    os.makedirs(os.path.dirname(dst), exist_ok=True)
    target = dst
    if os.path.lexists(target):
        stem, ext = os.path.splitext(dst)
        src_stem = os.path.splitext(os.path.basename(src))[0]
        target = f"{stem}_{src_stem}{ext}"
        if os.path.lexists(target):
            return False
    os.symlink(src, target)
    return True


def _mount_ringtones(afc_mount: str, out_dir: str) -> int:
    plist_path = os.path.join(afc_mount, "iTunes_Control", "iTunes", "Ringtones.plist")
    if not os.path.isfile(plist_path):
        return 0
    try:
        with open(plist_path, "rb") as f:
            data = plistlib.load(f)
    except Exception:
        return 0
    ringtones = data.get("Ringtones") if isinstance(data, dict) else None
    if not isinstance(ringtones, dict):
        return 0
    count = 0
    for filename, meta in ringtones.items():
        if not isinstance(meta, dict):
            continue
        title = safe_name(str(meta.get("Name") or os.path.splitext(filename)[0]))
        ext = os.path.splitext(filename)[1] or ".m4r"
        src = os.path.join(afc_mount, "iTunes_Control", "Ringtones", filename)
        dst = os.path.join(out_dir, "Ringtones", f"{title}{ext}")
        if _unique_symlink(src, dst):
            count += 1
    return count


def _mount_books(afc_mount: str, out_dir: str) -> int:
    plist_path = os.path.join(afc_mount, "Books", "Books.plist")
    if not os.path.isfile(plist_path):
        return 0
    try:
        with open(plist_path, "rb") as f:
            data = plistlib.load(f)
    except Exception:
        return 0
    books = data.get("Books") if isinstance(data, dict) else None
    if not isinstance(books, list):
        return 0
    count = 0
    for entry in books:
        if not isinstance(entry, dict):
            continue
        rel = str(entry.get("Path") or "").lstrip("/")
        if not rel:
            continue
        author = safe_name(str(entry.get("Artist") or "Unknown Author"))
        name = safe_name(str(entry.get("Name") or os.path.basename(rel)))
        ext = str(entry.get("Extension") or "").lstrip(".")
        suffix = f".{ext}" if ext and not name.lower().endswith(f".{ext.lower()}") else ""
        src = os.path.join(afc_mount, "Books", rel)
        if not os.path.exists(src):
            src = os.path.join(afc_mount, rel)
        dst = os.path.join(out_dir, "Books", author, f"{name}{suffix}")
        if _unique_symlink(src, dst):
            count += 1
    return count


def _mount_subdir_tree(afc_subdir: str, out_subdir: str, exts: tuple[str, ...] | None = None) -> int:
    if not os.path.isdir(afc_subdir):
        return 0
    count = 0
    for root, _dirs, files in os.walk(afc_subdir):
        rel_dir = os.path.relpath(root, afc_subdir)
        for fname in sorted(files):
            if exts and not fname.lower().endswith(exts):
                continue
            src = os.path.join(root, fname)
            dst_dir = out_subdir if rel_dir == "." else os.path.join(out_subdir, rel_dir)
            if _unique_symlink(src, os.path.join(dst_dir, fname)):
                count += 1
    return count


def _unmount(afc_mount: str, out_dir: str) -> int:
    shutil.rmtree(out_dir, ignore_errors=True)
    for cmd in (["fusermount3", "-u", afc_mount], ["fusermount", "-u", afc_mount], ["umount", afc_mount]):
        if shutil.which(cmd[0]):
            res = subprocess.run(cmd, check=False)
            if res.returncode == 0:
                print(f"Unmounted {afc_mount} and removed {out_dir}")
                return 0
    print(f"Removed {out_dir} (no active FUSE mount at {afc_mount})")
    return 0


def main() -> int:
    p = argparse.ArgumentParser(
        description="Mount all iPhone media (Music, Audiobooks, Podcasts, Movies, Ringtones, Books, Photos, Voice Memos) as a virtual symlink directory via ifuse.",
        formatter_class=argparse.RawDescriptionHelpFormatter,
        epilog=(
            "Examples:\n"
            "  iphone_music_mount.py\n"
            "  iphone_music_mount.py --music-only\n"
            "  iphone_music_mount.py --afc-mount /tmp/afc --out-dir /tmp/iphone-media\n"
            "  iphone_music_mount.py --unmount\n"
            "\n"
            "Environment variables:\n"
            "  IPHONE_AFC_MNT    Default AFC mount point (default: /tmp/iphone-afc)\n"
            "  IPHONE_MEDIA_DIR  Default virtual tree output (default: /tmp/iphone_media)"
        ),
    )
    p.add_argument("--afc-mount", default=AFC_MNT, help="AFC mount point (default: %(default)s)")
    p.add_argument("--out-dir", default=MEDIA_DIR, help="Virtual symlink directory (default: %(default)s)")
    p.add_argument("--music-only", action="store_true", help="Only expose Music (media_type=8) without category folders")
    p.add_argument("--unmount", action="store_true", help="Remove virtual symlink tree and unmount AFC")
    args = p.parse_args()

    if args.unmount:
        return _unmount(args.afc_mount, args.out_dir)

    os.makedirs(args.afc_mount, exist_ok=True)
    db_path = os.path.join(args.afc_mount, "iTunes_Control", "iTunes", "MediaLibrary.sqlitedb")

    if not os.path.isfile(db_path):
        r = subprocess.run(["ifuse", args.afc_mount], check=False)
        if r.returncode != 0 or not os.path.isfile(db_path):
            print("Failed to mount iPhone with ifuse (is the phone connected and trusted?)", file=sys.stderr)
            return 1

    con = sqlite3.connect(f"file:{db_path}?mode=ro", uri=True)
    where_clause = (
        "i.media_type = 8"
        if args.music_only
        else "i.media_type IN (2, 4, 8, 32, 2048)"
    )
    rows = con.execute(
        f"""
        SELECT i.media_type,
               COALESCE(ia.item_artist, 'Unknown Artist'),
               COALESCE(al.album, 'Unknown Album'),
               COALESCE(i.track_number, 0),
               COALESCE(e.title, 'Track'),
               COALESCE(b.path, 'iTunes_Control/Music'),
               COALESCE(e.location, '')
        FROM item i
        JOIN item_extra e USING(item_pid)
        LEFT JOIN item_artist ia USING(item_artist_pid)
        LEFT JOIN album al USING(album_pid)
        LEFT JOIN base_location b USING(base_location_id)
        WHERE {where_clause} AND COALESCE(e.location, '') != ''
        ORDER BY 1, 2, 3, 4, 5
        """
    ).fetchall()
    con.close()

    shutil.rmtree(args.out_dir, ignore_errors=True)
    os.makedirs(args.out_dir, exist_ok=True)

    counts: dict[str, int] = {}
    total = 0
    for mtype, artist, album, trk, title, base, loc in rows:
        cat = MEDIA_TYPES.get(mtype, "Other")
        if args.music_only:
            target_dir = os.path.join(args.out_dir, safe_name(artist), safe_name(album))
        else:
            target_dir = os.path.join(args.out_dir, cat, safe_name(artist), safe_name(album))
        ext = os.path.splitext(loc)[1] or ".mp3"
        filename = f"{trk:02d} - {safe_name(title)}{ext}" if trk > 0 else f"{safe_name(title)}{ext}"
        src = os.path.join(args.afc_mount, base.lstrip("/"), loc.lstrip("/"))
        dst = os.path.join(target_dir, filename)
        if _unique_symlink(src, dst) or not os.path.exists(src):
            # Keep symlink even if AFC path is lazy, or count created links
            if not os.path.lexists(dst):
                os.makedirs(target_dir, exist_ok=True)
                os.symlink(src, dst)
            counts[cat] = counts.get(cat, 0) + 1
            total += 1

    if not args.music_only:
        for cat, cnt in (
            ("Ringtones", _mount_ringtones(args.afc_mount, args.out_dir)),
            ("Books", _mount_books(args.afc_mount, args.out_dir)),
            ("Camera", _mount_subdir_tree(os.path.join(args.afc_mount, "DCIM"), os.path.join(args.out_dir, "Camera"))),
            ("SyncedPhotos", _mount_subdir_tree(os.path.join(args.afc_mount, "PhotoData", "Sync"), os.path.join(args.out_dir, "SyncedPhotos"))),
            ("VoiceMemos", _mount_subdir_tree(os.path.join(args.afc_mount, "Recordings"), os.path.join(args.out_dir, "VoiceMemos"), (".m4a", ".mp3", ".wav"))),
        ):
            if cnt > 0:
                counts[cat] = cnt
                total += cnt

    summary = ", ".join(f"{k}={v}" for k, v in sorted(counts.items())) or "0"
    print(f"Mounted {total} items ({summary}) at {args.out_dir} (via {args.afc_mount})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
