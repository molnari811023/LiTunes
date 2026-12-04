#!/usr/bin/env python3
"""
LiTunes - Unified `idevice*` CLI Wrapper and Safe Diagnostic Runner.

Wraps `libimobiledevice` CLI utilities alongside LiTunes' SpringBoard preview
(`preview`) and encrypted backup extractor (`backup-extract`).

Safety model:
  - `test-all` ONLY runs 100% non-destructive, read-only diagnostics
    (`devices`, `pair-check`, `name`, `date`, `info`, `battery`, `apps`,
    `profiles`, `syslog`).
  - State-changing or power commands (`restart`, `shutdown`, `sleep`, `unpair`,
    `app-install`, `app-uninstall`, `enter-recovery`, `backup-restore`,
    `backup-encryption`) require an explicit `--yes` confirmation flag.

Requirements:
  - `libimobiledevice` (`idevice_id`, `idevicepair`, `idevicename`, `idevicedate`,
    `ideviceinfo`, `idevicediagnostics`, `ideviceinstaller`, `ideviceprovision`,
    `idevicesyslog`, `idevicecrashreport`, `idevicebackup2`, etc.)

Examples:
  ./litunes_idevice.py test-all
  ./litunes_idevice.py battery
  ./litunes_idevice.py info -q com.apple.disk_usage
  ./litunes_idevice.py preview -m homescreen -o /tmp/home.png
  ./litunes_idevice.py backup ./backups
  ./litunes_idevice.py backup-extract ./backups ./backup_extracted -p 1234
"""

from __future__ import annotations

import argparse
import os
import plistlib
import shutil
import subprocess
import sys
from pathlib import Path
from typing import Any


SAFE_DOMAINS = [
    ("General", None),
    ("Disk Usage", "com.apple.disk_usage"),
    ("Battery", "com.apple.mobile.battery"),
    ("Backup", "com.apple.mobile.backup"),
    ("Accessibility", "com.apple.accessibility"),
    ("International", "com.apple.international"),
    ("iTunes", "com.apple.mobile.iTunes"),
    ("Restrictions", "com.apple.mobile.restriction"),
]


def _base_cmd(tool: str, udid: str | None = None) -> list[str]:
    if not shutil.which(tool):
        raise FileNotFoundError(f"Required tool not found in PATH: {tool}")
    cmd = [tool]
    if udid:
        cmd.extend(["-u", udid])
    return cmd


def _run(cmd: list[str], timeout: int = 30) -> subprocess.CompletedProcess[bytes]:
    return subprocess.run(
        cmd,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        timeout=timeout,
        check=False,
    )


def _decode(data: bytes) -> str:
    return data.decode("utf-8", errors="replace").strip()


def _parse_plist_bytes(data: bytes) -> Any:
    if not data.strip():
        return None
    # Some tools print warnings before <?xml ...>
    idx = data.find(b"<?xml")
    if idx > 0:
        data = data[idx:]
    return plistlib.loads(data)


def cmd_devices(_args: argparse.Namespace) -> int:
    res = _run(["idevice_id", "-l"])
    out = _decode(res.stdout)
    err = _decode(res.stderr)
    if res.returncode != 0:
        print(err or "No devices / usbmuxd unavailable", file=sys.stderr)
        return res.returncode
    if not out:
        print("No iOS devices connected.")
        return 1
    for line in out.splitlines():
        print(line.strip())
    return 0


def cmd_pair_check(args: argparse.Namespace) -> int:
    res = _run(_base_cmd("idevicepair", args.udid) + ["validate"])
    out = _decode(res.stdout) or _decode(res.stderr)
    print(out)
    return res.returncode


def cmd_name(args: argparse.Namespace) -> int:
    res = _run(_base_cmd("idevicename", args.udid))
    out = _decode(res.stdout)
    if res.returncode != 0:
        print(_decode(res.stderr), file=sys.stderr)
        return res.returncode
    print(out)
    return 0


def cmd_date(args: argparse.Namespace) -> int:
    res = _run(_base_cmd("idevicedate", args.udid))
    out = _decode(res.stdout)
    if res.returncode != 0:
        print(_decode(res.stderr), file=sys.stderr)
        return res.returncode
    print(out)
    return 0


def _fmt_bytes(val: Any) -> str:
    if not isinstance(val, (int, float)):
        return str(val)
    gb = val / (1024**3)
    return f"{gb:.2f} GB ({val:,} B)"


