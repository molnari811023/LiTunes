#!/usr/bin/env python3
"""
LiTunes - Live Lock-Status Watcher + SpringBoard Screen Preview Updater.

Captures an initial lockscreen/homescreen PNG (WITHOUT Developer Mode) and then
listens for `com.apple.springboard.DeviceLockStatusChanged` events via
`idevicenotificationproxy`. Whenever the iPhone is locked or unlocked, it
immediately refreshes the PNG via `litunes_springboard.capture_screen_preview`.

Requirements:
  - `ideviceinfo`, `idevicenotificationproxy` (`libimobiledevice`)
  - `litunes_springboard.py` in the same directory

Examples:
  ./litunes_lockwatch.py --once -o /tmp/preview.png
  ./litunes_lockwatch.py -o /tmp/live_preview.png
"""

from __future__ import annotations

import argparse
import subprocess
import sys
from pathlib import Path

from litunes_springboard import capture_screen_preview


def _is_locked(udid: str | None) -> bool:
    cmd = ["ideviceinfo", "-k", "PasswordProtected"]
    if udid:
        cmd.extend(["-u", udid])
    res = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, check=False)
    # Note: PasswordProtected is True when passcode lock is active; DeviceLockStatusChanged
    # fires on every lock/unlock transition.
    return res.stdout.strip().lower() == "true"


def main() -> int:
    p = argparse.ArgumentParser(
        description="Watch iPhone lock/unlock events and update the SpringBoard preview PNG.",
        formatter_class=argparse.RawDescriptionHelpFormatter,
        epilog=(
            "Examples:\n"
            "  litunes_lockwatch.py --once -o /tmp/preview.png\n"
            "  litunes_lockwatch.py -o /tmp/live_preview.png"
        ),
    )
    p.add_argument("-u", "--udid", help="Target device UDID (optional)")
    p.add_argument("-o", "--output", default="/tmp/litunes_live_preview.png", help="Output PNG path (default: %(default)s)")
    p.add_argument("--once", action="store_true", help="Capture initial preview and exit immediately")
    args = p.parse_args()

    out_path = Path(args.output)
    mode = "lockscreen" if _is_locked(args.udid) else "homescreen"
    m, sz = capture_screen_preview(out_path, mode=mode, udid=args.udid)
    print(f"Initial preview ({m}): {out_path} ({sz:,} B)", flush=True)
    if args.once:
        return 0

    cmd = ["idevicenotificationproxy", "observe", "com.apple.springboard.DeviceLockStatusChanged"]
    if args.udid:
        cmd.extend(["-u", args.udid])

    proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    try:
        assert proc.stdout is not None
        for line in proc.stdout:
            if "DeviceLockStatusChanged" in line:
                mode = "lockscreen" if mode == "homescreen" else "homescreen"
                m, sz = capture_screen_preview(out_path, mode=mode, udid=args.udid)
                print(f"LockChanged -> updated ({m}): {out_path} ({sz:,} B)", flush=True)
    except KeyboardInterrupt:
        pass
    finally:
        proc.terminate()
        proc.wait(timeout=3)
    return 0


if __name__ == "__main__":
    sys.exit(main())
