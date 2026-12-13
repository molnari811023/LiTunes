#!/usr/bin/env python3
"""
LiTunes - iCloud Services CLI (`pyicloud` 2026.11.2+).

Integrates Apple iCloud over the network alongside LiTunes' USB tools:
  - Interactive login with 2FA/2SA support and explicit prompt asking whether
    to persist the login session (Apple ID + trusted session cookies)
    in `~/.local/share/pyicloud` (`chmod 700`) or keep it temporary
    in `/tmp` only. Passwords are NEVER written to disk.
  - Account & iCloud Storage quota (`storage`)
  - Find My devices list + play sound (`devices`, `sound`)
  - iCloud Drive list / download / upload (`drive-ls`, `drive-pull`, `drive-push`)
  - iCloud Photos list / download (`photos`, `photos-pull`)
  - iCloud Contacts list / vCard export (`contacts`)
  - iCloud Calendar & Reminders (`calendar`, `reminders`)

Requirements:
  - `python-pyicloud` (`pyicloud` >= 2026.11.2)

Examples:
  ./litunes_icloud.py login
  ./litunes_icloud.py storage
  ./litunes_icloud.py devices
  ./litunes_icloud.py drive-ls
  ./litunes_icloud.py photos --limit 10
  ./litunes_icloud.py contacts --vcf ./icloud_contacts.vcf
  ./litunes_icloud.py logout
"""

from __future__ import annotations

import argparse
import datetime as dt
import getpass
import json
import os
import shutil
import sys
import tempfile
import time
from pathlib import Path
from typing import Any

from pyicloud import PyiCloudService

CONF_DIR = Path(os.environ.get("XDG_CONFIG_HOME", Path.home() / ".config")) / "litunes"
CONF_FILE = CONF_DIR / "icloud.json"
_DATA_BASE = (
    Path(os.environ["LOCALAPPDATA"])
    if os.name == "nt" and os.environ.get("LOCALAPPDATA")
    else Path(os.environ.get("XDG_DATA_HOME", Path.home() / ".local/share"))
)
PERSISTENT_COOKIES = (
    Path(os.environ["PYICLOUD_SESSION_DIR"])
    if os.environ.get("PYICLOUD_SESSION_DIR")
    else _DATA_BASE / "pyicloud"
)
_USER_NAME = os.environ.get("USER") or os.environ.get("USERNAME") or getpass.getuser()
TEMP_COOKIES = Path(tempfile.gettempdir()) / "pyicloud" / _USER_NAME


def _chmod_if_posix(path: Path, mode: int) -> None:
    if os.name == "posix":
        os.chmod(path, mode)


def _load_conf() -> dict[str, Any]:
    if CONF_FILE.is_file():
        try:
            data = json.loads(CONF_FILE.read_text(encoding="utf-8"))
            if isinstance(data, dict):
                return data
        except Exception:
            pass
    return {}


def _save_conf(data: dict[str, Any]) -> None:
    CONF_DIR.mkdir(parents=True, exist_ok=True)
    _chmod_if_posix(CONF_DIR, 0o700)
    CONF_FILE.write_text(json.dumps(data, indent=2), encoding="utf-8")
    _chmod_if_posix(CONF_FILE, 0o600)


def _ensure_dir_700(path: Path) -> Path:
    path.mkdir(parents=True, exist_ok=True)
    _chmod_if_posix(path, 0o700)
    return path


def _sync_tmp_pyicloud(target_cookie_dir: Path) -> None:
    """Sync pyicloud's default temp pyicloud/$USER folder with our chosen cookie dir."""
    user_tmp = Path(tempfile.gettempdir()) / "pyicloud" / _USER_NAME
    if user_tmp.exists():
        for f in user_tmp.iterdir():
            if f.is_file():
                dst = target_cookie_dir / f.name
                if not dst.exists() or f.stat().st_mtime > dst.stat().st_mtime:
                    shutil.copy2(f, dst)
                    _chmod_if_posix(dst, 0o600)