def cmd_info(args: argparse.Namespace) -> int:
    if args.raw:
        cmd = _base_cmd("ideviceinfo", args.udid)
        if args.domain:
            cmd.extend(["-q", args.domain])
        res = _run(cmd)
        sys.stdout.buffer.write(res.stdout)
        if res.returncode != 0:
            sys.stderr.buffer.write(res.stderr)
        return res.returncode

    domains = (
        [(args.domain, args.domain)]
        if args.domain
        else SAFE_DOMAINS
    )
    overall_rc = 0
    for title, dom in domains:
        cmd = _base_cmd("ideviceinfo", args.udid) + ["-x"]
        if dom:
            cmd.extend(["-q", dom])
        res = _run(cmd)
        if res.returncode != 0:
            print(f"[{title}] ERROR: {_decode(res.stderr)}", file=sys.stderr)
            overall_rc = res.returncode
            continue
        try:
            data = _parse_plist_bytes(res.stdout) or {}
        except Exception as exc:
            print(f"[{title}] Plist parse error: {exc}", file=sys.stderr)
            overall_rc = 1
            continue

        print(f"=== {title} ===")
        if dom is None:
            keys = [
                "DeviceName",
                "ProductType",
                "ProductVersion",
                "BuildVersion",
                "HardwareModel",
                "SerialNumber",
                "UniqueDeviceID",
                "WiFiAddress",
                "BluetoothAddress",
                "CPUArchitecture",
                "TimeZone",
            ]
            for k in keys:
                if k in data:
                    print(f"  {k}: {data[k]}")
        elif dom == "com.apple.disk_usage":
            for k in [
                "TotalDiskCapacity",
                "TotalSystemCapacity",
                "TotalDataCapacity",
                "TotalDataAvailable",
                "AmountDataAvailable",
                "AmountDataReserved",
            ]:
                if k in data:
                    print(f"  {k}: {_fmt_bytes(data[k])}")
        else:
            for k, v in sorted(data.items()):
                print(f"  {k}: {v}")
    return overall_rc


def cmd_battery(args: argparse.Namespace) -> int:
    res = _run(_base_cmd("idevicediagnostics", args.udid) + ["ioregentry", "AppleSmartBattery"])
    if res.returncode != 0:
        print(_decode(res.stderr) or _decode(res.stdout), file=sys.stderr)
        return res.returncode
    try:
        parsed = _parse_plist_bytes(res.stdout)
    except Exception as exc:
        print(f"Plist parse error: {exc}", file=sys.stderr)
        return 1

    if args.raw:
        print(parsed)
        return 0

    entry = parsed.get("IORegistry", parsed) if isinstance(parsed, dict) else {}
    bd = entry.get("BatteryData", {}) if isinstance(entry.get("BatteryData"), dict) else {}
    design = entry.get("DesignCapacity") or bd.get("DesignCapacity")
    nominal = entry.get("NominalChargeCapacity") or bd.get("NominalChargeCapacity") or bd.get("FullChargeCapacity")
    raw_current = entry.get("AppleRawCurrentCapacity") or bd.get("AppleRawCurrentCapacity")
    health = f"{(nominal / design * 100):.1f}%" if design and nominal else "n/a"
    fields = [
        ("CycleCount", entry.get("CycleCount") or bd.get("CycleCount")),
        ("DesignCapacity (mAh)", design),
        ("NominalChargeCapacity (mAh)", nominal),
        ("Battery Health", health),
        ("CurrentCapacity (%)", entry.get("CurrentCapacity")),
        ("AppleRawCurrentCapacity (mAh)", raw_current),
        ("Voltage (mV)", entry.get("Voltage")),
        ("InstantAmperage (mA)", entry.get("InstantAmperage")),
        ("Temperature (0.01 C)", entry.get("Temperature")),
        ("IsCharging", entry.get("IsCharging")),
        ("ExternalConnected", entry.get("ExternalConnected")),
        ("Serial", entry.get("Serial")),
        ("AdapterDetails", entry.get("AdapterDetails")),
    ]
    print("=== Battery (AppleSmartBattery) ===")
    for k, v in fields:
        if v is not None:
            print(f"  {k}: {v}")
    return 0


