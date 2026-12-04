#!/usr/bin/env python3
"""
LiTunes - Extended Hardware, USB Cable/Charger, Network Discovery & iOS-Version-Aware
Photos.sqlite Diagnostics.

Combines clean diagnostic ideas into one modular CLI:
  - `cable`     : Inspect connected USB cable/charger negotiation & adapter details
  - `network`   : Discover paired iPhones reachable over Wi-Fi (`idevice_id -n`)
  - `gallery`   : Query `/PhotoData/Photos.sqlite` over AFC across iOS 6–27+ schemas
                  (dynamically adapts `ZASSET` vs `ZGENERICASSET` & album join tables)
  - `speedtest` : Measure AFC USB/Wi-Fi upload & download speed (MiB/s) cleanly

Requirements:
  - `idevice_id`, `idevicediagnostics` (`libimobiledevice`)
  - `litunes_camera.py` (AFC session)

Examples:
  ./litunes_diagnose.py cable
  ./litunes_diagnose.py network
  ./litunes_diagnose.py gallery
  ./litunes_diagnose.py speedtest --mb 16
"""

from __future__ import annotations

import argparse
import json
import plistlib
import sqlite3
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import Any

from litunes_camera import AfcSession


def _run_plist(cmd: list[str]) -> Any:
    res = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False)
    if res.returncode != 0 or b"<?xml" not in res.stdout:
        return None
    raw = res.stdout[res.stdout.find(b"<?xml") :]
    return plistlib.loads(raw)


def cmd_cable(args: argparse.Namespace) -> int:
    cmd = ["idevicediagnostics"]
    if args.udid:
        cmd.extend(["-u", args.udid])
    cmd.extend(["ioregentry", "AppleSmartBattery"])
    parsed = None
    for attempt in range(3):
        parsed = _run_plist(cmd)
        if isinstance(parsed, dict):
            break
        if attempt < 2:
            time.sleep(1.0)
    if not isinstance(parsed, dict):
        print("Failed to read AppleSmartBattery IORegistry.", file=sys.stderr)
        return 1
    reg = parsed.get("IORegistry", parsed)
    adapter = reg.get("AdapterDetails", {})
    raw_adapters = reg.get("AppleRawAdapterDetails", [])
    out = {
        "ExternalConnected": reg.get("ExternalConnected"),
        "ExternalChargeCapable": reg.get("ExternalChargeCapable"),
        "IsCharging": reg.get("IsCharging"),
        "Voltage_mV": reg.get("Voltage"),
        "InstantAmperage_mA": reg.get("InstantAmperage"),
        "ActiveAdapter": adapter,
        "AllAdapters": raw_adapters,
    }
    if args.json:
        print(json.dumps(out, indent=2, default=str))
        return 0
    print("=== USB Cable / Power Negotiation ===")
    print(f"  ExternalConnected:     {out['ExternalConnected']}")
    print(f"  ExternalChargeCapable: {out['ExternalChargeCapable']}")
    print(f"  IsCharging:            {out['IsCharging']}")
    print(f"  Voltage / Amperage:    {out['Voltage_mV']} mV / {out['InstantAmperage_mA']} mA")
    if isinstance(adapter, dict) and adapter:
        print(
            f"  Active Adapter:        {adapter.get('Description', '?')} "
            f"({adapter.get('Watts', '?')} W, {adapter.get('AdapterVoltage', '?')} mV, "
            f"max {adapter.get('Current', '?')} mA, wireless={adapter.get('IsWireless', False)})"
        )
    return 0


def cmd_network(_args: argparse.Namespace) -> int:
    res = subprocess.run(["idevice_id", "-n"], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, check=False)
    lines = [l.strip() for l in res.stdout.splitlines() if l.strip()]
    print(f"Network (Wi-Fi) paired iOS devices ({len(lines)}):")
    for l in lines:
        print(f"  {l}")
    return 0


