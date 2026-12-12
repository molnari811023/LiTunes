# Changelog

All notable changes to **LiTunes** are documented in this file.

## [Unreleased]

### Added
- **First-Sync Library Init (`litunes media init`):** Native `prefs.rs` (`1232`-byte `iTunesPrefs` + `iTunesPrefs.plist`) and `init.rs` (`plan_init`, `run_init`, `--dry-run`, `--yes`, `--host-name`) to initialize never-synced iPhones without external `rustunes` runtime dependencies.
- **Media Read-Back Verification (`litunes media verify`):** `verify.rs` verifies SQLite catalogue rows, AFC files, byte sizes, and artwork after `media add` (opt-out with `--no-verify`).
- **Cover Art Normalization (`cover.rs`):** Magic-byte sniffing (JPEG, PNG, GIF, BMP, TIFF, WebP), multi-picture selection, and baseline JPEG normalization (`<= 1500 px`, white-flattened alpha) via `ffmpeg` with pure-Rust `image` fallback.
- **TUI Log Bar & Progress (`apps/litunes-tui/src/log.rs`):** Bounded ring buffer (`LogBuffer`), level filtering, scrolling, and live progress/spinner updates.
- **Expanded Backup Categories & Exporters:** Voice Memos (`AppDomainGroup-group.com.apple.VoiceMemos.shared` with legacy `MediaDomain` fallback), Apple Journal (`moments.sqlite`), Safari Bookmarks/Reading List/History/Open Tabs, Calendar (`RRULE`/`VALARM`/`EXDATE`/attendees/attachments), Health, Books Highlights & Annotations, Shortcuts, Maps, Contact photos, SMS/iMessage attachments & `attributedBody` decoding, Notes media attachments, and `--json` manifests.
- **Offline Backup Regression Suite:** `scripts/test_litunes_backup_export.py` covering synthetic SQLite extraction and export.
- **CLI JSON & Human Output Improvements:**
  - Unified `litunes.error` JSON error envelope when `--json` is active.
  - `litunes media qr-import --json --once --no-wait`.
  - Unwrapped JSON payloads for `litunes --json icloud *` commands (no double-encoded JSON strings).
  - Clean human-readable formatting in `print_out` instead of `{:#?}` Rust Debug dumps.
- **Vendored `rsplay` (`vendor/rsplay/`):** Self-contained workspace build from a fresh clone.
- **Updated `python-pyicloud` Arch Package (`2026.12.0-2`):** Includes `fix-contacts-and-reminders-cli.patch` (upstream PRs `timlaing/pyicloud#611` & `#612`).
- **CI Workflow (`.github/workflows/ci.yml`):** Automated Linux/Windows Rust builds + tests and Python offline backup tests.

### Fixed
- `litunes service backup-export`: changed `kind` from optional positional to `-k/--kind <KIND>` (fixes clap debug-assert panic).
- `litunes service backup-encryption`: switched to `idevicebackup2 encryption on|off` with `Manifest.plist` `IsEncrypted` verification (fixes silent-success bug).
- `litunes media mount`: removed empty `VoiceMemos/` folder creation and broken AFC `/Recordings` mount.
- Replaced `.unwrap()` calls in `crates/litunes-media/src/books/{epub,pdf,plist_catalog}.rs` tests with explicit `.expect(...)`.

## [0.1.0-2] - 2026-12-09

### Added
- Music Playlists (`com.apple.atc` metadata-only sync) in CLI and TUI (`Shift+P`, `Media -> Playlists`).
- Camera Roll Wi-Fi QR Import (`qr_import.rs`, `:8080`, half-block terminal QR, Apple Shortcut manifest).
- AirPlay Screen Mirroring (`rsplay`) with H.264 video, dynamic rotation, AAC-ELD/ALAC/PCM audio piping (`mpv`/`ffplay`), and `avahi-publish` / `dns-sd` / pure-Rust `mdns-sd` mDNS advertisement.
- App Documents `.Trash` / `.Trashes` scanner and cleaner (`trash-scan`, `clean-trash`, TUI `t`/`T`).
- Multi-device switcher (`F2`), USB-over-Wi-Fi priority, Wi-Fi Sync toggle (`EnableWifiConnections`), 2-step Jailbreak check, Reveal Developer Mode Menu, and USB cable/charger negotiation diagnostics.
- Pure-Rust `mobilebackup2`, `misagent`, and `screenshotr` support, plus Windows portability fixes (`plist_catalog.rs` UUID v4).

## [0.1.0] - 2026-12-07

### Added
- Initial Rust workspace (`litunes-core`, `litunes-media`, `litunes-service`, `litunes-apps`, `litunes-icloud`, `litunes-cli`, `litunes-tui`), Arch `PKGBUILD`, bundled `scripts/`, and Frida protocol reverse-engineering archive (`iphone_frida_test/`).
