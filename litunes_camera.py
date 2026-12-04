#!/usr/bin/env python3
"""
LiTunes - Camera Roll (`/DCIM`) and Synced Photos (`/PhotoData/Sync`) AFC/PTP CLI.

Provides fast, FUSE-free Camera Roll and Synced Photos listing & export directly
through `libimobiledevice-1.0.so.6` (`com.apple.afc`), plus optional Camera Roll
deletion via `gphoto2 --delete-file` over USB PTP.

Subcommands:
  - `list`       : Recursively list `/DCIM` (or `/PhotoData/Sync` with `--synced`)
  - `pull`       : Download all files or a single `--remote-path` via AFC
  - `ptp-delete` : Delete Camera Roll items by PTP number/range via `gphoto2` (`--yes`)

Also exposes `AfcSession` (including `benchmark_transfer` used by `litunes_diagnose.py speedtest`).

Requirements:
  - `libimobiledevice-1.0.so.6` & `libplist-2.0.so.4`
  - `gphoto2` (optional, only needed for `ptp-delete`; unlock screen first for PTP)

Examples:
  ./litunes_camera.py list
  ./litunes_camera.py list --synced
  ./litunes_camera.py pull ./camera_export
  ./litunes_camera.py pull ./photo.png --remote-path /DCIM/100APPLE/IMG_0008.PNG
  ./litunes_camera.py ptp-delete 1-3 --yes
"""

from __future__ import annotations

import argparse
import ctypes
import plistlib
import shutil
import subprocess
import sys
from pathlib import Path
from typing import Any


AFC_FOPEN_RDONLY = 1


class _AfcLib:
    def __init__(self) -> None:
        self.imob = ctypes.CDLL("libimobiledevice-1.0.so.6")
        self.plist = ctypes.CDLL("libplist-2.0.so.4")
        c_void_p = ctypes.c_void_p
        c_char_p = ctypes.c_char_p
        c_int = ctypes.c_int
        c_uint32 = ctypes.c_uint32
        c_uint64 = ctypes.c_uint64
        c_uint8 = ctypes.c_uint8

        self.imob.idevice_new.argtypes = [ctypes.POINTER(c_void_p), c_char_p]
        self.imob.idevice_new.restype = c_int
        self.imob.idevice_free.argtypes = [c_void_p]
        self.imob.idevice_free.restype = c_int

        self.imob.afc_client_start_service.argtypes = [
            c_void_p,
            ctypes.POINTER(c_void_p),
            c_char_p,
        ]
        self.imob.afc_client_start_service.restype = c_int
        self.imob.afc_client_free.argtypes = [c_void_p]
        self.imob.afc_client_free.restype = c_int

        self.imob.afc_read_directory.argtypes = [
            c_void_p,
            c_char_p,
            ctypes.POINTER(ctypes.POINTER(c_char_p)),
        ]
        self.imob.afc_read_directory.restype = c_int
        self.imob.afc_dictionary_free.argtypes = [ctypes.POINTER(c_char_p)]
        self.imob.afc_dictionary_free.restype = c_int

        self.imob.afc_get_file_info_plist.argtypes = [
            c_void_p,
            c_char_p,
            ctypes.POINTER(c_void_p),
        ]
        self.imob.afc_get_file_info_plist.restype = c_int

        self.imob.afc_file_open.argtypes = [
            c_void_p,
            c_char_p,
            c_int,
            ctypes.POINTER(c_uint64),
        ]
        self.imob.afc_file_open.restype = c_int
        self.imob.afc_file_read.argtypes = [
            c_void_p,
            c_uint64,
            c_char_p,
            c_uint32,
            ctypes.POINTER(c_uint32),
        ]
        self.imob.afc_file_read.restype = c_int
        self.imob.afc_file_close.argtypes = [c_void_p, c_uint64]
        self.imob.afc_file_close.restype = c_int
        self.imob.afc_file_write.argtypes = [
            c_void_p,
            c_uint64,
            c_char_p,
            c_uint32,
            ctypes.POINTER(c_uint32),
        ]
        self.imob.afc_file_write.restype = c_int
        self.imob.afc_make_directory.argtypes = [c_void_p, c_char_p]
        self.imob.afc_make_directory.restype = c_int
        self.imob.afc_remove_path.argtypes = [c_void_p, c_char_p]
        self.imob.afc_remove_path.restype = c_int

        self.plist.plist_to_bin.argtypes = [
            c_void_p,
            ctypes.POINTER(ctypes.POINTER(c_uint8)),
            ctypes.POINTER(c_uint32),
        ]
        self.plist.plist_to_bin.restype = None
        self.plist.plist_mem_free.argtypes = [c_void_p]
        self.plist.plist_mem_free.restype = None
        self.plist.plist_free.argtypes = [c_void_p]
        self.plist.plist_free.restype = None