def _inspect_photos_sqlite(db_path: Path) -> dict[str, Any]:
    con = sqlite3.connect(str(db_path))
    tables = {r[0] for r in con.execute("SELECT name FROM sqlite_master WHERE type='table'")}
    asset_tbl = "ZASSET" if "ZASSET" in tables else ("ZGENERICASSET" if "ZGENERICASSET" in tables else None)
    if not asset_tbl:
        con.close()
        return {"error": "No ZASSET or ZGENERICASSET table found"}

    cols = {r[1] for r in con.execute(f"PRAGMA table_info({asset_tbl})")}
    has_trash = "ZTRASHEDSTATE" in cols
    has_vis = "ZVISIBILITYSTATE" in cols
    has_hidden = "ZHIDDEN" in cols
    has_fav = "ZFAVORITE" in cols

    vis_cond = []
    if has_trash:
        vis_cond.append("ZTRASHEDSTATE = 0")
    if has_vis:
        vis_cond.append("ZVISIBILITYSTATE = 0")
    if has_hidden:
        vis_cond.append("ZHIDDEN = 0")
    where_vis = " AND ".join(vis_cond) if vis_cond else "1=1"

    total_visible = con.execute(
        f"SELECT COUNT(*) FROM {asset_tbl} WHERE {where_vis} AND ZDIRECTORY IS NOT NULL AND ZFILENAME IS NOT NULL"
    ).fetchone()[0]
    favorites = (
        con.execute(f"SELECT COUNT(*) FROM {asset_tbl} WHERE {where_vis} AND ZFAVORITE = 1").fetchone()[0]
        if has_fav
        else 0
    )
    trashed = (
        con.execute(f"SELECT COUNT(*) FROM {asset_tbl} WHERE ZTRASHEDSTATE = 1").fetchone()[0]
        if has_trash
        else 0
    )
    hidden = (
        con.execute(
            f"SELECT COUNT(*) FROM {asset_tbl} WHERE ZTRASHEDSTATE = 0 AND (ZVISIBILITYSTATE = 1 OR ZHIDDEN = 1)"
        ).fetchone()[0]
        if (has_trash and (has_vis or has_hidden))
        else 0
    )

    albums: list[dict[str, Any]] = []
    if "ZGENERICALBUM" in tables:
        alb_cols = {r[1] for r in con.execute("PRAGMA table_info(ZGENERICALBUM)")}
        cnt_expr = "ZCACHEDCOUNT" if "ZCACHEDCOUNT" in alb_cols else "0"
        trash_expr = "AND ZTRASHEDSTATE = 0" if "ZTRASHEDSTATE" in alb_cols else ""
        for row in con.execute(
            f"SELECT Z_PK, ZTITLE, {cnt_expr} FROM ZGENERICALBUM WHERE ZTITLE IS NOT NULL AND TRIM(ZTITLE) <> '' {trash_expr} ORDER BY Z_PK"
        ):
            albums.append({"id": row[0], "title": row[1], "count": row[2]})

    con.close()
    return {
        "schema_table": asset_tbl,
        "recents_visible": total_visible,
        "favorites": favorites,
        "hidden": hidden,
        "recently_deleted": trashed,
        "albums": albums,
    }


def cmd_gallery(args: argparse.Namespace) -> int:
    with tempfile.TemporaryDirectory(prefix="litunes_photosql_") as tmp:
        tmp_dir = Path(tmp)
        db_local = tmp_dir / "Photos.sqlite"
        with AfcSession(args.udid) as afc:
            afc.download_file("/PhotoData/Photos.sqlite", db_local)
            for suffix in ("-wal", "-shm"):
                try:
                    afc.download_file(f"/PhotoData/Photos.sqlite{suffix}", tmp_dir / f"Photos.sqlite{suffix}")
                except Exception:
                    pass
        summary = _inspect_photos_sqlite(db_local)

    if args.json:
        print(json.dumps(summary, indent=2, ensure_ascii=False))
        return 0

    print(f"=== Photos.sqlite Summary (table={summary.get('schema_table')}) ===")
    print(f"  Recents (visible):  {summary.get('recents_visible', 0)}")
    print(f"  Favorites:          {summary.get('favorites', 0)}")
    print(f"  Hidden:             {summary.get('hidden', 0)}")
    print(f"  Recently Deleted:   {summary.get('recently_deleted', 0)}")
    albums = summary.get("albums", [])
    print(f"  Albums ({len(albums)}):")
    for a in albums:
        print(f"    [{a['id']}] {a['title']} ({a['count']})")
    return 0


def cmd_speedtest(args: argparse.Namespace) -> int:
    with AfcSession(args.udid) as afc:
        up, down = afc.benchmark_transfer(size_mb=args.mb)
    if args.json:
        print(json.dumps({"size_mb": args.mb, "upload_mib_s": round(up, 2), "download_mib_s": round(down, 2)}, indent=2))
        return 0
    print(f"=== AFC Transfer Speed Test ({args.mb} MiB) ===")
    print(f"  Upload:   {up:.2f} MiB/s")
    print(f"  Download: {down:.2f} MiB/s")
    return 0


def main() -> int:
    p = argparse.ArgumentParser(
        description="LiTunes extended USB cable/power, Wi-Fi discovery, AFC speedtest, and cross-iOS Photos.sqlite diagnostics.",
        formatter_class=argparse.RawDescriptionHelpFormatter,
        epilog=(
            "Examples:\n"
            "  litunes_diagnose.py cable\n"
            "  litunes_diagnose.py network\n"
            "  litunes_diagnose.py gallery\n"
            "  litunes_diagnose.py speedtest --mb 16"
        ),
    )
    p.add_argument("-u", "--udid", help="Target device UDID (optional)")
    sub = p.add_subparsers(dest="command", required=True)

    p_cab = sub.add_parser("cable", help="Inspect USB cable / charger negotiation details")
    p_cab.add_argument("--json", action="store_true", help="Print JSON output")
    p_cab.set_defaults(func=cmd_cable)

    sub.add_parser("network", help="Discover Wi-Fi paired iOS devices (idevice_id -n)").set_defaults(func=cmd_network)

    p_gal = sub.add_parser("gallery", help="Inspect Photos.sqlite albums & counts across iOS 6-27+")
    p_gal.add_argument("--json", action="store_true", help="Print JSON output")
    p_gal.set_defaults(func=cmd_gallery)

    p_spd = sub.add_parser("speedtest", help="Benchmark AFC upload/download transfer speed")
    p_spd.add_argument("--mb", type=int, default=16, help="Test payload size in MiB (default: %(default)s)")
    p_spd.add_argument("--json", action="store_true", help="Print JSON output")
    p_spd.set_defaults(func=cmd_speedtest)

    args = p.parse_args()
    return args.func(args)


if __name__ == "__main__":
    sys.exit(main())
