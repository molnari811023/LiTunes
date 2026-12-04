#!/usr/bin/env python3
"""
LiTunes - App Manager, File Sharing & App Store CLI

Manages iOS apps over USB or Wi-Fi (`ideviceinstaller` + `ifuse --documents`):
  - List installed user/system apps (`apps`, `list`)
  - Install / upgrade / uninstall `.ipa` packages (`install`, `uninstall`)
  - Browse, pull, and push app `Documents/` via `house_arrest` (`ls`, `pull`, `push`)
  - Search the iOS App Store (`store-search` via iTunes Search API)
  - Authenticate & download `.ipa` packages (`store-auth`, `download` via `ipatool`)

Requirements:
  - `ideviceinstaller`, `ifuse`, `fusermount3` / `fusermount`
  - Optional for App Store `.ipa` downloads: `ipatool` (https://github.com/majd/ipatool)
  - Paired and trusted iOS device

Examples:
  ./litunes_apps.py apps
  ./litunes_apps.py apps --all --type all
  ./litunes_apps.py install ./MyApp.ipa
  ./litunes_apps.py uninstall com.example.app
  ./litunes_apps.py store-search "VLC"
  ./litunes_apps.py download org.videolan.vlc-ios -o ./vlc.ipa --install
  ./litunes_apps.py ls org.videolan.vlc-ios
"""

from __future__ import annotations

import argparse
import hashlib
import json
import platform
import plistlib
import shutil
import subprocess
import sys
import tempfile
import urllib.parse
import urllib.request
import zipfile
from pathlib import Path
from typing import Any


def _require_tool(name: str, install_hint: str = "") -> str:
    path = shutil.which(name)
    if not path:
        msg = f"Required tool '{name}' not found in PATH."
        if install_hint:
            msg += f" {install_hint}"
        raise RuntimeError(msg)
    return path


def _base_ideviceinstaller_cmd(udid: str | None, network: bool) -> list[str]:
    _require_tool("ideviceinstaller")
    cmd = ["ideviceinstaller"]
    if udid:
        cmd.extend(["-u", udid])
    if network:
        cmd.append("-n")
    return cmd


def _run_streaming(cmd: list[str]) -> int:
    proc = subprocess.Popen(
        cmd,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        bufsize=1,
    )
    assert proc.stdout is not None
    for line in proc.stdout:
        print(line, end="")
    return proc.wait()


def _list_apps_xml(
    udid: str | None, network: bool = False, app_type: str = "user"
) -> list[dict[str, Any]]:
    type_opt = {
        "user": "list_user",
        "system": "list_system",
        "all": "list_all",
    }[app_type]
    for flag in ("-l", "list"):
        cmd = _base_ideviceinstaller_cmd(udid, network)
        cmd.extend([flag, "-o", type_opt, "-o", "xml"])
        res = subprocess.run(
            cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False
        )
        if res.returncode == 0 and b"<?xml" in res.stdout:
            data = res.stdout
            idx = data.find(b"<?xml")
            if idx > 0:
                data = data[idx:]
            parsed = plistlib.loads(data)
            return parsed if isinstance(parsed, list) else []
    err = res.stderr.decode("utf-8", errors="replace").strip()
    raise RuntimeError(err or "ideviceinstaller list failed")


def cmd_list(args: argparse.Namespace) -> int:
    apps = _list_apps_xml(args.udid, args.network, args.type)
    if not args.all and args.type == "user":
        apps = [a for a in apps if a.get("UIFileSharingEnabled")]
    sorted_apps = sorted(
        apps,
        key=lambda x: (
            x.get("CFBundleDisplayName") or x.get("CFBundleName") or ""
        ).lower(),
    )
    if args.json:
        out = [
            {
                "name": a.get("CFBundleDisplayName") or a.get("CFBundleName") or "?",
                "bundle_id": a.get("CFBundleIdentifier") or "?",
                "version": a.get("CFBundleShortVersionString")
                or a.get("CFBundleVersion")
                or "?",
                "file_sharing": bool(a.get("UIFileSharingEnabled")),
                "type": a.get("ApplicationType") or args.type,
            }
            for a in sorted_apps
        ]
        print(json.dumps(out, indent=2, ensure_ascii=False))
        return 0

    print(f"Apps ({len(sorted_apps)}):")
    for a in sorted_apps:
        name = a.get("CFBundleDisplayName") or a.get("CFBundleName") or "?"
        bid = a.get("CFBundleIdentifier") or "?"
        ver = a.get("CFBundleShortVersionString") or a.get("CFBundleVersion") or "?"
        fs = "FileSharing" if a.get("UIFileSharingEnabled") else "-"
        print(f"  {name} ({ver})  [{bid}]  {fs}")
    return 0


