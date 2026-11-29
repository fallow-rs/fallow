//! Read and write `telemetry.json`.
//!
//! A write replaces the file through a temporary file and a rename, so that a
//! concurrent reader such as `fallow telemetry status` sees the old file or
//! the new file, never a partial file (#5508).

use std::path::{Path, PathBuf};

use super::TelemetryConfig;

pub(super) fn read_config_from(path: &Path) -> Result<TelemetryConfig, String> {
    let raw = std::fs::read_to_string(path).map_err(|err| err.to_string())?;
    serde_json::from_str(&raw).map_err(|err| err.to_string())
}

pub(super) fn write_config_to(path: &Path, config: &TelemetryConfig) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    let mut raw = serde_json::to_string_pretty(config).map_err(|err| err.to_string())?;
    raw.push('\n');
    // Follow a symlink and keep the mode of an existing file, as the former
    // in-place write did.
    let target = link_target(path);
    let previous_mode = file_mode(&target);
    fallow_types::atomic_file::write_atomic_synced(&target, raw.as_bytes())
        .map_err(|err| err.to_string())?;
    restore_file_mode(&target, previous_mode);
    Ok(())
}

/// The file that a write to `path` must replace. A symlink resolves to its
/// target, also when the target does not exist yet, so the rename keeps the
/// link.
fn link_target(path: &Path) -> PathBuf {
    if let Ok(resolved) = std::fs::canonicalize(path) {
        return resolved;
    }
    match std::fs::read_link(path) {
        Ok(target) => path
            .parent()
            .map_or_else(|| target.clone(), |parent| parent.join(&target)),
        Err(_) => path.to_path_buf(),
    }
}

#[cfg(unix)]
fn file_mode(path: &Path) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(path)
        .ok()
        .map(|metadata| metadata.permissions().mode() & 0o7777)
}

#[cfg(not(unix))]
fn file_mode(_path: &Path) -> Option<u32> {
    None
}

/// Give a replaced file the mode of the file it replaced. A new file keeps
/// the umask default, as with `std::fs::write`.
#[cfg(unix)]
fn restore_file_mode(path: &Path, mode: Option<u32>) {
    use std::os::unix::fs::PermissionsExt as _;
    let Some(mode) = mode else {
        return;
    };
    if file_mode(path) != Some(mode) {
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
    }
}

#[cfg(not(unix))]
fn restore_file_mode(_path: &Path, _mode: Option<u32>) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_config_from_returns_err_on_missing_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("nonexistent.json");
        assert!(
            read_config_from(&path).is_err(),
            "missing file must return Err"
        );
    }

    #[test]
    fn read_config_from_returns_err_on_invalid_json() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("bad.json");
        std::fs::write(&path, "{ not valid json }").expect("write");
        assert!(
            read_config_from(&path).is_err(),
            "invalid JSON must return Err"
        );
    }

    #[test]
    fn write_config_creates_parent_directories() {
        let dir = tempfile::tempdir().expect("tempdir");
        let deep = dir.path().join("a").join("b").join("telemetry.json");
        let config = TelemetryConfig::default();
        write_config_to(&deep, &config).expect("write must create parent dirs");
        assert!(deep.exists(), "config file must be created");
    }

    /// Regression for #5508: `telemetry status` read an empty file while
    /// `telemetry enable` wrote it, and reported `off` with an explicit
    /// decision.
    #[cfg_attr(miri, ignore = "the filesystem is blocked by Miri isolation")]
    #[test]
    fn a_reader_never_sees_a_partly_written_config() {
        const WRITES: usize = 300;
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("telemetry.json");
        let config = TelemetryConfig {
            enabled: true,
            prompt_shown: true,
            explicit_decision: true,
            install_id: Some("a".repeat(64)),
            ..TelemetryConfig::default()
        };
        write_config_to(&path, &config).expect("seed config");

        let writer = {
            let path = path.clone();
            std::thread::spawn(move || {
                for _ in 0..WRITES {
                    write_config_to(&path, &config).expect("rewrite config");
                }
            })
        };
        let mut torn_reads = 0_usize;
        // `is_finished` also ends the loop when the writer panics.
        while !writer.is_finished() {
            std::thread::yield_now();
            // An open error during a Windows rename is not a torn read. Only
            // content that does not parse shows a partial write.
            if let Ok(raw) = std::fs::read_to_string(&path)
                && serde_json::from_str::<TelemetryConfig>(&raw).is_err()
            {
                torn_reads += 1;
            }
        }
        writer.join().expect("writer thread");
        assert_eq!(torn_reads, 0, "a reader saw a partly written config");
    }

    #[cfg(unix)]
    #[cfg_attr(miri, ignore = "the filesystem is blocked by Miri isolation")]
    #[test]
    fn a_rewrite_keeps_the_mode_of_the_config_file() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("telemetry.json");
        write_config_to(&path, &TelemetryConfig::default()).expect("seed config");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).expect("chmod");
        write_config_to(&path, &TelemetryConfig::default()).expect("rewrite config");
        let mode = std::fs::metadata(&path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o7777;
        assert_eq!(mode, 0o600);
    }

    #[cfg(unix)]
    #[cfg_attr(miri, ignore = "the filesystem is blocked by Miri isolation")]
    #[test]
    fn a_rewrite_keeps_a_symlinked_config_linked() {
        let dir = tempfile::tempdir().expect("tempdir");
        let real = dir.path().join("real.json");
        let link = dir.path().join("telemetry.json");
        write_config_to(&real, &TelemetryConfig::default()).expect("seed config");
        std::os::unix::fs::symlink(&real, &link).expect("symlink");
        let config = TelemetryConfig {
            enabled: true,
            ..TelemetryConfig::default()
        };
        write_config_to(&link, &config).expect("rewrite through link");
        assert!(
            link.symlink_metadata()
                .expect("link")
                .file_type()
                .is_symlink()
        );
        assert!(read_config_from(&real).expect("read real").enabled);
    }

    #[cfg(unix)]
    #[cfg_attr(miri, ignore = "the filesystem is blocked by Miri isolation")]
    #[test]
    fn a_write_through_a_dangling_link_creates_the_link_target() {
        let dir = tempfile::tempdir().expect("tempdir");
        let link = dir.path().join("telemetry.json");
        std::os::unix::fs::symlink("real.json", &link).expect("symlink");
        write_config_to(&link, &TelemetryConfig::default()).expect("write through link");
        assert!(
            link.symlink_metadata()
                .expect("link")
                .file_type()
                .is_symlink()
        );
        assert!(read_config_from(&dir.path().join("real.json")).is_ok());
    }
}
