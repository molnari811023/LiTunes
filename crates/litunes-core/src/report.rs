// SPDX-License-Identifier: GPL-3.0-or-later
//! Persistent operation logs (`~/.local/share/litunes/logs/`) and privacy-redacted
//! diagnostic report helpers (`litunes logs` / `litunes report`).

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::Serialize;

/// Keep at most this many rotated session log files in `logs_dir()`.
pub const MAX_LOG_FILES: usize = 30;

#[derive(Clone, Debug, Serialize)]
pub struct LogFileInfo {
    pub name: String,
    pub path: String,
    pub size_bytes: u64,
    pub modified_epoch_secs: u64,
}

/// Base XDG data directory for LiTunes (`$XDG_DATA_HOME/litunes` or `$HOME/.local/share/litunes`).
pub fn data_dir() -> PathBuf {
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME")
        && !xdg.is_empty()
    {
        return PathBuf::from(xdg).join("litunes");
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    home.join(".local").join("share").join("litunes")
}

/// Directory storing rotated session/operation logs (`~/.local/share/litunes/logs`).
pub fn logs_dir() -> PathBuf {
    data_dir().join("logs")
}

/// Directory storing generated redacted bug reports (`~/.local/share/litunes/reports`).
pub fn reports_dir() -> PathBuf {
    data_dir().join("reports")
}

#[cfg(unix)]
fn set_private_dir_perms(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
}

#[cfg(not(unix))]
fn set_private_dir_perms(_path: &Path) {}

#[cfg(unix)]
fn set_private_file_perms(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn set_private_file_perms(_path: &Path) {}

/// Format a UTC timestamp as `YYYYMMDD-HHMMSS` using Howard Hinnant's civil-from-days formula.
pub fn utc_timestamp_compact(now: SystemTime) -> String {
    let secs = now
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hh = rem / 3600;
    let mm = (rem % 3600) / 60;
    let ss = rem % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);

    format!("{year:04}{m:02}{d:02}-{hh:02}{mm:02}{ss:02}")
}

/// Create a new private (`0600`) log file under `logs_dir()` and rotate old logs beyond `MAX_LOG_FILES`.
pub fn create_session_log_file(prefix: &str) -> Result<PathBuf> {
    let dir = logs_dir();
    fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    set_private_dir_perms(&dir);

    let safe_prefix: String = prefix
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let stamp = utc_timestamp_compact(SystemTime::now());
    let pid = std::process::id();
    let path = dir.join(format!("{stamp}-{safe_prefix}-{pid}.log"));
    {
        let _ = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .with_context(|| format!("creating log file {}", path.display()))?;
    }
    set_private_file_perms(&path);
    rotate_logs_in(&dir, MAX_LOG_FILES);
    Ok(path)
}

/// Append a single line to an existing log file (best-effort, ignores errors).
pub fn append_log_line(path: &Path, line: &str) {
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{line}");
    }
}

fn rotate_logs_in(dir: &Path, keep: usize) {
    let mut files = list_log_files_in(dir);
    if files.len() <= keep {
        return;
    }
    for old in files.drain(keep..) {
        let _ = fs::remove_file(old.path);
    }
}

/// List `.log` files in `logs_dir()`, newest first.
pub fn list_log_files() -> Vec<LogFileInfo> {
    list_log_files_in(&logs_dir())
}

fn list_log_files_in(dir: &Path) -> Vec<LogFileInfo> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("log") {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let modified_epoch_secs = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        out.push(LogFileInfo {
            name,
            path: path.display().to_string(),
            size_bytes: meta.len(),
            modified_epoch_secs,
        });
    }
    out.sort_by(|a, b| {
        b.modified_epoch_secs
            .cmp(&a.modified_epoch_secs)
            .then_with(|| b.name.cmp(&a.name))
    });
    out
}

/// Read the last `max_lines` lines from a log file.
pub fn read_log_tail(path: &Path, max_lines: usize) -> Result<String> {
    let raw = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let lines: Vec<&str> = raw.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    Ok(lines[start..].join("\n"))
}