def _handle_2fa(api: PyiCloudService) -> None:
    if api.requires_2fa:
        print("Two-factor authentication required.")
        code = input("Enter the 2FA code from your Apple device: ").strip()
        if not api.validate_2fa_code(code):
            raise RuntimeError("Failed to verify 2FA code.")
        if not api.is_trusted_session:
            print("Requesting trusted session...")
            if not api.trust_session():
                print("Warning: failed to request trust on session.", file=sys.stderr)
    elif api.requires_2sa:
        print("Two-step authentication required.")
        devices = api.trusted_devices
        for idx, dev in enumerate(devices):
            name = dev.get("deviceName") or f"SMS to {dev.get('phoneNumber')}"
            print(f"  [{idx}] {name}")
        choice = int(input("Select device index [0]: ").strip() or "0")
        device = devices[choice]
        if not api.send_verification_code(device):
            raise RuntimeError("Failed to send verification code.")
        code = input("Enter verification code: ").strip()
        if not api.validate_verification_code(device, code):
            raise RuntimeError("Failed to verify code.")


def _resolve_account_from_accounts_json() -> str | None:
    for folder in (TEMP_COOKIES, PERSISTENT_COOKIES):
        acc_file = folder / "accounts.json"
        if not acc_file.is_file():
            continue
        try:
            data = json.loads(acc_file.read_text(encoding="utf-8"))
            accounts = data.get("accounts") if isinstance(data, dict) else None
            if isinstance(accounts, dict):
                for key, info in accounts.items():
                    if isinstance(info, dict):
                        uname = info.get("username") or key
                        if isinstance(uname, str) and uname:
                            return uname
        except Exception:
            pass
    return None


def _get_api(
    apple_id: str | None = None,
    interactive: bool = False,
    save_session: bool | None = None,
) -> PyiCloudService:
    conf = _load_conf()
    resolved_id = (
        apple_id
        or conf.get("apple_id")
        or os.environ.get("ICLOUD_USERNAME")
        or _resolve_account_from_accounts_json()
    )
    if not resolved_id:
        if not interactive:
            raise RuntimeError("No saved Apple ID found. Run `./litunes_icloud.py login` first.")
        resolved_id = input("Apple ID (email): ").strip()
    if not resolved_id:
        raise RuntimeError("Apple ID cannot be empty.")

    if save_session is None and interactive:
        ans = input(
            "Save login session (Apple ID + trusted cookies) persistently? [y/N]: "
        ).strip().lower()
        save_session = ans in ("y", "yes", "i", "igen")
    elif save_session is None:
        save_session = bool(conf.get("save_session", PERSISTENT_COOKIES.is_dir()))

    cookie_dir = _ensure_dir_700(PERSISTENT_COOKIES if save_session else TEMP_COOKIES)
    _sync_tmp_pyicloud(cookie_dir)

    password: str | None = None
    if interactive:
        password = getpass.getpass(f"Password for {resolved_id} (Enter if cached): ") or None

    api = PyiCloudService(
        resolved_id,
        password=password,
        cookie_directory=str(cookie_dir),
    )
    if api.requires_2fa or api.requires_2sa:
        if not interactive:
            raise RuntimeError("iCloud session requires 2FA. Run `./litunes_icloud.py login`.")
        _handle_2fa(api)

    _sync_tmp_pyicloud(cookie_dir)
    if save_session:
        _save_conf({"apple_id": resolved_id, "save_session": True})
    return api


def cmd_login(args: argparse.Namespace) -> int:
    save_flag: bool | None = True if args.save else (False if args.no_save else None)
    api = _get_api(apple_id=args.apple_id, interactive=True, save_session=save_flag)
    print(f"Signed in as: {api.account_name}")
    if CONF_FILE.exists() and _load_conf().get("save_session"):
        print(f"Session saved persistently in: {PERSISTENT_COOKIES}")
    else:
        print(f"Temporary session only (stored in {TEMP_COOKIES}, not persisted across reboots).")
    return 0


def cmd_logout(_args: argparse.Namespace) -> int:
    for path in (
        PERSISTENT_COOKIES,
        TEMP_COOKIES,
        Path(tempfile.gettempdir()) / "pyicloud" / _USER_NAME,
    ):
        if path.exists():
            shutil.rmtree(path, ignore_errors=True)
    if CONF_FILE.exists():
        CONF_FILE.unlink()
    print("Logged out: removed saved Apple ID config and all session cookies.")
    return 0