class AfcSession:
    def __init__(self, udid: str | None = None) -> None:
        self.lib = _AfcLib()
        self.dev = ctypes.c_void_p()
        self.afc = ctypes.c_void_p()
        udid_b = udid.encode("utf-8") if udid else None
        rc = self.lib.imob.idevice_new(ctypes.byref(self.dev), udid_b)
        if rc != 0 or not self.dev:
            raise RuntimeError(f"idevice_new failed (rc={rc}); is iPhone connected?")
        rc = self.lib.imob.afc_client_start_service(
            self.dev, ctypes.byref(self.afc), b"LiTunes"
        )
        if rc != 0 or not self.afc:
            self.lib.imob.idevice_free(self.dev)
            raise RuntimeError(f"afc_client_start_service failed (rc={rc})")

    def close(self) -> None:
        if self.afc:
            self.lib.imob.afc_client_free(self.afc)
            self.afc = ctypes.c_void_p()
        if self.dev:
            self.lib.imob.idevice_free(self.dev)
            self.dev = ctypes.c_void_p()

    def __enter__(self) -> AfcSession:
        return self

    def __exit__(self, *_args: Any) -> None:
        self.close()

    def list_dir(self, path: str) -> list[str]:
        arr = ctypes.POINTER(ctypes.c_char_p)()
        rc = self.lib.imob.afc_read_directory(
            self.afc, path.encode("utf-8"), ctypes.byref(arr)
        )
        if rc != 0 or not arr:
            return []
        try:
            out: list[str] = []
            idx = 0
            while arr[idx]:
                name = arr[idx].decode("utf-8", errors="replace")
                if name not in (".", ".."):
                    out.append(name)
                idx += 1
            return out
        finally:
            self.lib.imob.afc_dictionary_free(arr)

    def get_info(self, path: str) -> dict[str, Any]:
        node = ctypes.c_void_p()
        rc = self.lib.imob.afc_get_file_info_plist(
            self.afc, path.encode("utf-8"), ctypes.byref(node)
        )
        if rc != 0 or not node:
            return {}
        try:
            buf = ctypes.POINTER(ctypes.c_uint8)()
            ln = ctypes.c_uint32()
            self.lib.plist.plist_to_bin(node, ctypes.byref(buf), ctypes.byref(ln))
            try:
                raw = ctypes.string_at(buf, ln.value)
            finally:
                if buf:
                    self.lib.plist.plist_mem_free(buf)
            data = plistlib.loads(raw)
            return data if isinstance(data, dict) else {}
        finally:
            self.lib.plist.plist_free(node)

    def download_file(self, remote_path: str, dest_path: Path) -> int:
        handle = ctypes.c_uint64()
        rc = self.lib.imob.afc_file_open(
            self.afc, remote_path.encode("utf-8"), AFC_FOPEN_RDONLY, ctypes.byref(handle)
        )
        if rc != 0:
            raise RuntimeError(f"afc_file_open({remote_path}) failed (rc={rc})")
        dest_path.parent.mkdir(parents=True, exist_ok=True)
        chunk_size = 1024 * 1024
        buf = ctypes.create_string_buffer(chunk_size)
        bytes_read = ctypes.c_uint32()
        total = 0
        try:
            with dest_path.open("wb") as fout:
                while True:
                    rc = self.lib.imob.afc_file_read(
                        self.afc, handle, buf, chunk_size, ctypes.byref(bytes_read)
                    )
                    if rc != 0:
                        raise RuntimeError(f"afc_file_read({remote_path}) failed (rc={rc})")
                    if bytes_read.value == 0:
                        break
                    fout.write(buf.raw[: bytes_read.value])
                    total += bytes_read.value
            return total
        finally:
            self.lib.imob.afc_file_close(self.afc, handle)

    def benchmark_transfer(self, size_mb: int = 16) -> tuple[float, float]:
        """Write and read back a temporary file in /PublicStaging, then delete it.
        Returns (upload_mib_s, download_mib_s).
        """
        import time

        self.lib.imob.afc_make_directory(self.afc, b"/PublicStaging")
        remote = b"/PublicStaging/.litunes_speedtest.bin"
        self.lib.imob.afc_remove_path(self.afc, remote)

        chunk = b"\x55" * (1024 * 1024)
        total_bytes = size_mb * 1024 * 1024

        # Upload (AFC_FOPEN_WR = 3)
        handle = ctypes.c_uint64()
        rc = self.lib.imob.afc_file_open(self.afc, remote, 3, ctypes.byref(handle))
        if rc != 0:
            raise RuntimeError(f"afc_file_open(write) failed (rc={rc})")
        written = ctypes.c_uint32()
        t0 = time.monotonic()
        try:
            for _ in range(size_mb):
                rc = self.lib.imob.afc_file_write(
                    self.afc, handle, chunk, len(chunk), ctypes.byref(written)
                )
                if rc != 0 or written.value != len(chunk):
                    raise RuntimeError(f"afc_file_write failed (rc={rc})")
        finally:
            self.lib.imob.afc_file_close(self.afc, handle)
        up_secs = max(time.monotonic() - t0, 1e-6)

        # Download (AFC_FOPEN_RDONLY = 1)
        rc = self.lib.imob.afc_file_open(self.afc, remote, AFC_FOPEN_RDONLY, ctypes.byref(handle))
        if rc != 0:
            self.lib.imob.afc_remove_path(self.afc, remote)
            raise RuntimeError(f"afc_file_open(read) failed (rc={rc})")
        buf = ctypes.create_string_buffer(1024 * 1024)
        got = ctypes.c_uint32()
        t1 = time.monotonic()
        try:
            while True:
                rc = self.lib.imob.afc_file_read(
                    self.afc, handle, buf, 1024 * 1024, ctypes.byref(got)
                )
                if rc != 0:
                    raise RuntimeError(f"afc_file_read failed (rc={rc})")
                if got.value == 0:
                    break
        finally:
            self.lib.imob.afc_file_close(self.afc, handle)
            self.lib.imob.afc_remove_path(self.afc, remote)
        down_secs = max(time.monotonic() - t1, 1e-6)

        mib = total_bytes / (1024 * 1024)
        return mib / up_secs, mib / down_secs


