#!/usr/bin/env python3
"""
LiTunes - Virtual iPhone Media Drive (`ifuse` + `MediaLibrary.sqlitedb`)

Mounts the iPhone's AFC filesystem via `ifuse` and builds a clean, read-only
symlink tree organized by Category / Artist / Album / Track so Linux players
(`mpv`, `VLC`, file managers) can stream Music, Audiobooks, Podcasts, and
Apple TV Movies directly over USB without copying files locally.

Requirements:
  - `ifuse` and `fusermount3` (or `fusermount` / `umount`)
  - Paired and trusted iOS device (`idevicepair validate`)

Media types mapped from `MediaLibrary.sqlitedb` (`item.media_type`):
  - `8`         -> Music
  - `2`         -> Audiobooks
  - `4`         -> Podcasts
  - `32`, `2048` -> Movies (Apple TV)

Examples:
  ./iphone_music_mount.py
  ./iphone_music_mount.py --music-only --out-dir /tmp/iphone-music
  ./iphone_music_mount.py --afc-mount /tmp/afc --out-dir /tmp/media
"""

from __future__ import annotations

import argparse
import os
import shutil
import sqlite3
import subprocess
import sys

AFC_MNT = os.environ.get("IPHONE_AFC_MNT", "/tmp/iphone-afc")
MEDIA_DIR = os.environ.get("IPHONE_MUSIC_DIR", "/tmp/iphone-music")

MEDIA_TYPES = {
    8: "Music",
    2: "Audiobooks",
    4: "Podcasts",
    2048: "Movies",
    32: "Movies",
}


def safe_name(s: str) -> str:
    return (s or "").replace("/", "_").replace("\0", "").strip() or "Unknown"


def main() -> int:
    p = argparse.ArgumentParser(
        description="Mount iPhone media (Music, Audiobooks, Podcasts, Movies) as a virtual symlink directory via ifuse.",
        formatter_class=argparse.RawDescriptionHelpFormatter,
        epilog=(
            "Examples:\n"
            "  iphone_music_mount.py\n"
            "  iphone_music_mount.py --music-only\n"
            "  iphone_music_mount.py --afc-mount /tmp/afc --out-dir /tmp/iphone-media\n"
            "\n"
            "Environment variables:\n"
            "  IPHONE_AFC_MNT    Default AFC mount point (default: /tmp/iphone-afc)\n"
            "  IPHONE_MUSIC_DIR  Default virtual tree output (default: /tmp/iphone-music)"
        ),
    )
    p.add_argument("--afc-mount", default=AFC_MNT, help="AFC mount point (default: %(default)s)")
    p.add_argument("--out-dir", default=MEDIA_DIR, help="Virtual symlink directory (default: %(default)s)")
    p.add_argument("--music-only", action="store_true", help="Only expose Music (media_type=8) without category folders")
    args = p.parse_args()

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
    for mtype, artist, album, trk, title, base, loc in rows:
        cat = MEDIA_TYPES.get(mtype, "Other")
        counts[cat] = counts.get(cat, 0) + 1
        if args.music_only:
            target_dir = os.path.join(args.out_dir, safe_name(artist), safe_name(album))
        else:
            target_dir = os.path.join(args.out_dir, cat, safe_name(artist), safe_name(album))
        os.makedirs(target_dir, exist_ok=True)
        ext = os.path.splitext(loc)[1] or ".mp3"
        filename = f"{trk:02d} - {safe_name(title)}{ext}" if trk > 0 else f"{safe_name(title)}{ext}"
        src = os.path.join(args.afc_mount, base.lstrip("/"), loc.lstrip("/"))
        dst = os.path.join(target_dir, filename)
        if os.path.exists(dst):
            stem, _ = os.path.splitext(filename)
            dst = os.path.join(target_dir, f"{stem}_{os.path.basename(loc)}")
        os.symlink(src, dst)

    summary = ", ".join(f"{k}={v}" for k, v in sorted(counts.items())) or "0"
    print(f"Mounted {len(rows)} items ({summary}) at {args.out_dir} (via {args.afc_mount})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