def _fmt_bytes(b: int | float) -> str:
    val = float(b)
    for u in ("B", "KB", "MB", "GB", "TB"):
        if val < 1024.0 or u == "TB":
            return f"{val:.2f} {u}" if u != "B" else f"{int(val)} B"
        val /= 1024.0
    return f"{int(b)} B"


def cmd_storage(args: argparse.Namespace) -> int:
    api = _get_api(args.apple_id)
    acc = api.account
    storage = getattr(acc, "storage", None)
    if args.json:
        if hasattr(storage, "data") and isinstance(storage.data, dict):
            payload = storage.data
        else:
            u = getattr(storage, "usage", None)
            total_b = int(getattr(u, "total_storage_in_bytes", 0) or 0) if u else 0
            used_b = int(getattr(u, "used_storage_in_bytes", 0) or 0) if u else 0
            avail_b = (
                int(getattr(u, "available_storage_in_bytes", max(0, total_b - used_b)) or 0)
                if u
                else 0
            )
            media_list = [
                {
                    "mediaKey": str(k),
                    "usageInBytes": int(getattr(v, "usage_in_bytes", 0) or 0),
                }
                for k, v in (getattr(storage, "usages_by_media", None) or {}).items()
            ]
            payload = {
                "storageUsageInfo": {
                    "totalStorageInBytes": total_b,
                    "usedStorageInBytes": used_b,
                    "availableStorageInBytes": avail_b,
                },
                "storageUsageByMedia": media_list,
            }
        print(json.dumps(payload, indent=2, default=str))
        return 0
    print(f"=== iCloud Account: {api.account_name} ===")
    if storage and hasattr(storage, "usage"):
        u = storage.usage
        print(f"  Total:     {_fmt_bytes(getattr(u, 'total_storage_in_bytes', 0))}")
        print(f"  Used:      {_fmt_bytes(getattr(u, 'used_storage_in_bytes', 0))}")
        print(f"  Available: {_fmt_bytes(getattr(u, 'available_storage_in_bytes', 0))}")
    if storage and hasattr(storage, "usages_by_media"):
        print("\n=== Usage by Media ===")
        for k, v in storage.usages_by_media.items():
            used = getattr(v, "usage_in_bytes", 0)
            print(f"  {k:18s}: {_fmt_bytes(used)}")
    return 0


def _device_dict(d: Any) -> dict[str, Any]:
    data = getattr(d, "data", None)
    if isinstance(data, dict) and data:
        return data
    c = getattr(d, "_content", None)
    if isinstance(c, dict):
        return c
    return {}


def cmd_devices(args: argparse.Namespace) -> int:
    api = _get_api(args.apple_id)
    devs = list(api.devices)
    if any(
        not _device_dict(d).get("location")
        or _device_dict(d).get("batteryLevel") is None
        or (_device_dict(d).get("batteryLevel") or 0) <= 0
        or _device_dict(d).get("batteryStatus") == "Unknown"
        for d in devs
    ):
        try:
            api.devices.refresh(locate=True)
            devs = list(api.devices)
        except Exception:
            pass
    if args.json:
        print(json.dumps([_device_dict(d) for d in devs], indent=2, default=str))
        return 0
    print(f"Find My Devices ({len(devs)}):")
    for idx, d in enumerate(devs):
        c = _device_dict(d)
        name = c.get("name", "?")
        model = c.get("deviceDisplayName") or c.get("deviceModel") or "?"
        bat = c.get("batteryLevel")
        bat_str = f"{bat * 100:.0f}%" if isinstance(bat, (int, float)) and bat >= 0 else "n/a"
        loc = d.location() or {}
        lat, lon = loc.get("latitude"), loc.get("longitude")
        loc_str = f"{lat:.5f}, {lon:.5f}" if lat is not None and lon is not None else "no location"
        print(f"  [{idx}] {name} ({model})  battery={bat_str}  location={loc_str}")
    return 0


def cmd_sound(args: argparse.Namespace) -> int:
    if not args.yes:
        print("Refusing to play Find My sound without --yes.", file=sys.stderr)
        return 2
    api = _get_api(args.apple_id)
    devs = list(api.devices)
    if args.index < 0 or args.index >= len(devs):
        raise IndexError(f"Device index {args.index} out of range (0..{len(devs)-1})")
    dev = devs[args.index]
    dev.play_sound()
    print(f"Played Find My sound on [{args.index}] {_device_dict(dev).get('name', '?')}")
    return 0


