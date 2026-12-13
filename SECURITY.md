# Security Policy

## Supported Versions

LiTunes is currently in pre-1.0 development (`0.1.x`). Security fixes are applied to the `main` branch and included in the latest Arch Linux package build.

## Reporting a Vulnerability

If you discover a security issue (for example, credential/session handling, backup password handling, path traversal, or local network server exposure), please **do not** open a public issue with exploit details.

Instead, report it privately via GitHub Security Advisories:
- https://github.com/molnari811023/LiTunes/security/advisories/new

Or contact the maintainer directly via email (`molnaristvan81@proton.me`).

## Security Design Notes

- **Passwords:** Backup and App Store passwords are never accepted via CLI arguments; use `--password-stdin`, environment variables (`LITUNES_BACKUP_PASSWORD`, `LITUNES_STORE_PASSWORD`), or hidden interactive prompts.
- **iCloud Sessions:** Stored under `~/.local/share/pyicloud` (`PYICLOUD_SESSION_DIR` override) with `0600` file permissions.
- **Camera Roll QR Import:** Serves files only over the local LAN with a per-session 96-bit random token (`?t=<token>`) checked in constant time; no external redirect or cloud relay is used.
- **Offline Backup Export:** All SQLite connections open in read-only mode (`mode=ro`), and extracted paths are checked against path traversal (`..` / absolute paths).