def _walk_media(afc: AfcSession, root: str) -> list[dict[str, Any]]:
    items: list[dict[str, Any]] = []
    stack = [root.rstrip("/")]
    while stack:
        cur = stack.pop()
        for name in sorted(afc.list_dir(cur)):
            full = f"{cur}/{name}"
            info = afc.get_info(full)
            if info.get("st_ifmt") == "S_IFDIR":
                stack.append(full)
            elif info.get("st_ifmt") == "S_IFREG":
                items.append(
                    {
                        "path": full,
                        "name": name,
                        "size": int(info.get("st_size", 0)),
                    }
                )
    items.sort(key=lambda x: x["path"])
    return items


def cmd_list(args: argparse.Namespace) -> int:
    root = "/PhotoData/Sync" if args.synced else "/DCIM"
    with AfcSession(args.udid) as afc:
        items = _walk_media(afc, root)
    print(f"{root} ({len(items)} files):")
    total_bytes = 0
    for it in items:
        total_bytes += it["size"]
        print(f"  {it['path']}  ({it['size']:,} B)")
    print(f"Total: {total_bytes / (1024**2):.2f} MB")
    return 0


def cmd_pull(args: argparse.Namespace) -> int:
    dest_root = Path(args.output).expanduser().resolve()
    with AfcSession(args.udid) as afc:
        if args.remote_path:
            out = dest_root / Path(args.remote_path).name if dest_root.is_dir() else dest_root
            out.parent.mkdir(parents=True, exist_ok=True)
            n = afc.download_file(args.remote_path, out)
            print(f"Exported {args.remote_path} -> {out} ({n:,} B)")
            return 0
        dest_root.mkdir(parents=True, exist_ok=True)
        root = "/PhotoData/Sync" if args.synced else "/DCIM"
        items = _walk_media(afc, root)
        total = 0
        for it in items:
            rel = it["path"].lstrip("/")
            out = dest_root / rel
            n = afc.download_file(it["path"], out)
            total += n
            print(f"  -> {out} ({n:,} B)")
        print(f"Exported {len(items)} files ({total / (1024**2):.2f} MB) to {dest_root}")
    return 0