def _resolve_drive_node(api: PyiCloudService, path: str) -> Any:
    node = api.drive
    for part in [p for p in path.strip("/").split("/") if p]:
        node = node[part]
    return node


def cmd_drive_ls(args: argparse.Namespace) -> int:
    api = _get_api(args.apple_id)
    node = _resolve_drive_node(api, args.path)
    entries = node.dir()
    items = []
    for name in entries:
        child = node[name]
        kind = getattr(child, "type", "?")
        size = getattr(child, "size", None)
        items.append({
            "name": name,
            "kind": str(kind),
            "size": size if isinstance(size, int) else None,
        })
    items.sort(key=lambda it: (0 if it["kind"] in ("folder", "app_library") else 1, it["name"].lower()))
    norm_path = "/" + args.path.strip("/")
    if args.json:
        print(json.dumps({"path": norm_path, "entries": items}, indent=2))
        return 0
    print(f"iCloud Drive {norm_path} ({len(items)} items):")
    for it in items:
        sz_str = f" ({_fmt_bytes(it['size'])})" if isinstance(it["size"], int) else ""
        print(f"  [{it['kind']}] {it['name']}{sz_str}")
    return 0


def cmd_drive_pull(args: argparse.Namespace) -> int:
    api = _get_api(args.apple_id)
    node = _resolve_drive_node(api, args.remote_path)
    out = Path(args.output).expanduser().resolve()
    out.parent.mkdir(parents=True, exist_ok=True)
    with node.open(stream=True) as resp, out.open("wb") as fout:
        shutil.copyfileobj(resp.raw, fout)
    print(f"Downloaded iCloud Drive '{args.remote_path}' -> {out} ({out.stat().st_size:,} B)")
    return 0


def _upload_drive_recursive(parent_node: Any, src: Path) -> int:
    if src.is_file():
        with src.open("rb") as fin:
            parent_node.upload(fin)
        return 1
    if src.is_dir():
        target = getattr(parent_node, "root", parent_node)
        existing = set(parent_node.dir())
        if src.name not in existing:
            parent_node.mkdir(src.name)
            sub_node = None
            for _ in range(6):
                children = list(target.get_children(force=True))
                match = [c for c in children if c.name == src.name]
                if match:
                    sub_node = match[0]
                    break
                time.sleep(0.5)
            if sub_node is None:
                sub_node = parent_node[src.name]
        else:
            sub_node = parent_node[src.name]
        uploaded = 0
        for child in sorted(src.iterdir(), key=lambda p: p.name.lower()):
            if child.name.startswith("."):
                continue
            uploaded += _upload_drive_recursive(sub_node, child)
        return uploaded
    return 0


def _ensure_drive_dir(api: PyiCloudService, path: str) -> Any:
    node = api.drive
    for part in [p for p in path.strip("/").split("/") if p]:
        target = getattr(node, "root", node)
        if part not in set(node.dir()):
            node.mkdir(part)
            found = None
            for _ in range(6):
                children = list(target.get_children(force=True))
                match = [c for c in children if c.name == part]
                if match:
                    found = match[0]
                    break
                time.sleep(0.5)
            node = found if found is not None else node[part]
        else:
            node = node[part]
    return node


def cmd_drive_push(args: argparse.Namespace) -> int:
    api = _get_api(args.apple_id)
    remote_dir = args.remote_dir or "/"
    node = _ensure_drive_dir(api, remote_dir)
    total = 0
    for raw in args.paths:
        src = Path(raw).expanduser().resolve()
        if not src.exists():
            raise FileNotFoundError(f"Local path not found: {src}")
        total += _upload_drive_recursive(node, src)
    print(f"Uploaded {total} file(s) -> iCloud Drive /{remote_dir.strip('/')}")
    return 0


PHOTO_EXTS = {".jpg", ".jpeg", ".png", ".heic", ".heif", ".gif", ".webp", ".mov", ".mp4", ".m4v"}


