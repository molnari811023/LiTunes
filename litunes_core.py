#!/usr/bin/env python3
"""
LiTunes Core - GUI-Agnostic Backend Facade for PyQt6 / GTK / CLI

Provides a clean, thread-safe Python API over all LiTunes CLI modules and
`rustunes` without any UI toolkit dependency:
  - Device discovery across USB (`idevice_id -l`), Wi-Fi (`idevice_id -n`),
    and Recovery / DFU (`litunes_firmware`)
  - Streaming subprocess execution with line callbacks & cancellation (`threading.Event`)
  - Direct Python calls for Storage, SpringBoard previews/icons/layout,
    Installed Apps, App Store search, Camera Roll listing, and Firmware lookup
  - Unified `rustunes` runner for Music, Books, Audiobooks, Movies, Podcasts,
    Ringtones, and Synced Photos

Usage (self-check CLI):
  ./litunes_core.py status
  ./litunes_core.py status --json
"""

from __future__ import annotations

import argparse
import json
import plistlib
import shutil
import subprocess
import sys
import threading
import time
from dataclasses import asdict, dataclass, field
from pathlib import Path
from typing import Any, Callable

from litunes_i18n import SUPPORTED_LANGUAGES, _, set_language

REPO_DIR = Path(__file__).resolve().parent

OutputCallback = Callable[[str], None]


@dataclass
class DeviceInfo:
    """Normalized representation of a connected USB, Wi-Fi, or Recovery/DFU device."""

    udid: str
    mode: str = "normal"  # normal | recovery | dfu
    connection: str = "usb"  # usb | wifi
    name: str = "Apple Device"
    product_type: str = ""
    marketing_name: str = ""
    ios_version: str = ""
    build_version: str = ""
    serial: str = ""
    battery_level: int | None = None
    battery_health_pct: float | None = None
    paired: bool = True
    extra: dict[str, Any] = field(default_factory=dict)


@dataclass
class TaskResult:
    """Result of a backend command or operation."""

    ok: bool
    returncode: int = 0
    stdout: str = ""
    stderr: str = ""
    data: Any = None
    error: str = ""


def find_rustunes() -> str | None:
    """Return path to patched `rustunes` binary (prefers local `./bin/rustunes`)."""
    local = REPO_DIR / "bin" / "rustunes"
    if local.is_file():
        return str(local)
    return shutil.which("rustunes")


def check_tooling() -> dict[str, bool]:
    """Return availability map of external tools used across LiTunes."""
    tools = [
        "idevice_id",
        "ideviceinfo",
        "idevicepair",
        "idevicediagnostics",
        "idevicebackup2",
        "ideviceinstaller",
        "ifuse",
        "gphoto2",
        "irecovery",
        "idevicerestore",
        "ipatool",
        "ffmpeg",
        "mpv",
        "curl",
    ]
    status = {t: shutil.which(t) is not None for t in tools}
    status["rustunes"] = find_rustunes() is not None
    return status


def _run_plist_cmd(cmd: list[str], timeout: int = 10) -> Any:
    try:
        res = subprocess.run(
            cmd,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            timeout=timeout,
            check=False,
        )
    except (OSError, subprocess.TimeoutExpired):
        return None
    if res.returncode != 0 or b"<?xml" not in res.stdout:
        return None
    raw = res.stdout[res.stdout.find(b"<?xml") :]
    try:
        return plistlib.loads(raw)
    except Exception:
        return None


def run_streaming(
    cmd: list[str],
    on_output: OutputCallback | None = None,
    cancel_event: threading.Event | None = None,
    cwd: Path | None = None,
) -> TaskResult:
    """Run a subprocess, streaming combined stdout/stderr lines and honoring cancellation."""
    lines: list[str] = []
    try:
        proc = subprocess.Popen(
            cmd,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            bufsize=1,
            cwd=str(cwd or REPO_DIR),
        )
    except OSError as exc:
        return TaskResult(ok=False, returncode=127, error=str(exc))

    assert proc.stdout is not None
    try:
        for line in proc.stdout:
            lines.append(line)
            if on_output:
                on_output(line.rstrip("\r\n"))
            if cancel_event and cancel_event.is_set():
                proc.terminate()
                try:
                    proc.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    proc.kill()
                return TaskResult(
                    ok=False,
                    returncode=-1,
                    stdout="".join(lines),
                    error=_("Cancelled by user"),
                )
        rc = proc.wait()
    finally:
        if proc.stdout:
            proc.stdout.close()

    out = "".join(lines)
    return TaskResult(
        ok=(rc == 0),
        returncode=rc,
        stdout=out,
        error="" if rc == 0 else f"Command exited with code {rc}",
    )