def cmd_apps(args: argparse.Namespace) -> int:
    cmd = _base_cmd("ideviceinstaller", args.udid) + ["list", "-o", "xml"]
    if args.all:
        cmd.append("--all")
    res = _run(cmd, timeout=60)
    if res.returncode != 0:
        # Fallback to legacy flags (-l -o xml) if needed
        cmd_legacy = _base_cmd("ideviceinstaller", args.udid) + ["-l", "-o", "xml"]
        if args.all:
            cmd_legacy.extend(["-o", "list_all"])
        res = _run(cmd_legacy, timeout=60)
    if res.returncode != 0:
        print(_decode(res.stderr) or _decode(res.stdout), file=sys.stderr)
        return res.returncode

    try:
        apps = _parse_plist_bytes(res.stdout) or []
    except Exception as exc:
        print(f"Plist parse error: {exc}", file=sys.stderr)
        return 1

    print(f"Installed apps ({len(apps)}):")
    for app in sorted(
        apps,
        key=lambda a: (a.get("CFBundleDisplayName") or a.get("CFBundleName") or "").lower(),
    ):
        name = app.get("CFBundleDisplayName") or app.get("CFBundleName") or "?"
        bid = app.get("CFBundleIdentifier") or "?"
        ver = app.get("CFBundleShortVersionString") or app.get("CFBundleVersion") or "?"
        print(f"  {name} ({ver})  [{bid}]")
    return 0


def cmd_profiles(args: argparse.Namespace) -> int:
    res = _run(_base_cmd("ideviceprovision", args.udid) + ["list"])
    out = _decode(res.stdout)
    err = _decode(res.stderr)
    if out:
        print(out)
    if res.returncode != 0 and err:
        print(err, file=sys.stderr)
    return res.returncode


def cmd_syslog(args: argparse.Namespace) -> int:
    cmd = _base_cmd("idevicesyslog", args.udid)
    if args.process:
        cmd.extend(["-p", args.process])
    if args.match:
        cmd.extend(["-m", args.match])

    proc = subprocess.Popen(
        cmd,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        errors="replace",
    )
    count = 0
    try:
        assert proc.stdout is not None
        for line in proc.stdout:
            print(line, end="")
            count += 1
            if args.lines and count >= args.lines:
                break
    except KeyboardInterrupt:
        pass
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=3)
        except subprocess.TimeoutExpired:
            proc.kill()
    if count == 0 and proc.stderr is not None:
        err = proc.stderr.read().strip()
        if err:
            print(err, file=sys.stderr)
            return 1
    return 0 if (count > 0 or not args.lines) else 1


def cmd_crashlogs(args: argparse.Namespace) -> int:
    out_dir = Path(args.output).expanduser().resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    # -k keeps crash reports on the device (non-destructive)
    cmd = _base_cmd("idevicecrashreport", args.udid) + ["-k", str(out_dir)]
    res = _run(cmd, timeout=120)
    out = _decode(res.stdout)
    err = _decode(res.stderr)
    if out:
        print(out)
    if res.returncode != 0 and err:
        print(err, file=sys.stderr)
    return res.returncode


def cmd_backup_info(args: argparse.Namespace) -> int:
    bdir = Path(args.dir).expanduser().resolve()
    if not bdir.exists():
        print(f"Backup directory does not exist: {bdir}", file=sys.stderr)
        return 1
    cmd = _base_cmd("idevicebackup2", args.udid) + ["info", str(bdir)]
    res = _run(cmd, timeout=60)
    out = _decode(res.stdout)
    err = _decode(res.stderr)
    if out:
        print(out)
    if res.returncode != 0 and err:
        print(err, file=sys.stderr)
    return res.returncode


def cmd_backup(args: argparse.Namespace) -> int:
    bdir = Path(args.dir).expanduser().resolve()
    bdir.mkdir(parents=True, exist_ok=True)
    cmd = _base_cmd("idevicebackup2", args.udid) + ["backup", str(bdir)]
    return subprocess.call(cmd)


def cmd_restart(args: argparse.Namespace) -> int:
    if not args.yes:
        print("Refusing to restart without --yes flag.", file=sys.stderr)
        return 2
    res = _run(_base_cmd("idevicediagnostics", args.udid) + ["restart"])
    out = _decode(res.stdout) or _decode(res.stderr)
    if out:
        print(out)
    return res.returncode


def cmd_shutdown(args: argparse.Namespace) -> int:
    if not args.yes:
        print("Refusing to shut down without --yes flag.", file=sys.stderr)
        return 2
    res = _run(_base_cmd("idevicediagnostics", args.udid) + ["shutdown"])
    out = _decode(res.stdout) or _decode(res.stderr)
    if out:
        print(out)
    return res.returncode


