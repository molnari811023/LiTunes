// SPDX-License-Identifier: GPL-3.0-or-later
//! RAM-first (`tmpfs`) session directory picker and stale-directory sweeper
//! for "Open on PC" (`o`) temporary files (EPUB repack, Wi-Fi media cache, playlists).
//!
//! Uses `/proc/self/mounts` and `/proc/<pid>` on Linux (zero `unsafe`, zero extra deps)
//! so systems where `/tmp` is backed by a real disk automatically prefer `XDG_RUNTIME_DIR`
//! or `/dev/shm` (`tmpfs`) while preserving real `.epub`/`.pdf`/media file extensions.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const OPEN_DIR_PREFIX: &str = "litunes-open-";

static SESSION_OPEN_ROOT: OnceLock<PathBuf> = OnceLock::new();

#[cfg(unix)]
fn set_private_dir_perms(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
}

#[cfg(not(unix))]
fn set_private_dir_perms(_path: &Path) {}

/// Candidate base directories checked for `tmpfs` backing and stale session cleanup.
fn candidate_bases() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut push_unique = |p: PathBuf| {
        if !p.as_os_str().is_empty() && seen.insert(p.clone()) {
            out.push(p);
        }
    };
    push_unique(std::env::temp_dir());
    if let Some(rt) = std::env::var_os("XDG_RUNTIME_DIR")
        && !rt.is_empty()
    {
        push_unique(PathBuf::from(rt));
    }
    push_unique(PathBuf::from("/dev/shm"));
    push_unique(PathBuf::from("/tmp"));
    out
}

/// Parse `/proc/self/mounts` lines and return mount points whose filesystem type is `tmpfs`.
pub fn parse_tmpfs_mounts(mounts_content: &str) -> Vec<PathBuf> {
    let mut mounts = Vec::new();
    for line in mounts_content.lines() {
        let mut cols = line.split_whitespace();
        let _dev = cols.next();
        let Some(mp) = cols.next() else {
            continue;
        };
        let Some(fstype) = cols.next() else {
            continue;
        };
        if fstype == "tmpfs" {
            // Unescape standard octal space escape (`\040`) used in /proc/mounts.
            let unescaped = mp.replace("\\040", " ");
            mounts.push(PathBuf::from(unescaped));
        }
    }
    // Sort longest mountpoint first so nested mounts match most specifically.
    mounts.sort_by(|a, b| b.as_os_str().len().cmp(&a.as_os_str().len()));
    mounts
}

/// Determine whether `path` resides on a `tmpfs` mount using a list of tmpfs mountpoints
/// and all mountpoints (checking the deepest matching mountpoint).
fn is_path_on_tmpfs_in_mounts(path: &Path, mounts_content: &str) -> bool {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut best_len = 0usize;
    let mut best_is_tmpfs = false;
    for line in mounts_content.lines() {
        let mut cols = line.split_whitespace();
        let _dev = cols.next();
        let Some(mp_raw) = cols.next() else {
            continue;
        };
        let Some(fstype) = cols.next() else {
            continue;
        };
        let mp = PathBuf::from(mp_raw.replace("\\040", " "));
        if canonical.starts_with(&mp) {
            let len = mp.as_os_str().len();
            if len >= best_len {
                best_len = len;
                best_is_tmpfs = fstype == "tmpfs";
            }
        }
    }
    best_is_tmpfs
}

/// Return `true` when `path` is backed by a Linux `tmpfs` (RAM) filesystem.
pub fn is_tmpfs(path: &Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        if !path.is_dir() {
            return false;
        }
        let Ok(raw) = fs::read_to_string("/proc/self/mounts") else {
            return false;
        };
        is_path_on_tmpfs_in_mounts(path, &raw)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = path;
        false
    }
}

fn ensure_private_session_dir(base: &Path) -> std::io::Result<PathBuf> {
    let dir = base.join(format!("{OPEN_DIR_PREFIX}{}", std::process::id()));
    if let Ok(meta) = fs::symlink_metadata(&dir)
        && meta.file_type().is_symlink()
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "refusing to use symlinked session open directory",
        ));
    }
    fs::create_dir_all(&dir)?;
    set_private_dir_perms(&dir);
    Ok(dir)
}