def cmd_photos_push(args: argparse.Namespace) -> int:
    api = _get_api(args.apple_id)
    files: list[Path] = []
    for raw in args.paths:
        src = Path(raw).expanduser().resolve()
        if not src.exists():
            raise FileNotFoundError(f"Local path not found: {src}")
        if src.is_file():
            files.append(src)
        elif src.is_dir():
            for p in sorted(src.rglob("*")):
                if p.is_file() and not p.name.startswith(".") and p.suffix.lower() in PHOTO_EXTS:
                    files.append(p)
    uploaded = 0
    for f in files:
        api.photos.upload_file(str(f))
        uploaded += 1
    print(f"Uploaded {uploaded} media file(s) to iCloud Photos.")
    return 0


def cmd_drive_delete(args: argparse.Namespace) -> int:
    if not args.yes:
        print("Refusing to delete iCloud Drive item without --yes.", file=sys.stderr)
        return 2
    api = _get_api(args.apple_id)
    node = _resolve_drive_node(api, args.remote_path)
    node.delete()
    print(f"Moved iCloud Drive item '{args.remote_path}' to Trash.")
    return 0


def _find_photo_by_id(api: PyiCloudService, photo_id: str, max_scan: int = 500) -> Any:
    album = api.photos.all
    get_fn = getattr(album, "get", None)
    if callable(get_fn):
        found = get_fn(photo_id)
        if found is not None:
            return found
    for idx, photo in enumerate(album):
        if getattr(photo, "id", None) == photo_id:
            return photo
        if idx >= max_scan:
            break
    raise KeyError(f"Photo not found: {photo_id}")


def cmd_photos(args: argparse.Namespace) -> int:
    api = _get_api(args.apple_id)
    album = api.photos.all
    items = []
    for count, photo in enumerate(album):
        created_val = getattr(photo, "created", None)
        created_str = created_val.isoformat() if hasattr(created_val, "isoformat") else str(created_val or "")
        items.append({
            "id": str(getattr(photo, "id", "")),
            "filename": str(getattr(photo, "filename", "unknown")),
            "size": int(getattr(photo, "size", 0) or 0),
            "created": created_str,
            "item_type": str(getattr(photo, "item_type", "") or ""),
        })
        if count + 1 >= args.limit:
            break
    if args.json:
        print(json.dumps(items, indent=2))
        return 0
    print(f"iCloud Photos (showing up to {args.limit}):")
    for it in items:
        print(f"  {it['filename']}  ({it['size']:,} B, {it['created']})")
    return 0


def cmd_photo_pull(args: argparse.Namespace) -> int:
    api = _get_api(args.apple_id)
    photo = _find_photo_by_id(api, args.id)
    out = Path(args.output).expanduser().resolve()
    out.parent.mkdir(parents=True, exist_ok=True)
    dl = photo.download()
    out.write_bytes(dl.content if hasattr(dl, "content") else dl)
    print(f"Downloaded iCloud photo '{photo.filename}' -> {out} ({out.stat().st_size:,} B)")
    return 0


def cmd_photo_delete(args: argparse.Namespace) -> int:
    if not args.yes:
        print("Refusing to delete iCloud photo without --yes.", file=sys.stderr)
        return 2
    api = _get_api(args.apple_id)
    photo = _find_photo_by_id(api, args.id)
    ok = photo.delete()
    if not ok:
        raise RuntimeError(f"Failed to delete iCloud photo '{photo.filename}' ({args.id}).")
    print(f"Deleted iCloud photo '{photo.filename}' (moved to Recently Deleted).")
    return 0


def cmd_photos_pull(args: argparse.Namespace) -> int:
    api = _get_api(args.apple_id)
    out_dir = Path(args.output).expanduser().resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    count = 0
    for photo in api.photos.all:
        dst = out_dir / photo.filename
        dl = photo.download()
        dst.write_bytes(dl.content if hasattr(dl, "content") else dl)
        print(f"  -> {dst} ({dst.stat().st_size:,} B)")
        count += 1
        if count >= args.limit:
            break
    print(f"Downloaded {count} iCloud photos to {out_dir}")
    return 0


