#!/usr/bin/env python3
"""
LiTunes - Instant Storage Breakdown (`com.apple.disk_usage` + `com.apple.atc` `AssetMetrics`).

Queries `ideviceinfo -x -q com.apple.disk_usage` for overall capacity/free space
and opens a brief read-only `com.apple.atc` connection (~10 ms, no sync started)
to read the device's `AssetMetrics` binary plist, returning exact `_PhysicalSize`,
`_PurgeableSize`, and `_Count` per category (`Application`, `Book`, `Media`,
`Photo`, `Ringtone`, `Logs`, `UserData`).

Requirements:
  - `ideviceinfo` (`libimobiledevice`)
  - `libimobiledevice-1.0.so.6`

Examples:
  ./litunes_storage.py
  ./litunes_storage.py --json
"""

from __future__ import annotations

import argparse
import ctypes
import json
import plistlib
import struct
import subprocess
import sys
from typing import Any


class _LockdownServiceDescriptor(ctypes.Structure):
    _fields_ = [
        ("port", ctypes.c_uint16),
        ("ssl_enabled", ctypes.c_uint8),
        ("identifier", ctypes.c_char_p),
    ]


def _read_disk_usage(udid: str | None) -> dict[str, Any]:
    cmd = ["ideviceinfo", "-x", "-q", "com.apple.disk_usage"]
    if udid:
        cmd.extend(["-u", udid])
    res = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False)
    if res.returncode != 0:
        return {}
    data = res.stdout
    idx = data.find(b"<?xml")
    if idx > 0:
        data = data[idx:]
    parsed = plistlib.loads(data)
    return parsed if isinstance(parsed, dict) else {}


def fetch_asset_metrics(udid: str | None = None, timeout_ms: int = 3000) -> dict[str, Any]:
    imob = ctypes.CDLL("libimobiledevice-1.0.so.6")
    c_void_p = ctypes.c_void_p
    c_char_p = ctypes.c_char_p
    c_int = ctypes.c_int
    c_uint16 = ctypes.c_uint16
    c_uint32 = ctypes.c_uint32

    imob.idevice_new.argtypes = [ctypes.POINTER(c_void_p), c_char_p]
    imob.idevice_new.restype = c_int
    imob.idevice_free.argtypes = [c_void_p]
    imob.idevice_free.restype = c_int
    imob.idevice_connect.argtypes = [c_void_p, c_uint16, ctypes.POINTER(c_void_p)]
    imob.idevice_connect.restype = c_int
    imob.idevice_disconnect.argtypes = [c_void_p]
    imob.idevice_disconnect.restype = c_int
    imob.idevice_connection_enable_ssl.argtypes = [c_void_p]
    imob.idevice_connection_enable_ssl.restype = c_int
    imob.idevice_connection_receive_timeout.argtypes = [
        c_void_p,
        c_char_p,
        c_uint32,
        ctypes.POINTER(c_uint32),
        c_uint32,
    ]
    imob.idevice_connection_receive_timeout.restype = c_int
    imob.idevice_connection_send.argtypes = [
        c_void_p,
        c_char_p,
        c_uint32,
        ctypes.POINTER(c_uint32),
    ]
    imob.idevice_connection_send.restype = c_int

    imob.lockdownd_client_new_with_handshake.argtypes = [
        c_void_p,
        ctypes.POINTER(c_void_p),
        c_char_p,
    ]
    imob.lockdownd_client_new_with_handshake.restype = c_int
    imob.lockdownd_client_free.argtypes = [c_void_p]
    imob.lockdownd_client_free.restype = c_int
    imob.lockdownd_start_service.argtypes = [
        c_void_p,
        c_char_p,
        ctypes.POINTER(ctypes.POINTER(_LockdownServiceDescriptor)),
    ]
    imob.lockdownd_start_service.restype = c_int
    imob.lockdownd_service_descriptor_free.argtypes = [
        ctypes.POINTER(_LockdownServiceDescriptor)
    ]
    imob.lockdownd_service_descriptor_free.restype = c_int

    dev = ctypes.c_void_p()
    lockdown = ctypes.c_void_p()
    svc = ctypes.POINTER(_LockdownServiceDescriptor)()
    conn = ctypes.c_void_p()

    udid_b = udid.encode("utf-8") if udid else None
    if imob.idevice_new(ctypes.byref(dev), udid_b) != 0 or not dev:
        raise RuntimeError("idevice_new failed; is iPhone connected?")

    try:
        if imob.lockdownd_client_new_with_handshake(dev, ctypes.byref(lockdown), b"LiTunes") != 0:
            raise RuntimeError("lockdownd_client_new_with_handshake failed")
        if imob.lockdownd_start_service(lockdown, b"com.apple.atc", ctypes.byref(svc)) != 0 or not svc:
            raise RuntimeError("lockdownd_start_service('com.apple.atc') failed")
        port = svc.contents.port
        ssl_enabled = bool(svc.contents.ssl_enabled)
        if imob.idevice_connect(dev, port, ctypes.byref(conn)) != 0 or not conn:
            raise RuntimeError(f"idevice_connect(com.apple.atc, port={port}) failed")
        if ssl_enabled:
            rc = imob.idevice_connection_enable_ssl(conn)
            if rc != 0:
                raise RuntimeError(f"idevice_connection_enable_ssl failed (rc={rc})")

        def recv_exact(n: int) -> bytes:
            chunks = bytearray()
            while len(chunks) < n:
                need = n - len(chunks)
                buf = ctypes.create_string_buffer(need)
                got = ctypes.c_uint32()
                rc = imob.idevice_connection_receive_timeout(
                    conn, buf, need, ctypes.byref(got), timeout_ms
                )
                if rc != 0 or got.value == 0:
                    raise TimeoutError(f"ATC recv timeout/error (rc={rc})")
                chunks.extend(buf.raw[: got.value])
            return bytes(chunks)

        for _ in range(10):
            hdr = recv_exact(4)
            length = struct.unpack("<I", hdr)[0]
            if length == 0 or length > 16 * 1024 * 1024:
                continue
            payload = recv_exact(length)
            msg = plistlib.loads(payload)
            if isinstance(msg, dict) and msg.get("Command") == "AssetMetrics":
                params = msg.get("Params") or {}
                return params.get("AssetMetrics", params)
        return {}
    finally:
        if conn:
            imob.idevice_disconnect(conn)
        if svc:
            imob.lockdownd_service_descriptor_free(svc)
        if lockdown:
            imob.lockdownd_client_free(lockdown)
        if dev:
            imob.idevice_free(dev)