/// Save a redacted diagnostic report to `reports_dir()` (or `out_path`) with `0600` permissions.
pub fn save_report(content: &str, out_path: Option<&Path>) -> Result<PathBuf> {
    let target = match out_path {
        Some(p) => {
            if let Some(parent) = p.parent()
                && !parent.as_os_str().is_empty()
            {
                fs::create_dir_all(parent)
                    .with_context(|| format!("creating {}", parent.display()))?;
            }
            p.to_path_buf()
        }
        None => {
            let dir = reports_dir();
            fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
            set_private_dir_perms(&dir);
            let stamp = utc_timestamp_compact(SystemTime::now());
            dir.join(format!("litunes-report-{stamp}.txt"))
        }
    };
    fs::write(&target, content).with_context(|| format!("writing {}", target.display()))?;
    set_private_file_perms(&target);
    Ok(target)
}

/// Redact personally identifying data (home paths, usernames, hostnames, emails,
/// Apple UDIDs, MAC addresses, non-loopback IPv4 addresses, and serial numbers)
/// so diagnostic reports and logs can be safely shared in public GitHub issues.
pub fn redact_text(input: &str) -> String {
    let home = std::env::var("HOME").ok().filter(|s| s.len() >= 2);
    let user = std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .ok()
        .filter(|s| s.len() >= 3);
    let host = fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| s.trim().to_string())
        .or_else(|| std::env::var("HOSTNAME").ok())
        .filter(|s| s.len() >= 3);

    redact_text_with_context(
        input,
        home.as_deref(),
        user.as_deref(),
        host.as_deref(),
    )
}

pub fn redact_text_with_context(
    input: &str,
    home: Option<&str>,
    user: Option<&str>,
    host: Option<&str>,
) -> String {
    let mut s = input.to_string();

    if let Some(h) = home
        && !h.is_empty()
    {
        s = s.replace(h, "<HOME>");
    }

    // Redact explicit `serial_number: ...` lines first.
    s = redact_labeled_values(&s, &["serial_number:", "SerialNumber:"], "<SERIAL>");

    // Token-level redaction for emails, UDIDs, MACs, IPv4s, username, and hostname.
    let mut out = String::with_capacity(s.len());
    for (line_idx, line) in s.split('\n').enumerate() {
        if line_idx > 0 {
            out.push('\n');
        }
        out.push_str(&redact_line(line, user, host));
    }
    out
}

fn redact_labeled_values(input: &str, labels: &[&str], replacement: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for (i, line) in input.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let mut handled = false;
        for label in labels {
            if let Some(pos) = line.find(label) {
                let prefix = &line[..pos + label.len()];
                let rest = &line[pos + label.len()..];
                let trimmed = rest.trim();
                if !trimmed.is_empty() && trimmed != "—" && trimmed != "null" {
                    out.push_str(prefix);
                    out.push(' ');
                    out.push_str(replacement);
                    handled = true;
                    break;
                }
            }
        }
        if !handled {
            out.push_str(line);
        }
    }
    out
}

fn is_token_sep(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';' | '"' | '\'' | '<' | '>' | '/' | '='
        )
}