def _install_ipa(
    ipa_path: Path,
    udid: str | None,
    network: bool = False,
    upgrade: bool = False,
    wait: bool = False,
) -> int:
    if not ipa_path.is_file():
        raise FileNotFoundError(f"IPA/package file not found: {ipa_path}")
    cmd = _base_ideviceinstaller_cmd(udid, network)
    cmd.extend(["-g" if upgrade else "-i", str(ipa_path)])
    if wait:
        cmd.append("-w")
    return _run_streaming(cmd)


def cmd_install(args: argparse.Namespace) -> int:
    ipa = Path(args.ipa).expanduser().resolve()
    rc = _install_ipa(
        ipa,
        args.udid,
        network=args.network,
        upgrade=args.upgrade,
        wait=args.wait,
    )
    if rc != 0:
        raise RuntimeError(f"ideviceinstaller install exited with code {rc}")
    return 0


def cmd_uninstall(args: argparse.Namespace) -> int:
    if not args.yes:
        reply = input(f"Uninstall '{args.bundle_id}' from device? [y/N]: ").strip().lower()
        if reply not in ("y", "yes"):
            print("Aborted.")
            return 1
    cmd = _base_ideviceinstaller_cmd(args.udid, args.network)
    cmd.extend(["-U", args.bundle_id])
    if args.wait:
        cmd.append("-w")
    rc = _run_streaming(cmd)
    if rc != 0:
        raise RuntimeError(f"ideviceinstaller uninstall exited with code {rc}")
    return 0


def _mount_docs(bundle_id: str, mount_point: Path, udid: str | None) -> None:
    _require_tool("ifuse")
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


def cmd_store_search(args: argparse.Namespace) -> int:
    params = urllib.parse.urlencode(
        {
            "term": args.term,
            "entity": "software",
            "country": args.country,
            "limit": args.limit,
        }
    )
    url = f"https://itunes.apple.com/search?{params}"
    req = urllib.request.Request(url, headers={"User-Agent": "LiTunes/1.0"})
    with urllib.request.urlopen(req, timeout=15) as resp:
        payload = json.loads(resp.read().decode("utf-8"))
    results = payload.get("results", [])

    if args.json:
        compact = [
            {
                "name": item.get("trackName"),
                "bundle_id": item.get("bundleId"),
                "track_id": item.get("trackId"),
                "version": item.get("version"),
                "price": item.get("formattedPrice"),
                "seller": item.get("sellerName"),
                "size_bytes": int(item["fileSizeBytes"])
                if item.get("fileSizeBytes")
                else None,
            }
            for item in results
        ]
        print(json.dumps(compact, indent=2, ensure_ascii=False))
        return 0

    print(f"App Store results for '{args.term}' ({len(results)}):")
    for item in results:
        name = item.get("trackName") or "?"
        bid = item.get("bundleId") or "?"
        ver = item.get("version") or "?"
        price = item.get("formattedPrice") or "?"
        seller = item.get("sellerName") or "?"
        size_str = ""
        if item.get("fileSizeBytes"):
            size_mb = int(item["fileSizeBytes"]) / (1024 * 1024)
            size_str = f"  {size_mb:.1f} MB"
        print(f"  {name} ({ver})  [{bid}]  {price}{size_str}  - {seller}")
    return 0