def _fmt_size(b: int | float) -> str:
    val = float(b)
    for unit in ("B", "KB", "MB", "GB", "TB"):
        if val < 1024.0 or unit == "TB":
            return f"{val:.2f} {unit}" if unit != "B" else f"{int(val)} B"
        val /= 1024.0
    return f"{int(b)} B"


def main() -> int:
    p = argparse.ArgumentParser(
        description="LiTunes instant storage breakdown (com.apple.disk_usage + com.apple.atc AssetMetrics).",
        formatter_class=argparse.RawDescriptionHelpFormatter,
        epilog=(
            "Examples:\n"
            "  litunes_storage.py\n"
            "  litunes_storage.py --json"
        ),
    )
    p.add_argument("-u", "--udid", help="Target device UDID (optional)")
    p.add_argument("--json", action="store_true", help="Print machine-readable JSON output")
    args = p.parse_args()

    disk = _read_disk_usage(args.udid)
    metrics = fetch_asset_metrics(args.udid)

    if args.json:
        print(json.dumps({"disk_usage": disk, "asset_metrics": metrics}, indent=2, default=str))
        return 0

    print("=== Disk Usage (com.apple.disk_usage) ===")
    for k in ("TotalDiskCapacity", "TotalSystemCapacity", "TotalDataCapacity", "TotalDataAvailable", "AmountDataAvailable"):
        if k in disk:
            print(f"  {k}: {_fmt_size(disk[k])}")

    print("\n=== Category Breakdown (com.apple.atc AssetMetrics) ===")
    for cat, vals in sorted(metrics.items()):
        if isinstance(vals, dict):
            phys = vals.get("_PhysicalSize", 0)
            purg = vals.get("_PurgeableSize", 0)
            cnt = vals.get("_Count")
            cnt_str = f", count={cnt}" if cnt is not None else ""
            print(f"  {cat:14s}: physical={_fmt_size(phys):>10s}  purgeable={_fmt_size(purg):>10s}{cnt_str}")
        else:
            print(f"  {cat}: {vals}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