fn redact_line(line: &str, user: Option<&str>, host: Option<&str>) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.char_indices().peekable();
    while let Some((start, ch)) = chars.peek().copied() {
        if is_token_sep(ch) {
            out.push(ch);
            chars.next();
            continue;
        }
        let mut end = start;
        while let Some((idx, c)) = chars.peek().copied() {
            if is_token_sep(c) {
                break;
            }
            end = idx + c.len_utf8();
            chars.next();
        }
        let tok = &line[start..end];
        let trimmed = tok.trim_end_matches(|c| matches!(c, '.' | ':' | '!' | '?'));
        let suffix = &tok[trimmed.len()..];

        if looks_like_email(trimmed) {
            out.push_str("<EMAIL>");
            out.push_str(suffix);
        } else if looks_like_udid(trimmed) {
            out.push_str("<UDID>");
            out.push_str(suffix);
        } else if looks_like_mac(trimmed) {
            out.push_str("<MAC>");
            out.push_str(suffix);
        } else if looks_like_non_loopback_ipv4(trimmed) {
            out.push_str("<IP>");
            out.push_str(suffix);
        } else if let Some(u) = user
            && trimmed == u
        {
            out.push_str("<USER>");
            out.push_str(suffix);
        } else if let Some(h) = host
            && trimmed.eq_ignore_ascii_case(h)
        {
            out.push_str("<HOST>");
            out.push_str(suffix);
        } else {
            out.push_str(tok);
        }
    }
    out
}

fn looks_like_email(tok: &str) -> bool {
    let Some((local, domain)) = tok.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && local
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+'))
        && domain
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
}

fn looks_like_udid(tok: &str) -> bool {
    // Modern Apple UDID: 8 hex + '-' + 16 hex (e.g. 00008130-001679E9340A001C)
    if let Some((a, b)) = tok.split_once('-')
        && a.len() == 8
        && b.len() == 16
        && a.chars().all(|c| c.is_ascii_hexdigit())
        && b.chars().all(|c| c.is_ascii_hexdigit())
    {
        return true;
    }
    // Legacy Apple UDID: 40 hex characters
    tok.len() == 40 && tok.chars().all(|c| c.is_ascii_hexdigit())
}

fn looks_like_mac(tok: &str) -> bool {
    let sep = if tok.contains(':') {
        ':'
    } else if tok.contains('-') {
        '-'
    } else {
        return false;
    };
    let parts: Vec<&str> = tok.split(sep).collect();
    parts.len() == 6
        && parts
            .iter()
            .all(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_hexdigit()))
}

fn looks_like_non_loopback_ipv4(tok: &str) -> bool {
    // Handle optional :port suffix
    let host = tok.split(':').next().unwrap_or(tok);
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() != 4 {
        return false;
    }
    let nums: Option<Vec<u8>> = parts.iter().map(|p| p.parse::<u8>().ok()).collect();
    let Some(octets) = nums else {
        return false;
    };
    // Preserve 127.0.0.1 and 0.0.0.0 (and version numbers like 0.1.0 which only have 3 parts)
    !(octets == [127, 0, 0, 1] || octets == [0, 0, 0, 0])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_home_user_host_email_udid_mac_ip_and_serial() {
        let raw = "\
path: /home/alice/Dokumentumok/iPhone_Backup/00008130-001679E9340A001C
legacy: 0123456789abcdef0123456789abcdef01234567
apple_id: alice.test@proton.me
wifi: 172.20.10.1 mac=a4:f8:41:e4:60:c0 host=workstation01 user=alice
serial_number: G746HH5HYW
loopback: 127.0.0.1 version: 27.2.1";

        let clean = redact_text_with_context(
            raw,
            Some("/home/alice"),
            Some("alice"),
            Some("workstation01"),
        );

        assert!(!clean.contains("/home/alice"));
        assert!(clean.contains("<HOME>/Dokumentumok/iPhone_Backup/<UDID>"));
        assert!(clean.contains("legacy: <UDID>"));
        assert!(clean.contains("apple_id: <EMAIL>"));
        assert!(clean.contains("172.20.10.1") == false);
        assert!(clean.contains("<IP>"));
        assert!(clean.contains("mac=<MAC>") || !clean.contains("a4:f8:41:e4:60:c0"));
        assert!(clean.contains("serial_number: <SERIAL>"));
        assert!(clean.contains("127.0.0.1"));
        assert!(clean.contains("27.2.1"));
    }

    #[test]
    fn utc_timestamp_formats_known_epoch() {
        assert_eq!(utc_timestamp_compact(UNIX_EPOCH), "19700101-000000");
    }
}
