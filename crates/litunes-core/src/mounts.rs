// SPDX-License-Identifier: GPL-3.0-or-later
//! Linux `/proc/mounts` helpers powered by `proc-mounts` (with safe no-op fallbacks on non-Linux):
//! - `tmpfs` detection for RAM-first session directories (`openroot`)
//! - active mountpoint detection (catching stale FUSE mounts even when `stat()` returns `ENOTCONN`).

use std::fs;
use std::path::{Path, PathBuf};

#[cfg(target_os = "linux")]
fn iter_mounts_from_str(mounts_content: &str) -> Vec<proc_mounts::MountInfo> {
    proc_mounts::MountIter::new_from_reader(std::io::Cursor::new(mounts_content.as_bytes()))
        .flatten()
        .collect()
}

#[cfg(target_os = "linux")]
fn read_active_mounts() -> Vec<proc_mounts::MountInfo> {
    proc_mounts::MountIter::new()
        .map(|it| it.flatten().collect())
        .unwrap_or_default()
}

/// Parse `/proc/mounts`-formatted text and return all `tmpfs` mountpoints sorted longest-first.
pub fn parse_tmpfs_mounts(mounts_content: &str) -> Vec<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        let mut mounts: Vec<PathBuf> = iter_mounts_from_str(mounts_content)
            .into_iter()
            .filter(|m| m.fstype == "tmpfs")
            .map(|m| m.dest)
            .collect();
        mounts.sort_by(|a, b| b.as_os_str().len().cmp(&a.as_os_str().len()));
        mounts
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = mounts_content;
        Vec::new()
    }
}

#[cfg(target_os = "linux")]
fn is_path_on_tmpfs_in_entries(path: &Path, entries: &[proc_mounts::MountInfo]) -> bool {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut best_len = 0usize;
    let mut best_is_tmpfs = false;
    for m in entries {
        if canonical.starts_with(&m.dest) {
            let len = m.dest.as_os_str().len();
            if len >= best_len {
                best_len = len;
                best_is_tmpfs = m.fstype == "tmpfs";
            }
        }
    }
    best_is_tmpfs
}

/// Determine whether `path` resides on a `tmpfs` mount within `/proc/mounts`-formatted text.
pub fn is_path_on_tmpfs_in_mounts(path: &Path, mounts_content: &str) -> bool {
    #[cfg(target_os = "linux")]
    {
        let entries = iter_mounts_from_str(mounts_content);
        is_path_on_tmpfs_in_entries(path, &entries)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (path, mounts_content);
        false
    }
}

/// Return `true` when `path` is an existing directory backed by a Linux `tmpfs` (RAM) mount.
pub fn is_tmpfs(path: &Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        if !path.is_dir() {
            return false;
        }
        let entries = read_active_mounts();
        is_path_on_tmpfs_in_entries(path, &entries)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = path;
        false
    }
}

/// Return `true` if `mountpoint` is currently an active mount in `/proc/mounts`.
/// Works even for stale/broken FUSE mounts where `Path::exists()` fails with `ENOTCONN`.
pub fn is_mounted(mountpoint: &Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        let canonical = fs::canonicalize(mountpoint).ok();
        read_active_mounts().into_iter().any(|m| {
            m.dest == mountpoint
                || canonical
                    .as_deref()
                    .is_some_and(|c| m.dest == c)
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = mountpoint;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn proc_mounts_parses_tmpfs_and_octal_spaces() {
        let sample = "\
/dev/nvme0n1p2 / ext4 rw,relatime 0 0
tmpfs /tmp tmpfs rw,nosuid,nodev 0 0
tmpfs /run/user/1000 tmpfs rw,nosuid,nodev 0 0
tmpfs /mnt/ram\\040disk tmpfs rw,nosuid,nodev 0 0
/dev/nvme0n1p3 /var/tmp ext4 rw,relatime 0 0
";
        let mounts = parse_tmpfs_mounts(sample);
        assert_eq!(mounts.len(), 3);
        assert!(mounts.contains(&PathBuf::from("/mnt/ram disk")));
        assert!(is_path_on_tmpfs_in_mounts(Path::new("/tmp"), sample));
        assert!(is_path_on_tmpfs_in_mounts(Path::new("/run/user/1000"), sample));
        assert!(!is_path_on_tmpfs_in_mounts(Path::new("/var/tmp"), sample));
    }
}
