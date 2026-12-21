//! Read and write `telemetry.json`.
//!
//! A write replaces the file through a temporary file and a rename, so that a
//! concurrent reader such as `fallow telemetry status` sees the old file or
//! the new file, never a partial file (#5508).

use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::CONFIG_SCHEMA_VERSION;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct TelemetryConfig {
    pub(super) schema_version: u8,
    pub(super) enabled: bool,
    pub(super) prompt_shown: bool,
    #[serde(default)]
    pub(super) explicit_decision: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) install_id: Option<String>,
    /// Preserves unknown top-level fields when updating an existing config file.
    #[serde(flatten)]
    pub(super) extra: serde_json::Map<String, serde_json::Value>,
}

impl Default for TelemetryConfig {
    fn default() -> Self {
        Self {
            schema_version: CONFIG_SCHEMA_VERSION,
            enabled: false,
            prompt_shown: false,
            explicit_decision: false,
            install_id: None,
            extra: serde_json::Map::new(),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ConfigReadError {
    Missing,
    Io(String),
    InvalidJson(String),
    UnsupportedVersion { found: u64, supported: u8 },
}

impl fmt::Display for ConfigReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => f.write_str("telemetry config file does not exist"),
            Self::Io(err) => write!(f, "could not read telemetry config: {err}"),
            Self::InvalidJson(err) => write!(f, "telemetry config contains invalid JSON: {err}"),
            Self::UnsupportedVersion { found, supported } => write!(
                f,
                "telemetry config uses unsupported schema_version {found} (this fallow version supports up to {supported})"
            ),
        }
    }
}

struct UniqueKeyObject(serde_json::Map<String, serde_json::Value>);

impl<'de> Deserialize<'de> for UniqueKeyObject {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;

        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = UniqueKeyObject;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a JSON object with unique keys")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                let mut entries = serde_json::Map::new();
                while let Some((key, value)) = map.next_entry::<String, serde_json::Value>()? {
                    if entries.contains_key(&key) {
                        return Err(serde::de::Error::custom(format!("duplicate field `{key}`")));
                    }
                    entries.insert(key, value);
                }
                Ok(UniqueKeyObject(entries))
            }
        }

        deserializer.deserialize_map(Visitor)
    }
}

pub(super) fn read_config_from(path: &Path) -> Result<TelemetryConfig, ConfigReadError> {
    let raw = std::fs::read_to_string(path).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            ConfigReadError::Missing
        } else {
            ConfigReadError::Io(err.to_string())
        }
    })?;
    let UniqueKeyObject(entries) =
        serde_json::from_str(&raw).map_err(|err| ConfigReadError::InvalidJson(err.to_string()))?;
    if let Some(found) = entries
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
        && found > u64::from(CONFIG_SCHEMA_VERSION)
    {
        return Err(ConfigReadError::UnsupportedVersion {
            found,
            supported: CONFIG_SCHEMA_VERSION,
        });
    }
    serde_json::from_value(serde_json::Value::Object(entries))
        .map_err(|err| ConfigReadError::InvalidJson(err.to_string()))
}

pub(super) fn load_or_default_for_write(path: &Path) -> Result<TelemetryConfig, ConfigReadError> {
    match read_config_from(path) {
        Ok(config) => Ok(config),
        Err(ConfigReadError::Missing) => Ok(TelemetryConfig::default()),
        Err(err) => Err(err),
    }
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
    fallow_io::atomic_file::write_atomic_synced(&target, raw.as_bytes())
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

    #[test]
    fn read_config_from_distinguishes_missing_corrupt_and_newer_schema() {
        let dir = tempfile::tempdir().expect("tempdir");
        let missing = dir.path().join("missing.json");
        assert_eq!(
            read_config_from(&missing).unwrap_err(),
            ConfigReadError::Missing
        );

        let corrupt = dir.path().join("corrupt.json");
        std::fs::write(&corrupt, "{ not valid json }").expect("write corrupt");
        assert!(matches!(
            read_config_from(&corrupt).unwrap_err(),
            ConfigReadError::InvalidJson(_)
        ));

        let newer = dir.path().join("newer.json");
        std::fs::write(&newer, r#"{"schema_version": 99, "future_field": true}"#)
            .expect("write newer");
        assert_eq!(
            read_config_from(&newer).unwrap_err(),
            ConfigReadError::UnsupportedVersion {
                found: 99,
                supported: CONFIG_SCHEMA_VERSION,
            }
        );
    }

    #[test]
    fn set_enabled_refuses_to_overwrite_corrupt_or_newer_config() {
        use std::process::ExitCode;

        let dir = tempfile::tempdir().expect("tempdir");
        let corrupt = dir.path().join("corrupt.json");
        let corrupt_raw = "{ broken json";
        std::fs::write(&corrupt, corrupt_raw).expect("write corrupt");
        let exit = super::super::set_enabled_at(
            &corrupt,
            true,
            fallow_config::OutputFormat::Human,
            crate::json_style::JsonStyle::Compact,
        );
        assert_eq!(exit, crate::exit_codes::exit_invalid_input());
        assert_eq!(
            std::fs::read_to_string(&corrupt).expect("read corrupt"),
            corrupt_raw
        );

        let newer = dir.path().join("newer.json");
        let newer_raw = r#"{"schema_version": 99, "enabled": true, "prompt_shown": true}"#;
        std::fs::write(&newer, newer_raw).expect("write newer");
        let exit = super::super::set_enabled_at(
            &newer,
            false,
            fallow_config::OutputFormat::Human,
            crate::json_style::JsonStyle::Compact,
        );
        assert_eq!(exit, crate::exit_codes::exit_invalid_input());
        assert_eq!(
            std::fs::read_to_string(&newer).expect("read newer"),
            newer_raw
        );
        let _ = ExitCode::SUCCESS;
    }

    #[test]
    fn set_enabled_preserves_unknown_fields_in_valid_config() {
        use std::process::ExitCode;

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("telemetry.json");
        std::fs::write(
            &path,
            r#"{"schema_version":2,"enabled":false,"prompt_shown":false,"custom_flag":true,"nested":{"k":"v"}}"#,
        )
        .expect("seed config");

        let exit = super::super::set_enabled_at(
            &path,
            true,
            fallow_config::OutputFormat::Human,
            crate::json_style::JsonStyle::Compact,
        );
        assert_eq!(exit, ExitCode::SUCCESS);

        let updated: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("read updated"))
                .expect("valid JSON");
        assert_eq!(updated["enabled"], true);
        assert_eq!(updated["custom_flag"], true);
        assert_eq!(updated["nested"]["k"], "v");
    }

    #[test]
    fn resolve_install_id_does_not_overwrite_corrupt_or_newer_config() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("telemetry.json");
        let newer_raw = r#"{"schema_version": 99, "future": 1}"#;
        std::fs::write(&path, newer_raw).expect("seed newer");

        let token =
            super::super::resolve_install_id_with(super::super::EffectiveMode::On, Some(&path));
        assert!(token.is_some());
        assert_eq!(
            std::fs::read_to_string(&path).expect("read newer"),
            newer_raw
        );
    }

    #[test]
    fn read_config_from_rejects_duplicate_json_keys() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("duplicate.json");
        std::fs::write(
            &path,
            r#"{"schema_version":2,"enabled":false,"enabled":true,"prompt_shown":false}"#,
        )
        .expect("write duplicate");
        assert!(matches!(
            read_config_from(&path),
            Err(ConfigReadError::InvalidJson(msg)) if msg.contains("duplicate field `enabled`")
        ));
    }
}
