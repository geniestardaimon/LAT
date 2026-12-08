use std::fs::OpenOptions;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

/// Upper bound for every local state file LAT reads (config, profiles, runs,
/// shard reports, baselines). Keeps a huge local file from exhausting memory.
pub use crate::limits::MAX_STATE_BYTES;

pub fn home_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn data_dir() -> PathBuf {
    let home = home_dir();
    let current = home.join(".lat");
    for legacy_name in [".laost", ".ldost"] {
        let legacy = home.join(legacy_name);
        if current.exists() {
            break;
        }
        // symlink_metadata never follows the link, so a legacy symlink that
        // points at a directory cannot smuggle the migration elsewhere.
        let Ok(metadata) = std::fs::symlink_metadata(&legacy) else {
            continue;
        };
        if !metadata.is_dir() {
            continue;
        }
        if std::fs::rename(&legacy, &current).is_err() {
            continue;
        }
        if std::fs::symlink_metadata(&current)
            .map(|metadata| metadata.file_type().is_symlink())
            .unwrap_or(true)
        {
            let _ = std::fs::remove_file(&current);
        }
    }
    current
}

/// Read a local state file with an explicit byte ceiling.
pub fn read_limited(path: &Path, max_bytes: u64) -> Result<String> {
    // Refuse a symlink outright: the size checks below must describe the file
    // that is actually read, not the link target.
    let metadata = std::fs::symlink_metadata(path)
        .with_context(|| format!("could not stat {}", path.display()))?;
    if metadata.file_type().is_symlink() {
        bail!("{} is a symlink; refusing to read it", path.display());
    }
    if !metadata.is_file() {
        bail!("{} is not a regular file", path.display());
    }
    let file =
        std::fs::File::open(path).with_context(|| format!("could not open {}", path.display()))?;
    if !file
        .metadata()
        .with_context(|| format!("could not stat {}", path.display()))?
        .is_file()
    {
        bail!("{} is not a regular file", path.display());
    }
    // Read one byte past the ceiling instead of trusting a size raced between
    // stat and read; a growing or special file can no longer bypass the cap.
    let mut raw = String::new();
    let read = file
        .take(max_bytes.saturating_add(1))
        .read_to_string(&mut raw)
        .with_context(|| format!("could not read {}", path.display()))?;
    if read as u64 > max_bytes {
        bail!("{} exceeds the {} byte limit", path.display(), max_bytes);
    }
    Ok(raw)
}

/// Write a state file that only the current user should read.
///
/// The contents go to a fresh sibling file first, so a symlink at `path` is
/// replaced instead of followed and a crash never leaves a half-written state
/// file behind.
pub fn write_private(path: &Path, contents: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let temporary = temporary_path(path);
    let result = (|| -> Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .with_context(|| format!("could not create {}", temporary.display()))?;
        restrict(&file, &temporary)?;
        file.write_all(contents)
            .with_context(|| format!("could not write {}", temporary.display()))?;
        file.sync_all()?;
        replace(&temporary, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

/// Create or truncate a state file without following a symlink.
pub fn create_private(path: &Path) -> Result<std::fs::File> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    refuse_symlink(path)?;
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
        .with_context(|| format!("could not open {} for writing", path.display()))?;
    restrict(&file, path)?;
    Ok(file)
}

fn temporary_path(path: &Path) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "state".to_owned());
    path.with_file_name(format!(
        ".{name}.tmp-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

fn refuse_symlink(path: &Path) -> Result<()> {
    if let Ok(metadata) = std::fs::symlink_metadata(path) {
        if metadata.file_type().is_symlink() {
            bail!(
                "{} is a symlink; refusing to write through it",
                path.display()
            );
        }
    }
    Ok(())
}

#[cfg(unix)]
fn replace(from: &Path, to: &Path) -> Result<()> {
    std::fs::rename(from, to).with_context(|| format!("could not replace {}", to.display()))
}

#[cfg(not(unix))]
fn replace(from: &Path, to: &Path) -> Result<()> {
    if to.exists() {
        std::fs::remove_file(to).with_context(|| format!("could not replace {}", to.display()))?;
    }
    std::fs::rename(from, to).with_context(|| format!("could not replace {}", to.display()))
}

/// Append to a state file that only the current user should read.
pub fn open_private_append(path: &Path) -> Result<std::fs::File> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    refuse_symlink(path)?;
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("could not open {} for appending", path.display()))?;
    restrict(&file, path)?;
    Ok(file)
}

#[cfg(unix)]
fn restrict(file: &std::fs::File, _path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    file.set_permissions(std::fs::Permissions::from_mode(0o600))
        .context("could not restrict the state file permissions")
}

#[cfg(windows)]
fn restrict(_file: &std::fs::File, path: &Path) -> Result<()> {
    // %USERPROFILE% is already user-scoped, but tighten the ACL of files that
    // may live elsewhere (archives, reports) as well.
    let Ok(user) = std::env::var("USERNAME") else {
        return Ok(());
    };
    if user.trim().is_empty() {
        return Ok(());
    }
    let _ = std::process::Command::new("icacls")
        .arg(path)
        .arg("/inheritance:r")
        .arg("/grant:r")
        .arg(format!("{}:F", user.trim()))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lat-paths-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn write_private_replaces_contents_without_leftovers() {
        let dir = temp_dir("atomic");
        let path = dir.join("state.json");
        write_private(&path, b"one").unwrap();
        write_private(&path, b"two").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"two");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(dir).ok();
    }

    #[cfg(unix)]
    #[test]
    fn write_private_does_not_follow_a_symlink() {
        use std::os::unix::fs::symlink;
        let dir = temp_dir("symlink");
        let victim = dir.join("victim");
        std::fs::write(&victim, b"keep").unwrap();
        let path = dir.join("state.json");
        symlink(&victim, &path).unwrap();
        write_private(&path, b"new").unwrap();
        assert_eq!(std::fs::read(&victim).unwrap(), b"keep");
        assert!(!std::fs::symlink_metadata(&path)
            .unwrap()
            .file_type()
            .is_symlink());
        std::fs::remove_dir_all(dir).ok();
    }

    #[cfg(unix)]
    #[test]
    fn create_private_refuses_a_symlink() {
        use std::os::unix::fs::symlink;
        let dir = temp_dir("create-symlink");
        let victim = dir.join("victim");
        std::fs::write(&victim, b"keep").unwrap();
        let path = dir.join("stream.ndjson");
        symlink(&victim, &path).unwrap();
        assert!(create_private(&path).is_err());
        assert_eq!(std::fs::read(&victim).unwrap(), b"keep");
        std::fs::remove_dir_all(dir).ok();
    }
}