class DeviceManager:
    """Discovers connected iOS devices (USB, Wi-Fi, Recovery/DFU) and reads details."""

    def list_devices(self, include_wifi: bool = True) -> list[DeviceInfo]:
        devices: dict[str, DeviceInfo] = {}

        # 1. USB Normal mode devices
        if shutil.which("idevice_id"):
            res = subprocess.run(
                ["idevice_id", "-l"],
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
                check=False,
            )
            if res.returncode == 0:
                for line in res.stdout.splitlines():
                    udid = line.strip()
                    if udid:
                        devices[udid] = self.inspect_normal_device(udid, connection="usb")

        # 2. Wi-Fi Normal mode devices
        if include_wifi and shutil.which("idevice_id"):
            res = subprocess.run(
                ["idevice_id", "-n"],
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
                check=False,
            )
            if res.returncode == 0:
                for line in res.stdout.splitlines():
                    udid = line.strip()
                    if udid and udid not in devices:
                        devices[udid] = self.inspect_normal_device(udid, connection="wifi")

        # 3. Recovery / DFU USB devices
        try:
            from litunes_firmware import _scan_sysfs_apple_usb, lookup_cpid_bdid

            for usb in _scan_sysfs_apple_usb():
                pid = usb.get("pid", "")
                mode = "recovery" if pid == "1281" else "dfu" if pid == "1227" else ""
                if not mode:
                    continue
                serial = usb.get("serial", "")
                cpid = usb.get("cpid", "")
                bdid = usb.get("bdid", "")
                match = lookup_cpid_bdid(cpid, bdid) if cpid and bdid else None
                key = serial or f"{mode}:{cpid}:{bdid}"
                devices[key] = DeviceInfo(
                    udid=key,
                    mode=mode,
                    connection="usb",
                    name=(match or {}).get("name") or f"Apple Device ({mode.upper()})",
                    product_type=(match or {}).get("product_type") or "",
                    marketing_name=(match or {}).get("name") or "",
                    serial=serial,
                    paired=False,
                    extra=usb,
                )
        except Exception:
            pass

        return list(devices.values())

    def inspect_normal_device(self, udid: str, connection: str = "usb") -> DeviceInfo:
        info = DeviceInfo(udid=udid, mode="normal", connection=connection)
        cmd = ["ideviceinfo", "-u", udid, "-x"]
        if connection == "wifi":
            cmd.append("-n")
        plist = _run_plist_cmd(cmd)
        if not isinstance(plist, dict):
            info.paired = False
            return info

        info.name = str(plist.get("DeviceName") or "iPhone")
        info.product_type = str(plist.get("ProductType") or "")
        info.ios_version = str(plist.get("ProductVersion") or "")
        info.build_version = str(plist.get("BuildVersion") or "")
        info.serial = str(plist.get("SerialNumber") or "")

        if info.product_type:
            try:
                from litunes_firmware import resolve_marketing_name

                info.marketing_name = resolve_marketing_name(info.product_type)
            except Exception:
                info.marketing_name = info.product_type

        batt_cmd = ["ideviceinfo", "-u", udid, "-q", "com.apple.mobile.battery", "-x"]
        if connection == "wifi":
            batt_cmd.append("-n")
        batt = _run_plist_cmd(batt_cmd)
        if isinstance(batt, dict) and "BatteryCurrentCapacity" in batt:
            info.battery_level = int(batt["BatteryCurrentCapacity"])

        return info


