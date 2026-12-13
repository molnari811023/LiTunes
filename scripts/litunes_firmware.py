#!/usr/bin/env python3
"""
LiTunes - Device Mode Detector (Normal / Recovery / DFU), IPSW Firmware Lister,
Resumable SHA1-Verified Downloader, and Guarded `idevicerestore` Wrapper.

Adopts the Normal/Recovery/DFU + `api.ipsw.me` lookup workflow cleanly:
  - `status`    : Detect Normal (`idevice_id`), Recovery (`irecovery -q` / USB PID `1281`),
                  or DFU (USB PID `1227`), and resolve marketing name via `ipsw.me`
  - `list`      : Query `api.ipsw.me/v4/device/<ProductType>?type=ipsw` for signed/all IPSWs
  - `download`  : Resumable HTTP download with SHA1 verification
  - `update`    : Guarded `idevicerestore -u` (keep user data, requires `--yes`)
  - `restore`   : Guarded `idevicerestore -e` (ERASES device, requires `--yes`)
  - `udev-rule` : Print the udev rule for rootless Recovery/DFU USB access

Requirements:
  - `idevice_id`, `ideviceinfo` (`libimobiledevice`)
  - `irecovery` & `idevicerestore` (optional; only needed for Recovery/DFU/flashing)

Examples:
  ./litunes_firmware.py status
  ./litunes_firmware.py list --signed
  ./litunes_firmware.py list --product iPhone16,2
  ./litunes_firmware.py udev-rule
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import plistlib
import re
import shutil
import subprocess
import sys
import time
import urllib.request
from pathlib import Path
from typing import Any

CACHE_DIR = Path(os.environ.get("XDG_CACHE_HOME", Path.home() / ".cache")) / "litunes"
IPSW_DEVICES_CACHE = CACHE_DIR / "ipsw_devices.json"
USER_AGENT = "LiTunes/1.0"
CACHE_TTL_SECS = 7 * 24 * 3600


def _http_json(url: str, timeout: int = 15) -> Any:
    req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        return json.loads(resp.read().decode("utf-8"))


def _get_all_devices_cached() -> list[dict[str, Any]]:
    CACHE_DIR.mkdir(parents=True, exist_ok=True)
    if IPSW_DEVICES_CACHE.is_file():
        age = time.time() - IPSW_DEVICES_CACHE.stat().st_mtime
        if age < CACHE_TTL_SECS:
            try:
                return json.loads(IPSW_DEVICES_CACHE.read_text(encoding="utf-8"))
            except Exception:
                pass
    data = _http_json("https://api.ipsw.me/v4/devices")
    IPSW_DEVICES_CACHE.write_text(json.dumps(data), encoding="utf-8")
    return data


def resolve_marketing_name(product_type: str) -> str:
    try:
        for d in _get_all_devices_cached():
            if d.get("identifier") == product_type:
                return d.get("name", product_type)
    except Exception:
        pass
    return product_type


def lookup_cpid_bdid(cpid_hex: str, bdid_hex: str) -> dict[str, Any] | None:
    cpid_i = int(cpid_hex, 16)
    bdid_i = int(bdid_hex, 16)
    for d in _get_all_devices_cached():
        for b in d.get("boards", []):
            if b.get("cpid") == cpid_i and b.get("bdid") == bdid_i:
                return {
                    "identifier": d.get("identifier"),
                    "name": d.get("name"),
                    "boardconfig": b.get("boardconfig"),
                }
    return None


def _scan_sysfs_apple_usb() -> list[dict[str, str]]:
    found = []
    usb_root = Path("/sys/bus/usb/devices")
    if not usb_root.exists():
        return found
    for dev in usb_root.iterdir():
        vid_f = dev / "idVendor"
        pid_f = dev / "idProduct"
        if not (vid_f.is_file() and pid_f.is_file()):
            continue
        vid = vid_f.read_text(errors="replace").strip().lower()
        pid = pid_f.read_text(errors="replace").strip().lower()
        if vid != "05ac":
            continue
        serial = (dev / "serial").read_text(errors="replace").strip() if (dev / "serial").is_file() else ""
        mode = "DFU" if pid == "1227" else ("Recovery" if pid == "1281" else "Normal/Other")
        info: dict[str, str] = {"vid": vid, "pid": pid, "mode": mode, "serial": serial}
        m_cpid = re.search(r"CPID:([0-9A-Fa-f]+)", serial)
        m_bdid = re.search(r"BDID:([0-9A-Fa-f]+)", serial)
        if m_cpid:
            info["cpid"] = m_cpid.group(1)
        if m_bdid:
            info["bdid"] = m_bdid.group(1)
        found.append(info)
    return found


def detect_device(udid: str | None = None) -> dict[str, Any]:
    if shutil.which("idevice_id") and shutil.which("ideviceinfo"):
        res = subprocess.run(["idevice_id", "-l"], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, check=False)
        udids = [u.strip() for u in res.stdout.splitlines() if u.strip()]
        if udids:
            target = udid or udids[0]
            info_res = subprocess.run(["ideviceinfo", "-u", target, "-x"], stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False)
            product = ""
            ios_ver = ""
            build = ""
            if info_res.returncode == 0 and b"<?xml" in info_res.stdout:
                raw = info_res.stdout[info_res.stdout.find(b"<?xml") :]
                parsed = plistlib.loads(raw)
                if isinstance(parsed, dict):
                    product = str(parsed.get("ProductType", ""))
                    ios_ver = str(parsed.get("ProductVersion", ""))
                    build = str(parsed.get("BuildVersion", ""))
            return {
                "mode": "Normal",
                "udid": target,
                "product_type": product,
                "marketing_name": resolve_marketing_name(product) if product else "",
                "ios_version": ios_ver,
                "build_version": build,
            }

    # Check Recovery / DFU via irecovery or sysfs
    usb_devs = [u for u in _scan_sysfs_apple_usb() if u["mode"] in ("Recovery", "DFU")]
    if usb_devs:
        u = usb_devs[0]
        matched = lookup_cpid_bdid(u["cpid"], u["bdid"]) if ("cpid" in u and "bdid" in u) else None
        return {
            "mode": u["mode"],
            "usb_pid": u["pid"],
            "cpid": u.get("cpid", ""),
            "bdid": u.get("bdid", ""),
            "product_type": matched.get("identifier", "") if matched else "",
            "marketing_name": matched.get("name", "") if matched else "",
            "boardconfig": matched.get("boardconfig", "") if matched else "",
        }
    return {"mode": "Disconnected"}


def cmd_status(args: argparse.Namespace) -> int:
    st = detect_device(args.udid)
    if args.json:
        print(json.dumps(st, indent=2))
        return 0 if st["mode"] != "Disconnected" else 1
    print(f"Mode: {st['mode']}")
    for k, v in st.items():
        if k != "mode" and v:
            print(f"  {k}: {v}")
    return 0 if st["mode"] != "Disconnected" else 1


def _resolve_product_arg(args: argparse.Namespace) -> str:
    if getattr(args, "product", None):
        return args.product
    st = detect_device(args.udid)
    pt = st.get("product_type")
    if not pt:
        raise RuntimeError("No connected device with ProductType found; pass --product (e.g. iPhone16,2)")
    return pt


def cmd_list(args: argparse.Namespace) -> int:
    pt = _resolve_product_arg(args)
    data = _http_json(f"https://api.ipsw.me/v4/device/{pt}?type=ipsw")
    fws = data.get("firmwares", [])
    if args.signed:
        fws = [f for f in fws if f.get("signed")]
    print(f"{data.get('name', pt)} ({pt}) — {len(fws)} firmware(s):")
    for f in fws[: args.limit]:
        signed = "SIGNED" if f.get("signed") else "unsigned"
        sz_gb = (f.get("filesize", 0) or 0) / (1024**3)
        print(f"  iOS {f.get('version'):8s} ({f.get('buildid'):8s})  [{signed:8s}]  {sz_gb:.2f} GB  sha1={f.get('sha1sum')}")
    return 0


def cmd_download(args: argparse.Namespace) -> int:
    pt = _resolve_product_arg(args)
    data = _http_json(f"https://api.ipsw.me/v4/device/{pt}?type=ipsw")
    fws = [f for f in data.get("firmwares", []) if f.get("version") == args.version or f.get("buildid") == args.version]
    if not fws:
        raise RuntimeError(f"Firmware {args.version} not found for {pt}")
    fw = fws[0]
    url = fw["url"]
    expected_sha1 = (fw.get("sha1sum") or "").lower()
    out_dir = Path(args.output_dir).expanduser().resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    dest = out_dir / Path(url.split("?")[0]).name

    existing = dest.stat().st_size if dest.exists() else 0
    headers = {"User-Agent": USER_AGENT}
    if existing > 0:
        headers["Range"] = f"bytes={existing}-"
    req = urllib.request.Request(url, headers=headers)
    with urllib.request.urlopen(req, timeout=60) as resp:
        mode = "ab" if (existing > 0 and resp.status == 206) else "wb"
        with dest.open(mode) as fout:
            while True:
                chunk = resp.read(1024 * 1024)
                if not chunk:
                    break
                fout.write(chunk)

    if expected_sha1:
        h = hashlib.sha1()
        with dest.open("rb") as fin:
            while True:
                chunk = fin.read(1024 * 1024)
                if not chunk:
                    break
                h.update(chunk)
        got = h.hexdigest().lower()
        if got != expected_sha1:
            raise RuntimeError(f"SHA1 mismatch for {dest}: expected {expected_sha1}, got {got}")
    print(f"Downloaded and verified: {dest} (sha1={expected_sha1})")
    return 0


def _run_idevicerestore(args: argparse.Namespace, erase: bool) -> int:
    if not args.yes:
        print("Refusing to run idevicerestore without --yes.", file=sys.stderr)
        return 2
    if not shutil.which("idevicerestore"):
        print("idevicerestore is not installed.", file=sys.stderr)
        return 1
    cmd = ["idevicerestore"]
    if args.udid:
        cmd.extend(["-u", args.udid])
    cmd.append("-e" if erase else "-u")
    if args.ipsw:
        cmd.append(args.ipsw)
    else:
        cmd.append("-l")
    return subprocess.call(cmd)


def cmd_udev_rule(_args: argparse.Namespace) -> int:
    print(
        '# Save to /etc/udev/rules.d/39-litunes-ios.rules and run:\n'
        '#   sudo udevadm control --reload-rules && sudo udevadm trigger\n'
        'SUBSYSTEM=="usb", ATTR{idVendor}=="05ac", ATTR{idProduct}=="1227", MODE="0666", GROUP="plugdev"\n'
        'SUBSYSTEM=="usb", ATTR{idVendor}=="05ac", ATTR{idProduct}=="1281", MODE="0666", GROUP="plugdev"'
    )
    return 0


def main() -> int:
    p = argparse.ArgumentParser(
        description="LiTunes device mode detector (Normal/Recovery/DFU), ipsw.me browser, and guarded idevicerestore wrapper.",
        formatter_class=argparse.RawDescriptionHelpFormatter,
        epilog=(
            "Examples:\n"
            "  litunes_firmware.py status\n"
            "  litunes_firmware.py list --signed\n"
            "  litunes_firmware.py download 27.2.1 ./ipsw\n"
            "  litunes_firmware.py udev-rule"
        ),
    )
    p.add_argument("-u", "--udid", help="Target device UDID (optional)")
    sub = p.add_subparsers(dest="command", required=True)

    p_st = sub.add_parser("status", help="Detect Normal/Recovery/DFU mode & marketing name")
    p_st.add_argument("--json", action="store_true", help="Print JSON output")
    p_st.set_defaults(func=cmd_status)

    p_ls = sub.add_parser("list", help="List IPSW firmwares from api.ipsw.me")
    p_ls.add_argument("--product", help="Override ProductType (e.g. iPhone16,2)")
    p_ls.add_argument("--signed", action="store_true", help="Show only currently signed firmwares")
    p_ls.add_argument("-n", "--limit", type=int, default=15, help="Max entries to display (default: %(default)s)")
    p_ls.set_defaults(func=cmd_list)

    p_dl = sub.add_parser("download", help="Download IPSW with resume & SHA1 verification")
    p_dl.add_argument("version", help="iOS version or build ID (e.g. 27.2.1)")
    p_dl.add_argument("output_dir", help="Destination directory")
    p_dl.add_argument("--product", help="Override ProductType")
    p_dl.set_defaults(func=cmd_download)

    p_up = sub.add_parser("update", help="Update iOS keeping user data (requires --yes)")
    p_up.add_argument("--ipsw", help="Path to local .ipsw (uses -l latest if omitted)")
    p_up.add_argument("--yes", action="store_true", help="Confirm update")
    p_up.set_defaults(func=lambda a: _run_idevicerestore(a, erase=False))

    p_rs = sub.add_parser("restore", help="Erase & restore iOS (WIPES ALL DATA, requires --yes)")
    p_rs.add_argument("--ipsw", help="Path to local .ipsw (uses -l latest if omitted)")
    p_rs.add_argument("--yes", action="store_true", help="Confirm destructive restore")
    p_rs.set_defaults(func=lambda a: _run_idevicerestore(a, erase=True))

    sub.add_parser("udev-rule", help="Print udev rule for rootless DFU/Recovery USB access").set_defaults(func=cmd_udev_rule)

    args = p.parse_args()
    try:
        return args.func(args)
    except KeyboardInterrupt:
        print("\nCancelled.", file=sys.stderr)
        return 130
    except EOFError:
        print("\nInput closed (EOF).", file=sys.stderr)
        return 1
    except Exception as exc:  # noqa: BLE001 - CLI boundary
        print(f"Error: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    try:
        sys.exit(main())
    except KeyboardInterrupt:
        sys.exit(130)
