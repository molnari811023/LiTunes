#!/usr/bin/env python3
"""
LiTunes - Phone Screen Preview via `com.apple.springboardservices` (`getWallpaperPreviewImage`).

Captures full native-resolution (e.g., 1290x2796) PNG previews of either the
iPhone `homescreen` or `lockscreen` WITHOUT requiring Developer Mode or a
mounted DeveloperDiskImage (unlike `idevicescreenshot`).

Uses `ctypes` bindings directly against `libimobiledevice-1.0.so.6` and
`libplist-2.0.so.4`.

Requirements:
  - `libimobiledevice-1.0.so.6` and `libplist-2.0.so.4`
  - Paired and trusted iOS device

Examples:
  ./litunes_springboard.py -m homescreen -o /tmp/homescreen.png
  ./litunes_springboard.py -m lockscreen -o /tmp/lockscreen.png
"""

from __future__ import annotations

import argparse
import ctypes
import plistlib
import sys
from pathlib import Path


class _LibImobileDevice:
    def __init__(self) -> None:
        self.imob = ctypes.CDLL("libimobiledevice-1.0.so.6")
        self.plist = ctypes.CDLL("libplist-2.0.so.4")

        c_void_p = ctypes.c_void_p
        c_char_p = ctypes.c_char_p
        c_int = ctypes.c_int
        c_uint32 = ctypes.c_uint32
        c_uint8 = ctypes.c_uint8

        # idevice
        self.imob.idevice_new.argtypes = [ctypes.POINTER(c_void_p), c_char_p]
        self.imob.idevice_new.restype = c_int
        self.imob.idevice_free.argtypes = [c_void_p]
        self.imob.idevice_free.restype = c_int

        # lockdownd
        self.imob.lockdownd_client_new_with_handshake.argtypes = [
            c_void_p,
            ctypes.POINTER(c_void_p),
            c_char_p,
        ]
        self.imob.lockdownd_client_new_with_handshake.restype = c_int
        self.imob.lockdownd_client_free.argtypes = [c_void_p]
        self.imob.lockdownd_client_free.restype = c_int
        self.imob.lockdownd_start_service.argtypes = [
            c_void_p,
            c_char_p,
            ctypes.POINTER(c_void_p),
        ]
        self.imob.lockdownd_start_service.restype = c_int
        self.imob.lockdownd_get_value.argtypes = [
            c_void_p,
            c_char_p,
            c_char_p,
            ctypes.POINTER(c_void_p),
        ]
        self.imob.lockdownd_get_value.restype = c_int
        self.imob.lockdownd_service_descriptor_free.argtypes = [c_void_p]
        self.imob.lockdownd_service_descriptor_free.restype = c_int

        # property_list_service
        self.imob.property_list_service_client_new.argtypes = [
            c_void_p,
            c_void_p,
            ctypes.POINTER(c_void_p),
        ]
        self.imob.property_list_service_client_new.restype = c_int
        self.imob.property_list_service_client_free.argtypes = [c_void_p]
        self.imob.property_list_service_client_free.restype = c_int
        self.imob.property_list_service_send_binary_plist.argtypes = [c_void_p, c_void_p]
        self.imob.property_list_service_send_binary_plist.restype = c_int
        self.imob.property_list_service_receive_plist.argtypes = [
            c_void_p,
            ctypes.POINTER(c_void_p),
        ]
        self.imob.property_list_service_receive_plist.restype = c_int

        # libplist
        self.plist.plist_from_bin.argtypes = [c_char_p, c_uint32, ctypes.POINTER(c_void_p)]
        self.plist.plist_from_bin.restype = None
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


