#!/usr/bin/env python3
"""
LiTunes - Live Lock-Status Watcher + SpringBoard Screen Preview Updater.

Combines `AppleARMBacklight` (`CurrentNits` via `idevicediagnostics`) with
`com.apple.mobile.keybagd.lock_status`, `com.apple.springboard.lockcomplete`,
and `com.apple.springboard.hasBlankedScreen` (`idevicenotificationproxy`)
so screen wake alone does NOT falsely switch to homescreen.

Supports `--ghostty` for live inline PNG rendering in Ghostty/Kitty terminals.

Examples:
  ./litunes_lockwatch.py --once -o /tmp/preview.png
  ./litunes_lockwatch.py --ghostty
"""

from __future__ import annotations

import argparse
import base64
import os
import plistlib
import pty
import queue
import subprocess
import sys
import threading
import time
from pathlib import Path

from litunes_springboard import capture_screen_preview


def _get_current_nits(udid: str | None) -> int | None:
    """Read AppleARMBacklight CurrentNits (0 = screen off, >0 = screen on)."""
    cmd = ["idevicediagnostics", "ioregentry", "AppleARMBacklight"]
    if udid:
        cmd.extend(["-u", udid])
    res = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False)
    if res.returncode != 0 or b"<?xml" not in res.stdout:
        return None
    try:
        raw = res.stdout[res.stdout.find(b"<?xml") :]
        data = plistlib.loads(raw)
        ioreg = data.get("IORegistry") if isinstance(data, dict) else None
        if isinstance(ioreg, dict) and "CurrentNits" in ioreg:
            return int(ioreg["CurrentNits"])
    except Exception:
        return None
    return None


def _is_password_protected(udid: str | None) -> bool:
    cmd = ["ideviceinfo", "-k", "PasswordProtected"]
    if udid:
        cmd.extend(["-u", udid])
    res = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, check=False)
    return res.stdout.strip().lower() == "true"


def _detect_initial_mode(udid: str | None, start_mode: str) -> str:
    if start_mode in ("lockscreen", "homescreen"):
        return start_mode
    nits = _get_current_nits(udid)
    if nits == 0:
        return "lockscreen"
    return "lockscreen" if _is_password_protected(udid) else "homescreen"


def _ghostty_draw_png(path: Path, cols: int = 34, label: str = "") -> None:
    data = base64.standard_b64encode(path.read_bytes())
    sys.stdout.write("\x1b[2J\x1b[H\x1b_Ga=d\x1b\\")
    if label:
        sys.stdout.write(f"{label}\n")
    chunk = 4096
    for i in range(0, len(data), chunk):
        part = data[i : i + chunk].decode("ascii")
        more = 1 if i + chunk < len(data) else 0
        if i == 0:
            sys.stdout.write(f"\x1b_Ga=T,f=100,c={cols},m={more};{part}\x1b\\")
        else:
            sys.stdout.write(f"\x1b_Gm={more};{part}\x1b\\")
    sys.stdout.write("\n")
    sys.stdout.flush()


def _render_update(out_path: Path, mode: str, udid: str | None, ghostty: bool, cols: int, reason: str) -> None:
    m, sz = capture_screen_preview(out_path, mode=mode, udid=udid)
    if ghostty:
        _ghostty_draw_png(
            out_path,
            cols=cols,
            label=f"LiTunes Lockwatch [{m}] ({sz:,} B) | {reason} | Ctrl+C to stop",
        )
    else:
        print(f"{reason} -> ({m}): {out_path} ({sz:,} B)", flush=True)


def main() -> int:
    p = argparse.ArgumentParser(
        description="Watch iPhone lock/unlock events and update the SpringBoard preview PNG.",
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    p.add_argument("-u", "--udid", help="Target device UDID (optional)")
    p.add_argument("-o", "--output", default="/tmp/litunes_live_preview.png", help="Output PNG path")
    p.add_argument("--once", action="store_true", help="Capture initial preview and exit immediately")
    p.add_argument("--ghostty", action="store_true", help="Render live PNG inline in Ghostty/Kitty terminal")
    p.add_argument("--cols", type=int, default=34, help="Image width in terminal columns for --ghostty (default: 34)")
    p.add_argument("--start-mode", choices=("auto", "lockscreen", "homescreen"), default="auto", help="Initial screen mode")
    args = p.parse_args()

    out_path = Path(args.output)
    mode = _detect_initial_mode(args.udid, args.start_mode)
    nits = _get_current_nits(args.udid)
    _render_update(out_path, mode, args.udid, args.ghostty, args.cols, f"init (nits={nits})")
    if args.once:
        return 0

    cmd = ["idevicenotificationproxy", "observe"]
    if args.udid:
        cmd.extend(["-u", args.udid])
    cmd.extend([
        "com.apple.springboard.DeviceLockStatusChanged",
        "com.apple.springboard.lockcomplete",
    ])

    master_fd, slave_fd = pty.openpty()
    proc = subprocess.Popen(
        cmd,
        stdin=slave_fd,
        stdout=slave_fd,
        stderr=slave_fd,
        close_fds=True,
    )
    os.close(slave_fd)
    ev_q: queue.Queue[str] = queue.Queue()

    def _reader() -> None:
        with os.fdopen(master_fd, "r", encoding="utf-8", errors="replace") as f:
            for line in f:
                clean = line.strip()
                if clean.startswith("> "):
                    ev_q.put(clean[2:].strip())

    threading.Thread(target=_reader, daemon=True).start()

    try:
        while True:
            ev = ev_q.get()
            if "lockcomplete" in ev:
                new_mode = "lockscreen"
                reason = "event=lockcomplete"
            elif "DeviceLockStatusChanged" in ev:
                # On lock, iOS emits lockcomplete right after DeviceLockStatusChanged.
                saw_lockcomplete = False
                deadline = time.monotonic() + 0.35
                while time.monotonic() < deadline:
                    rem = max(0.01, deadline - time.monotonic())
                    try:
                        nxt = ev_q.get(timeout=rem)
                        if "lockcomplete" in nxt:
                            saw_lockcomplete = True
                            break
                    except queue.Empty:
                        break
                if saw_lockcomplete:
                    new_mode = "lockscreen"
                    reason = "event=lockcomplete"
                else:
                    new_mode = "homescreen"
                    reason = "event=DeviceLockStatusChanged (unlocked)"
            else:
                continue

            if new_mode != mode:
                mode = new_mode
                _render_update(out_path, mode, args.udid, args.ghostty, args.cols, reason)
    except KeyboardInterrupt:
        pass
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=3)
        except subprocess.TimeoutExpired:
            proc.kill()
    return 0


if __name__ == "__main__":
    sys.exit(main())