/// Pick (and cache for this process) a private `0700` session directory for "Open on PC",
/// preferring a real `tmpfs` mount (`$TMPDIR`, `$XDG_RUNTIME_DIR`, `/dev/shm`, `/tmp`)
/// so EPUB repacks and temporary previews stay in RAM even on distros where `/tmp` is disk-backed.
pub fn session_open_dir() -> PathBuf {
    SESSION_OPEN_ROOT
        .get_or_init(|| {
            if let Some(override_dir) = std::env::var_os("LITUNES_OPEN_DIR")
                && !override_dir.is_empty()
            {
                let p = PathBuf::from(override_dir);
                let is_symlink = fs::symlink_metadata(&p)
                    .map(|m| m.file_type().is_symlink())
                    .unwrap_or(false);
                if !is_symlink && fs::create_dir_all(&p).is_ok() {
                    set_private_dir_perms(&p);
                    return p;
                }
            }
            let bases = candidate_bases();
            for base in &bases {
                if is_tmpfs(base)
                    && let Ok(dir) = ensure_private_session_dir(base)
                {
                    return dir;
                }
            }
            // Fallback to default temp_dir if no tmpfs was available/writable.
            let fallback = std::env::temp_dir();
            ensure_private_session_dir(&fallback)
                .unwrap_or_else(|_| fallback.join(format!("{OPEN_DIR_PREFIX}{}", std::process::id())))
        })
        .clone()
}

/// Extract the PID from a `litunes-open-<pid>` directory name.
pub fn extract_open_dir_pid(name: &str) -> Option<u32> {
    name.strip_prefix(OPEN_DIR_PREFIX)?.parse::<u32>().ok()
}

fn pid_is_alive(pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    {
        Path::new("/proc").join(pid.to_string()).exists()
    }
    #[cfg(not(target_os = "linux"))]
    {
        pid == std::process::id()
    }
}

/// Remove leftover `litunes-open-<dead_pid>` directories (and legacy `/tmp/litunes-open`)
/// from previous crashed sessions. Safe to call at TUI startup.
pub fn cleanup_stale_open_dirs() {
    let my_pid = std::process::id();
    for base in candidate_bases() {
        let Ok(rd) = fs::read_dir(&base) else {
            continue;
        };
        for entry in rd.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() || !meta.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if name == "litunes-open" {
                let _ = fs::remove_dir_all(&path);
                continue;
            }
            if let Some(pid) = extract_open_dir_pid(&name)
                && pid != my_pid
                && !pid_is_alive(pid)
            {
                let _ = fs::remove_dir_all(&path);
            }
        }
    }
}

/// Remove the current process's session open directory on clean TUI exit.
pub fn cleanup_session_open_dir() {
    if let Some(dir) = SESSION_OPEN_ROOT.get() {
        let _ = fs::remove_dir_all(dir);
    }
    let _ = fs::remove_dir_all(std::env::temp_dir().join("litunes-open"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tmpfs_mounts_and_distinguishes_disk_vs_tmpfs() {
        let sample = "\
/dev/nvme0n1p2 / ext4 rw,relatime 0 0
tmpfs /tmp tmpfs rw,nosuid,nodev 0 0
tmpfs /dev/shm tmpfs rw,nosuid,nodev 0 0
tmpfs /run/user/1000 tmpfs rw,nosuid,nodev 0 0
/dev/nvme0n1p3 /var/tmp ext4 rw,relatime 0 0
";
        let mounts = parse_tmpfs_mounts(sample);
        assert_eq!(mounts.len(), 3);
        assert!(is_path_on_tmpfs_in_mounts(Path::new("/tmp"), sample));
        assert!(is_path_on_tmpfs_in_mounts(Path::new("/dev/shm"), sample));
        assert!(is_path_on_tmpfs_in_mounts(Path::new("/run/user/1000"), sample));
        assert!(!is_path_on_tmpfs_in_mounts(Path::new("/var/tmp"), sample));
        assert!(!is_path_on_tmpfs_in_mounts(Path::new("/home/user"), sample));
    }

    #[test]
    fn extracts_pid_from_session_dir_name() {
        assert_eq!(extract_open_dir_pid("litunes-open-12345"), Some(12345));
        assert_eq!(extract_open_dir_pid("litunes-open"), None);
        assert_eq!(extract_open_dir_pid("litunes-open-abc"), None);
        assert_eq!(extract_open_dir_pid("other-123"), None);
    }
}