def cmd_contacts(args: argparse.Namespace) -> int:
    api = _get_api(args.apple_id)
    raw_contacts = api.contacts.all
    contacts = (raw_contacts() if callable(raw_contacts) else raw_contacts) or []
    print(f"iCloud Contacts ({len(contacts)}):")
    vcf_lines: list[str] = []
    for c in contacts:
        first = (c.get("firstName") or "").strip()
        last = (c.get("lastName") or "").strip()
        fn = " ".join(x for x in (first, last) if x) or c.get("companyName") or "Unknown"
        phones = [p.get("field") for p in (c.get("phones") or []) if p.get("field")]
        emails = [e.get("field") for e in (c.get("emailAddresses") or []) if e.get("field")]
        print(f"  {fn}  phones={phones}  emails={emails}")
        if args.vcf:
            vcf_lines.extend(["BEGIN:VCARD", "VERSION:3.0", f"N:{last};{first};;;", f"FN:{fn}"])
            for ph in phones:
                vcf_lines.append(f"TEL;TYPE=CELL:{ph}")
            for em in emails:
                vcf_lines.append(f"EMAIL;TYPE=INTERNET:{em}")
            vcf_lines.append("END:VCARD")
    if args.vcf:
        out = Path(args.vcf).expanduser().resolve()
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text("\n".join(vcf_lines) + "\n", encoding="utf-8")
        print(f"Exported vCard -> {out}")
    return 0


def cmd_calendar(args: argparse.Namespace) -> int:
    api = _get_api(args.apple_id)
    start = dt.datetime.now()
    end = start + dt.timedelta(days=args.days)
    if hasattr(api.calendar, "get_events"):
        events = api.calendar.get_events(start, end) or []
    else:
        events = api.calendar.events(start, end) or []
    print(f"iCloud Calendar events (next {args.days} days: {len(events)}):")
    for ev in events:
        if isinstance(ev, dict):
            sdate = ev.get("startDate")
            title = ev.get("title", "(no title)")
        else:
            sdate = getattr(ev, "startDate", getattr(ev, "localStartDate", "?"))
            title = getattr(ev, "title", "(no title)")
        print(f"  [{sdate}] {title}")
    return 0


def cmd_reminders(args: argparse.Namespace) -> int:
    api = _get_api(args.apple_id)
    print("iCloud Reminders:")
    raw_lists = api.reminders.lists
    if callable(raw_lists):
        rlists = list(raw_lists())
        for rl in rlists:
            title = getattr(rl, "title", None) or str(rl)
            res = api.reminders.list_reminders(rl)
            items = getattr(res, "reminders", None) or []
            print(f"  [{title}] ({len(items)} items)")
            for it in items:
                it_title = it.get("title", "?") if isinstance(it, dict) else getattr(it, "title", "?")
                print(f"    - {it_title}")
    else:
        for name, items in raw_lists.items():
            print(f"  [{name}] ({len(items)} items)")
            for it in items:
                print(f"    - {it.get('title', '?')}")
    return 0


