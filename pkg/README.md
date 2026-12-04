# LiTunes Packages (`pkg/`)

This directory contains the Arch Linux `PKGBUILD`s and prebuilt `.pkg.tar.zst` packages required by **LiTunes**:

```text
pkg/
├── rustunes_patched/
│   ├── PKGBUILD
│   ├── litunes-media-types.patch
│   └── rustunes_patched-0.3.0-4-x86_64.pkg.tar.zst
└── python-pyicloud/
    ├── PKGBUILD
    ├── python-pyicloud.install
    └── python-pyicloud-2026.11.2-1-any.pkg.tar.zst
```

---

## 1. `rustunes_patched` (`0.3.0-4`)

Patched [`rustunes`](https://github.com/fbiba/rustunes) build extended for **LiTunes** with:
- Apple Books (`books list|add|remove|clear|pull` — EPUB unpacked ZIP re-packing & PDF)
- Audiobooks (`books list-audiobooks|add-audiobook|remove-audiobook` — `.m4b`, `.m4a`, auto-transcoded `.mp3`)
- Apple TV Movies (`movies list|add|remove|pull` — `.mp4`, `.m4v`)
- Podcasts (`podcasts list|add|remove|pull` — `.mp3`, `.m4a`)
- Ringtones (`ringtones list|add|remove|pull` — `.m4r`, auto-converted `.mp3`/`.m4a`/`.wav`/`.flac`)
- Synced Photos (`photos list|add|remove|clear` — `.jpg`, `.png` with `imth` v2 `.mthmb`)

### Install Prebuilt Arch Package
```bash
sudo pacman -U ./rustunes_patched/rustunes_patched-0.3.0-4-x86_64.pkg.tar.zst
```

### Or Rebuild from `PKGBUILD`
```bash
cd rustunes_patched && makepkg -si
```

---

## 2. `python-pyicloud` (`2026.11.2-1`)

> **IMPORTANT — Do NOT use the AUR `python-pyicloud` package!**  
> The version currently on AUR is outdated/broken with modern Apple iCloud authentication (SRP / 2FA) and **does not work** with `litunes_icloud.py`.  
> **You MUST install the updated `2026.11.2` package provided here** (which also bundles the updated `srp` and `tinyhtml` dependencies), or rebuild it from `./python-pyicloud/PKGBUILD`!

### Install Prebuilt Arch Package
```bash
sudo pacman -U ./python-pyicloud/python-pyicloud-2026.11.2-1-any.pkg.tar.zst
```

### Or Rebuild from `PKGBUILD`
```bash
cd python-pyicloud && makepkg -si
```

---

## 3. Standalone Binaries (`~/.local/bin`, Non-Arch Linux)

If you are not on Arch Linux (or prefer a local user install without `pacman`), copy the self-contained executables from `../bin/`:

```bash
mkdir -p ~/.local/bin
cp ../bin/rustunes ../bin/litunes-icloud ~/.local/bin/
chmod +x ~/.local/bin/rustunes ~/.local/bin/litunes-icloud
```

- `../bin/litunes-icloud` bundles `pyicloud 2026.11.2`, `srp`, and `tinyhtml` inside a single executable zipapp — no `pip` install or AUR package required.
- Make sure `usbmuxd` and `ffmpeg` are installed on your system.