_UNICORN_X86_64 = {
    "url": (
        "https://files.pythonhosted.org/packages/e7/df/"
        "ded5e3684c2d7600b30cc8a7530277b8cb36644a1a9d34cade7ebb45604c/"
        "unicorn-2.1.4-cp37-abi3-manylinux_2_17_x86_64.manylinux2014_x86_64.whl"
    ),
    "lib_sha256": "ddb196ec82b52e502c18e4a34478bf7b9f61c83c2ebaa95c74d8ded45a95da9c",
}


def _ensure_ipatool_unicorn_cache() -> None:
    """Pre-populate ipatool's Unicorn 2.1.4 cache via curl (avoids 2-minute Go timeout)."""
    if sys.platform != "linux" or platform.machine() not in ("x86_64", "amd64"):
        return
    sha256_expected = _UNICORN_X86_64["lib_sha256"]
    cache_dir = Path.home() / ".cache" / "ipatool" / "unicorn" / "2.1.4" / sha256_expected
    target_so = cache_dir / "libunicorn.so.2"
    if target_so.is_file() and target_so.stat().st_size > 0:
        return

    cache_dir.mkdir(parents=True, exist_ok=True)
    for stale in cache_dir.glob(".unicorn-artifact-*"):
        stale.unlink(missing_ok=True)

    print("Pre-fetching Unicorn 2.1.4 runtime for ipatool (one-time)...")
    whl_path = cache_dir / "unicorn-2.1.4.whl"
    url = _UNICORN_X86_64["url"]
    try:
        if shutil.which("curl"):
            res = subprocess.run(
                ["curl", "-fL", "-C", "-", "--retry", "3", "-o", str(whl_path), url],
                check=False,
            )
            if res.returncode != 0:
                raise RuntimeError(f"curl exited with code {res.returncode}")
        else:
            with urllib.request.urlopen(url, timeout=600) as resp, open(whl_path, "wb") as out:
                shutil.copyfileobj(resp, out)

        with zipfile.ZipFile(whl_path, "r") as zf:
            data = zf.read("unicorn/lib/libunicorn.so.2")
        got = hashlib.sha256(data).hexdigest()
        if got != sha256_expected:
            raise RuntimeError(f"Unicorn SHA-256 mismatch: {got} != {sha256_expected}")

        tmp_so = cache_dir / ".libunicorn.so.2.tmp"
        tmp_so.write_bytes(data)
        tmp_so.chmod(0o755)
        tmp_so.replace(target_so)
        print(f"Cached Unicorn runtime -> {target_so}")
    finally:
        whl_path.unlink(missing_ok=True)


def _require_ipatool() -> str:
    return _require_tool(
        "ipatool",
        "Install ipatool for App Store .ipa downloads: "
        "`yay -S ipatool-bin` or https://github.com/majd/ipatool/releases",
    )


def cmd_store_auth(args: argparse.Namespace) -> int:
    _require_ipatool()
    if args.action == "info":
        return subprocess.run(["ipatool", "auth", "info"], check=False).returncode
    if args.action == "revoke":
        return subprocess.run(["ipatool", "auth", "revoke"], check=False).returncode
    _ensure_ipatool_unicorn_cache()
    cmd = ["ipatool", "auth", "login"]
    if args.email:
        cmd.extend(["-e", args.email])
    if args.password:
        cmd.extend(["-p", args.password])
    return subprocess.run(cmd, check=False).returncode


def cmd_download(args: argparse.Namespace) -> int:
    _require_ipatool()
    _ensure_ipatool_unicorn_cache()
    out_path = Path(args.output or f"./{args.bundle_id}.ipa").expanduser().resolve()
    out_path.parent.mkdir(parents=True, exist_ok=True)

    cmd = ["ipatool", "download", "-b", args.bundle_id, "-o", str(out_path)]
    if args.purchase:
        cmd.append("--purchase")
    rc = _run_streaming(cmd)
    if rc != 0:
        raise RuntimeError(f"ipatool download failed (exit {rc})")
    print(f"Downloaded: {out_path}")

    if args.install:
        irc = _install_ipa(out_path, args.udid, network=args.network, wait=True)
        if irc != 0:
            raise RuntimeError(f"ideviceinstaller install failed (exit {irc})")
    return 0