def cmd_sleep(args: argparse.Namespace) -> int:
    if not args.yes:
        print("Refusing to sleep device without --yes flag.", file=sys.stderr)
        return 2
    res = _run(_base_cmd("idevicediagnostics", args.udid) + ["sleep"])
    out = _decode(res.stdout) or _decode(res.stderr)
    if out:
        print(out)
    return res.returncode


def cmd_pair(args: argparse.Namespace) -> int:
    res = _run(_base_cmd("idevicepair", args.udid) + ["pair"])
    out = _decode(res.stdout) or _decode(res.stderr)
    print(out)
    return res.returncode


def cmd_unpair(args: argparse.Namespace) -> int:
    if not args.yes:
        print("Refusing to unpair without --yes flag.", file=sys.stderr)
        return 2
    res = _run(_base_cmd("idevicepair", args.udid) + ["unpair"])
    out = _decode(res.stdout) or _decode(res.stderr)
    print(out)
    return res.returncode


def cmd_app_install(args: argparse.Namespace) -> int:
    if not args.yes:
        print("Refusing to install app without --yes flag.", file=sys.stderr)
        return 2
    cmd = _base_cmd("ideviceinstaller", args.udid) + ["install", args.ipa]
    return subprocess.call(cmd)


def cmd_app_uninstall(args: argparse.Namespace) -> int:
    if not args.yes:
        print("Refusing to uninstall app without --yes flag.", file=sys.stderr)
        return 2
    cmd = _base_cmd("ideviceinstaller", args.udid) + ["uninstall", args.bundle_id]
    return subprocess.call(cmd)


def cmd_screenshot(args: argparse.Namespace) -> int:
    cmd = _base_cmd("idevicescreenshot", args.udid)
    if args.output:
        cmd.append(args.output)
    res = _run(cmd)
    out = _decode(res.stdout) or _decode(res.stderr)
    if out:
        print(out)
    return res.returncode


def cmd_set_location(args: argparse.Namespace) -> int:
    cmd = _base_cmd("idevicesetlocation", args.udid)
    if args.reset:
        cmd.append("reset")
    else:
        cmd.extend(["--", str(args.lat), str(args.lon)])
    res = _run(cmd)
    out = _decode(res.stdout) or _decode(res.stderr)
    if out:
        print(out)
    return res.returncode


def cmd_enter_recovery(args: argparse.Namespace) -> int:
    if not args.yes:
        print("Refusing to enter recovery mode without --yes flag.", file=sys.stderr)
        return 2
    if not args.udid:
        print("UDID (-u/--udid) is required for enter-recovery.", file=sys.stderr)
        return 2
    res = _run(["ideviceenterrecovery", args.udid])
    out = _decode(res.stdout) or _decode(res.stderr)
    if out:
        print(out)
    return res.returncode


def cmd_backup_restore(args: argparse.Namespace) -> int:
    if not args.yes:
        print("Refusing to restore backup without --yes flag.", file=sys.stderr)
        return 2
    bdir = Path(args.dir).expanduser().resolve()
    cmd = _base_cmd("idevicebackup2", args.udid) + ["restore", str(bdir)]
    return subprocess.call(cmd)


def cmd_backup_encryption(args: argparse.Namespace) -> int:
    if not args.yes:
        print("Refusing to change backup encryption without --yes flag.", file=sys.stderr)
        return 2
    bdir = Path(args.dir).expanduser().resolve()
    cmd = _base_cmd("idevicebackup2", args.udid) + ["encryption", args.state, str(bdir)]
    return subprocess.call(cmd)


def cmd_preview(args: argparse.Namespace) -> int:
    from litunes_springboard import capture_screen_preview

    mode, size = capture_screen_preview(
        Path(args.output), mode=args.mode, udid=args.udid
    )
    print(f"Saved {mode} preview: {args.output} ({size:,} bytes)")
    return 0


def cmd_backup_extract(args: argparse.Namespace) -> int:
    from litunes_backup import cmd_extract as _extract

    return _extract(args)


