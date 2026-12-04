#!/usr/bin/env python3
"""
LiTunes - App File Sharing CLI (`ifuse --documents <bundle_id>` + `ideviceinstaller`)

Inspects installed iOS apps that expose iTunes/Finder File Sharing
(`UIFileSharingEnabled`) and lets you list, pull, or push files inside an
app's shared `Documents/` container over USB via `com.apple.mobile.house_arrest`
(`ifuse --documents`).

Requirements:
  - `ideviceinstaller`, `ifuse`, and `fusermount3` / `fusermount`
  - Paired and trusted iOS device

Examples:
  ./litunes_apps.py apps
  ./litunes_apps.py apps --all
  ./litunes_apps.py ls org.videolan.vlc-ios
  ./litunes_apps.py push org.videolan.vlc-ios ./video.mp4
  ./litunes_apps.py pull org.videolan.vlc-ios /video.mp4 ./downloaded.mp4
"""

from __future__ import annotations

import argparse
import plistlib
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any


def _list_apps_xml(udid: str | None) -> list[dict[str, Any]]:
    for extra in (["list", "-o", "xml"], ["-l", "-o", "xml"]):
        cmd = ["ideviceinstaller"]
        if udid:
            cmd.extend(["-u", udid])
        cmd.extend(extra)
        res = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False)
        if res.returncode == 0 and b"<?xml" in res.stdout:
            data = res.stdout
            idx = data.find(b"<?xml")
            if idx > 0:
                data = data[idx:]
            parsed = plistlib.loads(data)
            return parsed if isinstance(parsed, list) else []
    raise RuntimeError("ideviceinstaller failed")


def cmd_list(args: argparse.Namespace) -> int:
    apps = _list_apps_xml(args.udid)
    if not args.all:
        apps = [a for a in apps if a.get("UIFileSharingEnabled")]
    print(f"Apps ({len(apps)}):")
    for a in sorted(apps, key=lambda x: (x.get("CFBundleDisplayName") or x.get("CFBundleName") or "").lower()):
        name = a.get("CFBundleDisplayName") or a.get("CFBundleName") or "?"
        bid = a.get("CFBundleIdentifier") or "?"
        ver = a.get("CFBundleShortVersionString") or a.get("CFBundleVersion") or "?"
        fs = "FileSharing" if a.get("UIFileSharingEnabled") else "-"
        print(f"  {name} ({ver})  [{bid}]  {fs}")
    return 0


def _mount_docs(bundle_id: str, mount_point: Path, udid: str | None) -> None:
    mount_point.mkdir(parents=True, exist_ok=True)
    cmd = ["ifuse", "--documents", bundle_id, str(mount_point)]
    if udid:
        cmd.extend(["-u", udid])
    res = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False)
    if res.returncode != 0:
        err = res.stderr.decode("utf-8", errors="replace").strip()
        raise RuntimeError(err or f"ifuse --documents {bundle_id} failed")


def _unmount(mount_point: Path) -> None:
    if shutil.which("fusermount3"):
        subprocess.run(["fusermount3", "-u", str(mount_point)], check=False)
    elif shutil.which("fusermount"):
        subprocess.run(["fusermount", "-u", str(mount_point)], check=False)
    else:
        subprocess.run(["umount", str(mount_point)], check=False)


def cmd_ls(args: argparse.Namespace) -> int:
    with tempfile.TemporaryDirectory(prefix="litunes_appdocs_") as tmp:
        mnt = Path(tmp)
        _mount_docs(args.bundle_id, mnt, args.udid)
        try:
            files = sorted(p for p in mnt.rglob("*") if p.is_file())
            print(f"{args.bundle_id} Documents ({len(files)} files):")
            for f in files:
                rel = f.relative_to(mnt)
                print(f"  /{rel}  ({f.stat().st_size:,} B)")
        finally:
            _unmount(mnt)
    return 0


def cmd_pull(args: argparse.Namespace) -> int:
    dst = Path(args.output).expanduser().resolve()
    with tempfile.TemporaryDirectory(prefix="litunes_appdocs_") as tmp:
        mnt = Path(tmp)
        _mount_docs(args.bundle_id, mnt, args.udid)
        try:
            src = mnt / args.remote_path.lstrip("/")
            if not src.exists():
                raise FileNotFoundError(f"Not found in {args.bundle_id}: {args.remote_path}")
            if src.is_dir():
                shutil.copytree(src, dst, dirs_exist_ok=True)
            else:
                out = dst / src.name if dst.is_dir() else dst
                out.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(src, out)
            print(f"Pulled {args.bundle_id}:{args.remote_path} -> {dst}")
        finally:
            _unmount(mnt)
    return 0


def cmd_push(args: argparse.Namespace) -> int:
    src = Path(args.local_file).expanduser().resolve()
    if not src.is_file():
        raise FileNotFoundError(f"Local file not found: {src}")
    with tempfile.TemporaryDirectory(prefix="litunes_appdocs_") as tmp:
        mnt = Path(tmp)
        _mount_docs(args.bundle_id, mnt, args.udid)
        try:
            target = mnt / (args.remote_name or src.name).lstrip("/")
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(src, target)
            print(f"Pushed {src} -> {args.bundle_id}:/{target.relative_to(mnt)}")
        finally:
            _unmount(mnt)
    return 0


def main() -> int:
    p = argparse.ArgumentParser(
        description="LiTunes App File Sharing CLI (ifuse --documents + ideviceinstaller).",
        formatter_class=argparse.RawDescriptionHelpFormatter,
        epilog=(
            "Examples:\n"
            "  litunes_apps.py apps\n"
            "  litunes_apps.py ls org.videolan.vlc-ios\n"
            "  litunes_apps.py push org.videolan.vlc-ios ./movie.mp4\n"
            "  litunes_apps.py pull org.videolan.vlc-ios /movie.mp4 ./out.mp4"
        ),
    )
    p.add_argument("-u", "--udid", help="Target device UDID (optional if only one device is connected)")
    sub = p.add_subparsers(dest="command", required=True)

    p_ls_apps = sub.add_parser("apps", help="List file-sharing-enabled apps")
    p_ls_apps.add_argument("--all", action="store_true", help="Show all user apps, not only UIFileSharingEnabled")
    p_ls_apps.set_defaults(func=cmd_list)

    p_ls = sub.add_parser("ls", help="List files inside an app's Documents folder")
    p_ls.add_argument("bundle_id", help="App bundle ID (e.g. org.videolan.vlc-ios)")
    p_ls.set_defaults(func=cmd_ls)

    p_pull = sub.add_parser("pull", help="Copy a file or folder from an app's Documents")
    p_pull.add_argument("bundle_id", help="App bundle ID")
    p_pull.add_argument("remote_path", help="Relative path inside the app's Documents directory")
    p_pull.add_argument("output", help="Local destination file or directory")
    p_pull.set_defaults(func=cmd_pull)

    p_push = sub.add_parser("push", help="Copy a local file into an app's Documents")
    p_push.add_argument("bundle_id", help="App bundle ID")
    p_push.add_argument("local_file", help="Local source file to upload")
    p_push.add_argument("--remote-name", help="Optional target relative path inside Documents")
    p_push.set_defaults(func=cmd_push)

    args = p.parse_args()
    return args.func(args)


if __name__ == "__main__":
    sys.exit(main())
