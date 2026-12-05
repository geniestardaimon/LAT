use std::fs::OpenOptions;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

/// Upper bound for every local state file LAT reads (config, profiles, runs,
/// shard reports, baselines). Keeps a huge local file from exhausting memory.
pub const MAX_STATE_BYTES: u64 = 16 * 1024 * 1024;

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
        if !current.exists() && legacy.is_dir() {
            let linked = std::fs::symlink_metadata(&legacy)
                .map(|metadata| metadata.file_type().is_symlink())
                .unwrap_or(true);
            if !linked {
                let _ = std::fs::rename(&legacy, &current);
            }
        }
    }
    current
}

/// Read a local state file with an explicit byte ceiling.
pub fn read_limited(path: &Path, max_bytes: u64) -> Result<String> {
    let metadata =
        std::fs::metadata(path).with_context(|| format!("could not stat {}", path.display()))?;
    if !metadata.is_file() {
        bail!("{} is not a regular file", path.display());
    }
    if metadata.len() > max_bytes {
        bail!(
            "{} is {} bytes; the limit is {} bytes",
            path.display(),
            metadata.len(),
            max_bytes
        );
    }
    let mut file =
        std::fs::File::open(path).with_context(|| format!("could not open {}", path.display()))?;
    let mut raw = String::new();
    file.read_to_string(&mut raw)
        .with_context(|| format!("could not read {}", path.display()))?;
    Ok(raw)
}

/// Write a state file that only the current user should read.
pub fn write_private(path: &Path, contents: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
        .with_context(|| format!("could not open {} for writing", path.display()))?;
    restrict(&file, path)?;
    file.write_all(contents)
        .with_context(|| format!("could not write {}", path.display()))?;
    Ok(())
}

/// Append to a state file that only the current user should read.
pub fn open_private_append(path: &Path) -> Result<std::fs::File> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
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

#[cfg(not(unix))]
fn restrict(_file: &std::fs::File, _path: &Path) -> Result<()> {
    // %USERPROFILE% is already scoped to the current user on Windows.
    Ok(())
}