class LiTunesBackend:
    """High-level facade exposing every LiTunes capability for GUI/CLI callers."""

    def __init__(self) -> None:
        self.devices = DeviceManager()

    # --- Overview / SpringBoard / Storage ---

    def get_storage(self, udid: str | None = None) -> dict[str, Any]:
        from litunes_storage import _read_disk_usage, fetch_asset_metrics

        usage = _read_disk_usage(udid)
        try:
            assets = fetch_asset_metrics(udid)
        except Exception:
            assets = {}
        return {"disk_usage": usage, "asset_metrics": assets}

    def capture_screen(
        self, out_path: Path, mode: str = "homescreen", udid: str | None = None
    ) -> Path:
        from litunes_springboard import capture_screen_preview

        capture_screen_preview(mode=mode, output_path=out_path, udid=udid)
        return out_path

    def fetch_app_icon(
        self, bundle_id: str, out_path: Path, udid: str | None = None
    ) -> Path:
        from litunes_springboard import fetch_app_icon

        fetch_app_icon(bundle_id=bundle_id, output_path=out_path, udid=udid)
        return out_path

    def get_icon_layout(self, udid: str | None = None) -> Any:
        from litunes_springboard import fetch_icon_state

        return fetch_icon_state(udid=udid)

    # --- Media via rustunes ---

    def run_rustunes(
        self,
        args: list[str],
        udid: str | None = None,
        on_output: OutputCallback | None = None,
        cancel_event: threading.Event | None = None,
    ) -> TaskResult:
        bin_path = find_rustunes()
        if not bin_path:
            return TaskResult(
                ok=False,
                returncode=127,
                error="rustunes binary not found (expected ./bin/rustunes or in PATH)",
            )
        cmd = [bin_path]
        if udid:
            cmd.extend(["--device", udid])
        cmd.extend(args)
        return run_streaming(cmd, on_output=on_output, cancel_event=cancel_event)

    # --- Apps & App Store ---

    def list_apps(
        self,
        udid: str | None = None,
        network: bool = False,
        app_type: str = "user",
        file_sharing_only: bool = False,
    ) -> list[dict[str, Any]]:
        from litunes_apps import _list_apps_xml

        raw_type = "all" if app_type == "removable" else app_type
        apps = _list_apps_xml(udid=udid, network=network, app_type=raw_type)
        if app_type == "removable":
            apps = [
                a
                for a in apps
                if str(a.get("Path", "")).startswith(
                    "/private/var/containers/Bundle/Application/"
                )
            ]
        if file_sharing_only:
            apps = [a for a in apps if a.get("UIFileSharingEnabled")]
        return sorted(
            apps,
            key=lambda x: (
                x.get("CFBundleDisplayName") or x.get("CFBundleName") or ""
            ).lower(),
        )

    def _run_py_script(
        self,
        script_name: str,
        args: list[str],
        udid: str | None = None,
        network: bool = False,
        on_output: OutputCallback | None = None,
        cancel_event: threading.Event | None = None,
    ) -> TaskResult:
        cmd = [sys.executable, str(REPO_DIR / script_name)]
        if udid:
            cmd.extend(["-u", udid])
        if network:
            cmd.append("-n")
        cmd.extend(args)
        return run_streaming(cmd, on_output=on_output, cancel_event=cancel_event)

    def install_ipa(
        self,
        ipa_path: Path,
        udid: str | None = None,
        network: bool = False,
        upgrade: bool = False,
        on_output: OutputCallback | None = None,
        cancel_event: threading.Event | None = None,
    ) -> TaskResult:
        args = ["install", str(ipa_path), "--wait"]
        if upgrade:
            args.append("--upgrade")
        return self._run_py_script(
            "litunes_apps.py",
            args,
            udid=udid,
            network=network,
            on_output=on_output,
            cancel_event=cancel_event,
        )

    def uninstall_app(
        self,
        bundle_id: str,
        udid: str | None = None,
        network: bool = False,
        on_output: OutputCallback | None = None,
    ) -> TaskResult:
        return self._run_py_script(
            "litunes_apps.py",
            ["uninstall", bundle_id, "--yes", "--wait"],
            udid=udid,
            network=network,
            on_output=on_output,
        )

    def store_search(
        self, term: str, country: str = "us", limit: int = 15
    ) -> list[dict[str, Any]]:
        res = run_streaming(
            [
                sys.executable,
                str(REPO_DIR / "litunes_apps.py"),
                "store-search",
                term,
                "--country",
                country,
                "--limit",
                str(limit),
                "--json",
            ]
        )
        if not res.ok:
            raise RuntimeError(res.error or "store-search failed")
        return json.loads(res.stdout)

    def download_ipa(
        self,
        bundle_id: str,
        output: Path,
        purchase: bool = True,
        install: bool = False,
        udid: str | None = None,
        network: bool = False,
        on_output: OutputCallback | None = None,
        cancel_event: threading.Event | None = None,
    ) -> TaskResult:
        args = ["download", bundle_id, "-o", str(output)]
        if purchase:
            args.append("--purchase")
        if install:
            args.append("--install")
        return self._run_py_script(
            "litunes_apps.py",
            args,
            udid=udid,
            network=network,
            on_output=on_output,
            cancel_event=cancel_event,
        )

    # --- Camera ---

    def list_camera(
        self, udid: str | None = None, synced: bool = False
    ) -> list[dict[str, Any]]:
        from litunes_camera import AfcSession, _walk_media

        root = "/PhotoData/Sync" if synced else "/DCIM"
        with AfcSession(udid=udid) as afc:
            return _walk_media(afc, root)

    def pull_camera(
        self,
        output: Path,
        udid: str | None = None,
        remote_path: str | None = None,
        synced: bool = False,
        on_output: OutputCallback | None = None,
        cancel_event: threading.Event | None = None,
    ) -> TaskResult:
        args = ["pull", str(output)]
        if remote_path:
            args.extend(["--remote-path", remote_path])
        if synced:
            args.append("--synced")
        return self._run_py_script(
            "litunes_camera.py",
            args,
            udid=udid,
            on_output=on_output,
            cancel_event=cancel_event,
        )

    # --- Diagnostics & Firmware ---

    def diagnose_cable(self, udid: str | None = None) -> dict[str, Any]:
        cmd = [sys.executable, str(REPO_DIR / "litunes_diagnose.py")]
        if udid:
            cmd.extend(["-u", udid])
        cmd.extend(["cable", "--json"])
        res = run_streaming(cmd)
        if not res.ok:
            raise RuntimeError(res.error or "cable diagnostics failed")
        return json.loads(res.stdout)

    def diagnose_gallery(self, udid: str | None = None) -> dict[str, Any]:
        cmd = [sys.executable, str(REPO_DIR / "litunes_diagnose.py")]
        if udid:
            cmd.extend(["-u", udid])
        cmd.extend(["gallery", "--json"])
        res = run_streaming(cmd)
        if not res.ok:
            raise RuntimeError(res.error or "gallery diagnostics failed")
        return json.loads(res.stdout)

    def firmware_status(self, udid: str | None = None) -> dict[str, Any]:
        from litunes_firmware import detect_device

        return detect_device(udid=udid)

    def power_action(
        self, action: str, udid: str | None = None, confirm: bool = False
    ) -> TaskResult:
        if action not in ("restart", "shutdown", "sleep"):
            raise ValueError(f"Unsupported power action: {action}")
        if not confirm:
            raise ValueError("Power actions require confirm=True")
        cmd = [sys.executable, str(REPO_DIR / "litunes_idevice.py")]
        if udid:
            cmd.extend(["-u", udid])
        cmd.extend([action, "--yes"])
        return run_streaming(cmd)