def capture_screen_preview(
    output_path: Path,
    mode: str = "homescreen",
    udid: str | None = None,
) -> tuple[str, int]:
    """
    Capture lockscreen or homescreen preview PNG via com.apple.springboardservices.
    Returns (resolved_mode, bytes_written).
    """
    lib = _LibImobileDevice()
    dev = ctypes.c_void_p()
    lockdown = ctypes.c_void_p()
    svc_desc = ctypes.c_void_p()
    plist_client = ctypes.c_void_p()

    udid_b = udid.encode("utf-8") if udid else None
    rc = lib.imob.idevice_new(ctypes.byref(dev), udid_b)
    if rc != 0 or not dev:
        raise RuntimeError(f"idevice_new failed (rc={rc}); is the iPhone connected?")

    try:
        rc = lib.imob.lockdownd_client_new_with_handshake(
            dev, ctypes.byref(lockdown), b"LiTunes"
        )
        if rc != 0 or not lockdown:
            raise RuntimeError(f"lockdownd_client_new_with_handshake failed (rc={rc})")

        resolved_mode = mode
        if mode == "auto":
            # Check PasswordProtected / lock state if needed; default to homescreen if unlocked
            val_node = ctypes.c_void_p()
            rc_val = lib.imob.lockdownd_get_value(
                lockdown, None, b"PasswordProtected", ctypes.byref(val_node)
            )
            resolved_mode = "homescreen"
            if rc_val == 0 and val_node:
                lib.plist.plist_free(val_node)

        rc = lib.imob.lockdownd_start_service(
            lockdown, b"com.apple.springboardservices", ctypes.byref(svc_desc)
        )
        if rc != 0 or not svc_desc:
            raise RuntimeError(
                f"lockdownd_start_service('com.apple.springboardservices') failed (rc={rc})"
            )

        rc = lib.imob.property_list_service_client_new(
            dev, svc_desc, ctypes.byref(plist_client)
        )
        if rc != 0 or not plist_client:
            raise RuntimeError(f"property_list_service_client_new failed (rc={rc})")

        req_bytes = plistlib.dumps(
            {
                "command": "getWallpaperPreviewImage",
                "wallpaperName": resolved_mode,
            },
            fmt=plistlib.FMT_BINARY,
        )
        req_node = ctypes.c_void_p()
        lib.plist.plist_from_bin(req_bytes, len(req_bytes), ctypes.byref(req_node))
        try:
            rc = lib.imob.property_list_service_send_binary_plist(plist_client, req_node)
            if rc != 0:
                raise RuntimeError(
                    f"property_list_service_send_binary_plist failed (rc={rc})"
                )
        finally:
            if req_node:
                lib.plist.plist_free(req_node)

        resp_node = ctypes.c_void_p()
        rc = lib.imob.property_list_service_receive_plist(
            plist_client, ctypes.byref(resp_node)
        )
        if rc != 0 or not resp_node:
            raise RuntimeError(
                f"property_list_service_receive_plist failed (rc={rc})"
            )

        try:
            out_buf = ctypes.POINTER(ctypes.c_uint8)()
            out_len = ctypes.c_uint32()
            lib.plist.plist_to_bin(resp_node, ctypes.byref(out_buf), ctypes.byref(out_len))
            try:
                raw_resp = ctypes.string_at(out_buf, out_len.value)
            finally:
                if out_buf:
                    lib.plist.plist_mem_free(out_buf)
        finally:
            lib.plist.plist_free(resp_node)

        resp = plistlib.loads(raw_resp)
        png_data = resp.get("pngData") if isinstance(resp, dict) else None
        if not png_data:
            raise RuntimeError(f"No pngData in springboardservices response: {resp}")

        output_path.parent.mkdir(parents=True, exist_ok=True)
        output_path.write_bytes(png_data)
        return resolved_mode, len(png_data)
    finally:
        if plist_client:
            lib.imob.property_list_service_client_free(plist_client)
        if svc_desc:
            lib.imob.lockdownd_service_descriptor_free(svc_desc)
        if lockdown:
            lib.imob.lockdownd_client_free(lockdown)
        if dev:
            lib.imob.idevice_free(dev)


def main() -> int:
    p = argparse.ArgumentParser(
        description="Capture iPhone homescreen/lockscreen PNG preview via SpringBoardServices (no Developer Mode required).",
        formatter_class=argparse.RawDescriptionHelpFormatter,
        epilog=(
            "Examples:\n"
            "  litunes_springboard.py -m homescreen -o /tmp/home.png\n"
            "  litunes_springboard.py -m lockscreen -o /tmp/lock.png"
        ),
    )
    p.add_argument("-u", "--udid", help="Target device UDID (optional)")
    p.add_argument(
        "-m",
        "--mode",
        choices=["homescreen", "lockscreen", "auto"],
        default="homescreen",
        help="Wallpaper preview target (default: %(default)s)",
    )
    p.add_argument("-o", "--output", default="/tmp/iphone_preview.png", help="Output PNG path (default: %(default)s)")
    args = p.parse_args()
    mode, size = capture_screen_preview(Path(args.output), mode=args.mode, udid=args.udid)
    print(f"Saved {mode} preview: {args.output} ({size:,} bytes)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