def main() -> int:
    p = argparse.ArgumentParser(
        description="LiTunes App Manager, File Sharing & App Store CLI.",
        formatter_class=argparse.RawDescriptionHelpFormatter,
        epilog=(
            "Examples:\n"
            "  litunes_apps.py apps --all\n"
            "  litunes_apps.py install ./MyApp.ipa\n"
            "  litunes_apps.py uninstall com.example.app --yes\n"
            "  litunes_apps.py store-search \"VLC\"\n"
            "  litunes_apps.py download org.videolan.vlc-ios -o ./vlc.ipa --install\n"
            "  litunes_apps.py ls org.videolan.vlc-ios"
        ),
    )
    p.add_argument("-u", "--udid", help="Target device UDID (optional if only one device is connected)")
    p.add_argument("-n", "--network", action="store_true", help="Connect to Wi-Fi paired device")
    sub = p.add_subparsers(dest="command", required=True)

    p_ls_apps = sub.add_parser("apps", aliases=["list"], help="List installed apps")
    p_ls_apps.add_argument("--all", action="store_true", help="Show all user apps, not only UIFileSharingEnabled")
    p_ls_apps.add_argument("--type", choices=("user", "system", "all"), default="user", help="App type filter (default: user)")
    p_ls_apps.add_argument("--json", action="store_true", help="Print JSON output")
    p_ls_apps.set_defaults(func=cmd_list)

    p_inst = sub.add_parser("install", help="Install or upgrade an .ipa package onto the device")
    p_inst.add_argument("ipa", help="Path to local .ipa (or .ipcc) file")
    p_inst.add_argument("--upgrade", action="store_true", help="Upgrade existing app instead of fresh install")
    p_inst.add_argument("--wait", action="store_true", help="Wait for install completion notification")
    p_inst.set_defaults(func=cmd_install)

    p_uninst = sub.add_parser("uninstall", help="Uninstall an app from the device")
    p_uninst.add_argument("bundle_id", help="App bundle ID (e.g. com.example.app)")
    p_uninst.add_argument("--wait", action="store_true", help="Wait for uninstall completion notification")
    p_uninst.add_argument("-y", "--yes", action="store_true", help="Skip confirmation prompt")
    p_uninst.set_defaults(func=cmd_uninstall)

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

    p_search = sub.add_parser("store-search", help="Search the iOS App Store")
    p_search.add_argument("term", help="Search query")
    p_search.add_argument("--country", default="us", help="2-letter App Store country code (default: us)")
    p_search.add_argument("--limit", type=int, default=15, help="Maximum results (default: 15)")
    p_search.add_argument("--json", action="store_true", help="Print JSON output")
    p_search.set_defaults(func=cmd_store_search)

    p_auth = sub.add_parser("store-auth", help="Manage Apple ID session for ipatool downloads")
    p_auth.add_argument("action", choices=("login", "info", "revoke"), help="Auth action")
    p_auth.add_argument("-e", "--email", help="Apple ID email (for login)")
    p_auth.add_argument("-p", "--password", help="Apple ID password (optional; interactive if omitted)")
    p_auth.set_defaults(func=cmd_store_auth)

    p_dl = sub.add_parser("download", help="Download an .ipa from the App Store (via ipatool)")
    p_dl.add_argument("bundle_id", help="App bundle ID (e.g. org.videolan.vlc-ios)")
    p_dl.add_argument("-o", "--output", help="Output .ipa file path (default: ./<bundle_id>.ipa)")
    p_dl.add_argument("--purchase", action="store_true", help="Obtain free app license before downloading")
    p_dl.add_argument("--install", action="store_true", help="Install downloaded .ipa onto the connected device")
    p_dl.set_defaults(func=cmd_download)

    args = p.parse_args()
    try:
        return args.func(args)
    except Exception as exc:
        print(f"Error: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