def main() -> int:
    p = argparse.ArgumentParser(
        description="LiTunes iCloud CLI (pyicloud: Storage, Find My, Drive, Photos, Contacts, Calendar, Reminders).",
        formatter_class=argparse.RawDescriptionHelpFormatter,
        epilog=(
            "Examples:\n"
            "  litunes_icloud.py login\n"
            "  litunes_icloud.py storage\n"
            "  litunes_icloud.py devices\n"
            "  litunes_icloud.py drive-ls\n"
            "  litunes_icloud.py photos --limit 10\n"
            "  litunes_icloud.py contacts --vcf ./icloud_contacts.vcf\n"
            "  litunes_icloud.py logout"
        ),
    )
    p.add_argument("-a", "--apple-id", help="Apple ID email (uses saved config if omitted)")
    sub = p.add_subparsers(dest="command", required=True)

    p_login = sub.add_parser("login", help="Sign in to iCloud (2FA) and choose whether to save session")
    p_login.add_argument("--save", action="store_true", help="Save session persistently without prompting")
    p_login.add_argument("--no-save", action="store_true", help="Keep session temporary in /tmp without prompting")
    p_login.set_defaults(func=cmd_login)

    sub.add_parser("logout", help="Remove saved Apple ID config and all session cookies").set_defaults(func=cmd_logout)

    p_st = sub.add_parser("storage", help="Show iCloud account & storage breakdown")
    p_st.add_argument("--json", action="store_true", help="Print JSON output")
    p_st.set_defaults(func=cmd_storage)

    p_dev = sub.add_parser("devices", help="List Find My Apple devices, battery, and location")
    p_dev.add_argument("--json", action="store_true", help="Print JSON output")
    p_dev.set_defaults(func=cmd_devices)

    p_snd = sub.add_parser("sound", help="Play Find My sound on a device (requires --yes)")
    p_snd.add_argument("--index", type=int, default=0, help="Device index from `devices` (default: 0)")
    p_snd.add_argument("--yes", action="store_true", help="Confirm playing sound")
    p_snd.set_defaults(func=cmd_sound)

    p_dls = sub.add_parser("drive-ls", help="List iCloud Drive directory contents")
    p_dls.add_argument("path", nargs="?", default="/", help="Directory path in iCloud Drive (default: /)")
    p_dls.add_argument("--json", action="store_true", help="Print JSON output")
    p_dls.set_defaults(func=cmd_drive_ls)

    p_dget = sub.add_parser("drive-pull", help="Download a file from iCloud Drive")
    p_dget.add_argument("remote_path", help="File path in iCloud Drive")
    p_dget.add_argument("output", help="Local destination file path")
    p_dget.set_defaults(func=cmd_drive_pull)

    p_dput = sub.add_parser("drive-push", help="Upload files or folders recursively to iCloud Drive")
    p_dput.add_argument("paths", nargs="+", help="Local files or folders to upload")
    p_dput.add_argument("-d", "--dir", dest="remote_dir", default="/", help="Target directory in iCloud Drive (default: /)")
    p_dput.set_defaults(func=cmd_drive_push)

    p_phpush = sub.add_parser("photos-push", help="Upload local photos/videos (or folders) to iCloud Photos")
    p_phpush.add_argument("paths", nargs="+", help="Local image/video files or folders to upload")
    p_phpush.set_defaults(func=cmd_photos_push)

    p_ddel = sub.add_parser("drive-delete", help="Move an iCloud Drive item to Trash (requires --yes)")
    p_ddel.add_argument("remote_path", help="File or folder path in iCloud Drive")
    p_ddel.add_argument("--yes", action="store_true", help="Confirm deletion")
    p_ddel.set_defaults(func=cmd_drive_delete)

    p_ph = sub.add_parser("photos", help="List recent iCloud Photos")
    p_ph.add_argument("-n", "--limit", type=int, default=20, help="Max photos to list (default: %(default)s)")
    p_ph.add_argument("--json", action="store_true", help="Print JSON output")
    p_ph.set_defaults(func=cmd_photos)

    p_phget = sub.add_parser("photo-pull", help="Download a single iCloud Photo by ID")
    p_phget.add_argument("--id", required=True, help="Photo asset ID")
    p_phget.add_argument("output", help="Local destination file path")
    p_phget.set_defaults(func=cmd_photo_pull)

    p_phdel = sub.add_parser("photo-delete", help="Move an iCloud Photo to Recently Deleted (requires --yes)")
    p_phdel.add_argument("--id", required=True, help="Photo asset ID")
    p_phdel.add_argument("--yes", action="store_true", help="Confirm deletion")
    p_phdel.set_defaults(func=cmd_photo_delete)

    p_php = sub.add_parser("photos-pull", help="Download recent iCloud Photos")
    p_php.add_argument("output", help="Destination directory")
    p_php.add_argument("-n", "--limit", type=int, default=10, help="Max photos to download (default: %(default)s)")
    p_php.set_defaults(func=cmd_photos_pull)

    p_ct = sub.add_parser("contacts", help="List iCloud Contacts (optionally export .vcf)")
    p_ct.add_argument("--vcf", help="Export contacts to vCard file")
    p_ct.set_defaults(func=cmd_contacts)

    p_cal = sub.add_parser("calendar", help="List upcoming iCloud Calendar events")
    p_cal.add_argument("--days", type=int, default=14, help="Days ahead to query (default: %(default)s)")
    p_cal.set_defaults(func=cmd_calendar)

    sub.add_parser("reminders", help="List iCloud Reminders").set_defaults(func=cmd_reminders)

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