def main() -> int:
    p = argparse.ArgumentParser(
        description="LiTunes Core Backend Self-Check CLI.",
    )
    p.add_argument(
        "--lang",
        choices=SUPPORTED_LANGUAGES,
        help="Override UI/CLI language (en, de, hu)",
    )
    sub = p.add_subparsers(dest="command", required=True)
    p_st = sub.add_parser("status", help="Show tooling availability and connected devices")
    p_st.add_argument("--json", action="store_true", help="Print JSON output")
    p_st.add_argument("--no-wifi", action="store_true", help="Skip Wi-Fi device discovery")

    args = p.parse_args()
    if args.lang:
        set_language(args.lang)
    if args.command == "status":
        t0 = time.monotonic()
        tools = check_tooling()
        backend = LiTunesBackend()
        devs = backend.devices.list_devices(include_wifi=not args.no_wifi)
        elapsed_ms = int((time.monotonic() - t0) * 1000)

        if args.json:
            print(
                json.dumps(
                    {
                        "elapsed_ms": elapsed_ms,
                        "tooling": tools,
                        "devices": [asdict(d) for d in devs],
                    },
                    indent=2,
                    ensure_ascii=False,
                )
            )
            return 0

        missing = [k for k, ok in tools.items() if not ok]
        print(
            f"{_('Tooling')}: {len(tools) - len(missing)}/{len(tools)} {_('available')}"
            + (f" ({_('missing')}: {', '.join(missing)})" if missing else "")
        )
        print(f"{_('Devices')} ({len(devs)}, {elapsed_ms} ms):")
        for d in devs:
            batt = f"  {_('Battery')}: {d.battery_level}%" if d.battery_level is not None else ""
            ver = f"iOS {d.ios_version}" if d.ios_version else d.mode.upper()
            model = d.marketing_name or d.product_type or "?"
            print(f"  - {d.name} ({model}, {ver}, {d.connection}){batt}  [{d.udid}]")
        return 0
    return 1


if __name__ == "__main__":
    sys.exit(main())
