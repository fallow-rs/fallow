//! Read a regression file once and keep host-specific recovery text outside the engine.

use super::counts::{REGRESSION_SCHEMA_VERSION, RegressionBaseline};
use std::path::Path;

/// A failed read or an unsupported regression file.
#[derive(Debug)]
pub enum LoadError {
    /// The file could not be read.
    Read(fallow_io::read_guard::ReadRefusal),
    /// The file would silently lose counts under a removed key.
    RemovedKey(&'static str),
    /// A legacy file has no version field.
    MissingVersion,
    /// Position of the invalid JSON, without any file contents.
    Parse(String),
    /// The file uses a different schema version.
    Version(u32, String),
}

/// Load a regression baseline, relative to the caller's working directory.
/// Pass an absolute path for files relative to the project root.
pub fn load(root: Option<&Path>, path: &Path) -> Result<RegressionBaseline, LoadError> {
    let content = match root {
        Some(root) => crate::saved_file::read_saved_file(root, path),
        None => crate::saved_file::read_saved_file_in_cwd(path),
    }
    .map_err(LoadError::Read)?;
    if let Some(hint) = removed_regression_key(&content) {
        return Err(LoadError::RemovedKey(hint));
    }
    let baseline: RegressionBaseline = serde_json::from_str(&content).map_err(|error| {
        if error.to_string().contains("missing field `schema_version`") {
            LoadError::MissingVersion
        } else {
            LoadError::Parse(crate::saved_file::json_error_position(&error))
        }
    })?;
    if baseline.schema_version != REGRESSION_SCHEMA_VERSION {
        return Err(LoadError::Version(
            baseline.schema_version,
            baseline.fallow_version,
        ));
    }
    Ok(baseline)
}

/// Unknown counts are forward compatible. A removed section would lose its counts.
pub fn removed_regression_key(content: &str) -> Option<&'static str> {
    let file: serde_json::Value = serde_json::from_str(content).ok()?;
    if file["schema_version"] != REGRESSION_SCHEMA_VERSION {
        return None;
    }
    if file["dead_code"].get("total_issues").is_some() {
        return Some("The regression baseline uses `total_issues`. Use `total_findings`.");
    }
    file.get("dupes")
        .is_some()
        .then_some("The regression baseline uses `dupes`. Use `duplication`.")
}