def cmd_ptp_delete(args: argparse.Namespace) -> int:
    if not shutil.which("gphoto2"):
        print(
            "gphoto2 is not installed. Install `libgphoto2` / `gphoto2` on Arch (`sudo pacman -S gphoto2`) "
            "to delete Camera Roll items over PTP.",
            file=sys.stderr,
        )
        return 1
    if not args.yes:
        print("Refusing to delete Camera Roll files without --yes.", file=sys.stderr)
        return 2
    cmd = ["gphoto2", "--delete-file", args.range_or_file]
    return subprocess.call(cmd)


def main() -> int:
    p = argparse.ArgumentParser(
        description="LiTunes Camera Roll (/DCIM) & Synced Photos AFC/PTP CLI.",
        formatter_class=argparse.RawDescriptionHelpFormatter,
        epilog=(
            "Examples:\n"
            "  litunes_camera.py list\n"
            "  litunes_camera.py list --synced\n"
            "  litunes_camera.py pull ./dcim_dump\n"
            "  litunes_camera.py pull ./img.png --remote-path /DCIM/100APPLE/IMG_0008.PNG\n"
            "  litunes_camera.py ptp-delete 1-2 --yes"
        ),
    )
    p.add_argument("-u", "--udid", help="Device UDID")
    sub = p.add_subparsers(dest="command", required=True)

    p_ls = sub.add_parser("list", help="List Camera Roll (/DCIM) or Synced Photos")
    p_ls.add_argument("--synced", action="store_true", help="List /PhotoData/Sync instead of /DCIM")
    p_ls.set_defaults(func=cmd_list)

    p_pull = sub.add_parser("pull", help="Export Camera Roll or Synced Photos via AFC")
    p_pull.add_argument("output", help="Destination directory (or file when --remote-path is set)")
    p_pull.add_argument("--remote-path", help="Single remote AFC path to export")
    p_pull.add_argument("--synced", action="store_true", help="Export /PhotoData/Sync instead of /DCIM")
    p_pull.set_defaults(func=cmd_pull)

    p_del = sub.add_parser("ptp-delete", help="Delete Camera Roll files via gphoto2 PTP (requires --yes)")
    p_del.add_argument("range_or_file", help="gphoto2 file number/range (e.g. 1-5)")
    p_del.add_argument("--yes", action="store_true", help="Confirm deletion")
    p_del.set_defaults(func=cmd_ptp_delete)

    args = p.parse_args()
    return args.func(args)


if __name__ == "__main__":
    sys.exit(main())