def cmd_test_all(args: argparse.Namespace) -> int:
    checks: list[tuple[str, Any, argparse.Namespace]] = [
        ("devices (idevice_id)", cmd_devices, argparse.Namespace(**vars(args))),
        ("pair-check (idevicepair)", cmd_pair_check, argparse.Namespace(**vars(args))),
        ("name (idevicename)", cmd_name, argparse.Namespace(**vars(args))),
        ("date (idevicedate)", cmd_date, argparse.Namespace(**vars(args))),
        (
            "info (ideviceinfo)",
            cmd_info,
            argparse.Namespace(**{**vars(args), "raw": False, "domain": None}),
        ),
        (
            "battery (idevicediagnostics)",
            cmd_battery,
            argparse.Namespace(**{**vars(args), "raw": False}),
        ),
        (
            "apps (ideviceinstaller)",
            cmd_apps,
            argparse.Namespace(**{**vars(args), "all": False}),
        ),
        ("profiles (ideviceprovision)", cmd_profiles, argparse.Namespace(**vars(args))),
        (
            "syslog 10 lines (idevicesyslog)",
            cmd_syslog,
            argparse.Namespace(
                **{**vars(args), "lines": 10, "process": None, "match": None}
            ),
        ),
    ]

    results: list[tuple[str, int]] = []
    for label, fn, sub_args in checks:
        print(f"\n>>> Running: {label}")
        rc = fn(sub_args)
        results.append((label, rc))
        # Stop early if no device is connected at all
        if label.startswith("devices") and rc != 0:
            break

    print("\n================ SUMMARY ================")
    failed = 0
    for label, rc in results:
        status = "OK" if rc == 0 else f"FAIL (rc={rc})"
        if rc != 0:
            failed += 1
        print(f"  [{status}] {label}")
    return 0 if failed == 0 else 1


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(
        prog="litunes_idevice.py",
        description="LiTunes unified idevice* CLI wrapper, SpringBoard preview, and backup manager.",
        formatter_class=argparse.RawDescriptionHelpFormatter,
        epilog=(
            "Examples:\n"
            "  litunes_idevice.py test-all\n"
            "  litunes_idevice.py battery\n"
            "  litunes_idevice.py apps\n"
            "  litunes_idevice.py syslog -n 50\n"
            "  litunes_idevice.py preview -m homescreen -o /tmp/home.png\n"
            "  litunes_idevice.py backup ./backups\n"
            "  litunes_idevice.py backup-extract ./backups ./extracted\n"
            "  litunes_idevice.py restart --yes"
        ),
    )
    p.add_argument("-u", "--udid", help="Target device UDID (optional)")
    sub = p.add_subparsers(dest="command", required=True)

    sub.add_parser("devices", help="List connected iOS device UDIDs").set_defaults(func=cmd_devices)
    sub.add_parser("pair-check", help="Validate device pairing").set_defaults(func=cmd_pair_check)
    sub.add_parser("name", help="Get device name").set_defaults(func=cmd_name)
    sub.add_parser("date", help="Get device date/time").set_defaults(func=cmd_date)

    p_info = sub.add_parser("info", help="Show device info across safe lockdownd domains")
    p_info.add_argument("-q", "--domain", help="Specific lockdownd domain")
    p_info.add_argument("--raw", action="store_true", help="Print raw ideviceinfo output")
    p_info.set_defaults(func=cmd_info)

    p_bat = sub.add_parser("battery", help="Read AppleSmartBattery diagnostics")
    p_bat.add_argument("--raw", action="store_true", help="Print raw parsed plist dict")
    p_bat.set_defaults(func=cmd_battery)

    p_apps = sub.add_parser("apps", help="List installed applications")
    p_apps.add_argument("--all", action="store_true", help="Include system apps")
    p_apps.set_defaults(func=cmd_apps)

    sub.add_parser("profiles", help="List provisioning profiles").set_defaults(func=cmd_profiles)

    p_sys = sub.add_parser("syslog", help="Stream live device syslog")
    p_sys.add_argument("-n", "--lines", type=int, default=0, help="Stop after N lines (0 = unlimited)")
    p_sys.add_argument("-p", "--process", help="Filter by process name")
    p_sys.add_argument("-m", "--match", help="Filter by substring")
    p_sys.set_defaults(func=cmd_syslog)

    p_crash = sub.add_parser("crashlogs", help="Copy crash reports to local dir (keeps on device)")
    p_crash.add_argument("output", help="Destination directory")
    p_crash.set_defaults(func=cmd_crashlogs)

    p_binfo = sub.add_parser("backup-info", help="Inspect an existing local backup directory")
    p_binfo.add_argument("dir", help="Backup root directory")
    p_binfo.set_defaults(func=cmd_backup_info)

    p_bkp = sub.add_parser("backup", help="Run incremental idevicebackup2 backup")
    p_bkp.add_argument("dir", help="Backup root directory")
    p_bkp.set_defaults(func=cmd_backup)

    p_rst = sub.add_parser("restart", help="Restart device (requires --yes)")
    p_rst.add_argument("--yes", action="store_true", help="Confirm device restart")
    p_rst.set_defaults(func=cmd_restart)

    p_shd = sub.add_parser("shutdown", help="Shut down device (requires --yes)")
    p_shd.add_argument("--yes", action="store_true", help="Confirm device shutdown")
    p_shd.set_defaults(func=cmd_shutdown)

    p_slp = sub.add_parser("sleep", help="Put device to sleep (requires --yes)")
    p_slp.add_argument("--yes", action="store_true", help="Confirm sleep")
    p_slp.set_defaults(func=cmd_sleep)

    sub.add_parser("pair", help="Pair with connected device").set_defaults(func=cmd_pair)

    p_unp = sub.add_parser("unpair", help="Unpair device (requires --yes)")
    p_unp.add_argument("--yes", action="store_true", help="Confirm unpair")
    p_unp.set_defaults(func=cmd_unpair)

    p_inst = sub.add_parser("app-install", help="Install an .ipa app (requires --yes)")
    p_inst.add_argument("ipa", help="Path to .ipa file")
    p_inst.add_argument("--yes", action="store_true", help="Confirm app install")
    p_inst.set_defaults(func=cmd_app_install)

    p_uninst = sub.add_parser("app-uninstall", help="Uninstall an app by bundle ID (requires --yes)")
    p_uninst.add_argument("bundle_id", help="App bundle identifier")
    p_uninst.add_argument("--yes", action="store_true", help="Confirm app uninstall")
    p_uninst.set_defaults(func=cmd_app_uninstall)

    p_scr = sub.add_parser("screenshot", help="Capture screenshot (requires Developer Mode)")
    p_scr.add_argument("-o", "--output", help="Output PNG/TIFF filename")
    p_scr.set_defaults(func=cmd_screenshot)

    p_loc = sub.add_parser("set-location", help="Simulate GPS location (requires Developer Mode)")
    p_loc.add_argument("lat", nargs="?", type=float, help="Latitude")
    p_loc.add_argument("lon", nargs="?", type=float, help="Longitude")
    p_loc.add_argument("--reset", action="store_true", help="Reset simulated location")
    p_loc.set_defaults(func=cmd_set_location)

    p_rec = sub.add_parser("enter-recovery", help="Enter recovery mode (requires --yes and -u UDID)")
    p_rec.add_argument("--yes", action="store_true", help="Confirm recovery mode")
    p_rec.set_defaults(func=cmd_enter_recovery)

    p_brst = sub.add_parser("backup-restore", help="Restore a backup to device (requires --yes)")
    p_brst.add_argument("dir", help="Backup root directory")
    p_brst.add_argument("--yes", action="store_true", help="Confirm backup restore")
    p_brst.set_defaults(func=cmd_backup_restore)

    p_benc = sub.add_parser("backup-encryption", help="Toggle backup encryption on/off (requires --yes)")
    p_benc.add_argument("state", choices=["on", "off"], help="Encryption state")
    p_benc.add_argument("dir", help="Backup root directory")
    p_benc.add_argument("--yes", action="store_true", help="Confirm encryption change")
    p_benc.set_defaults(func=cmd_backup_encryption)

    p_prev = sub.add_parser("preview", help="Capture phone screen preview (no Developer Mode needed)")
    p_prev.add_argument(
        "-m",
        "--mode",
        choices=["homescreen", "lockscreen", "auto"],
        default="homescreen",
        help="Preview target",
    )
    p_prev.add_argument("-o", "--output", default="/tmp/iphone_preview.png", help="Output PNG path")
    p_prev.set_defaults(func=cmd_preview)

    p_bext = sub.add_parser("backup-extract", help="Extract Messages, Contacts, Calls, Notes, Voice Memos, WhatsApp")
    p_bext.add_argument("backup_dir", help="Backup root or <root>/<UDID> directory")
    p_bext.add_argument("output", help="Destination directory")
    p_bext.add_argument(
        "-c",
        "--category",
        choices=["all", "messages", "contacts", "contacts-images", "calls", "voicememos", "notes", "whatsapp"],
        default="all",
        help="Category to extract",
    )
    p_bext.add_argument("-p", "--password", help="Backup encryption password")
    p_bext.set_defaults(func=cmd_backup_extract)

    sub.add_parser(
        "test-all",
        help="Run all safe read-only idevice* checks in sequence",
    ).set_defaults(func=cmd_test_all)

    return p


def main() -> int:
    parser = build_parser()
    args = parser.parse_args()
    return args.func(args)


if __name__ == "__main__":
    sys.exit(main())
