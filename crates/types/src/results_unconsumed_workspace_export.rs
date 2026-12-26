//! Concrete `package.json#exports` subpaths of private workspaces that no other workspace imports.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::serde_path;

/// A concrete `package.json#exports` subpath declared by a private workspace
/// package that no file outside that workspace imports.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UnconsumedWorkspaceExport {
    /// Path to the workspace `package.json` declaring the subpath export.
    #[serde(serialize_with = "serde_path::serialize")]
    pub path: PathBuf,
    /// Package name from the workspace `package.json`.
    pub package_name: String,
    /// Concrete subpath key in `package.json#exports` (for example `"."` or `"./legacy"`).
    pub subpath: String,
    /// First target path string from the subpath entry in `package.json#exports`.
    pub target: String,
    /// 1-based line number of the subpath key in `package.json`, defaulting to 1.
    pub line: u32,
}

impl UnconsumedWorkspaceExport {
    /// The message of the finding, for example `workspace export './legacy' in
    /// @mono/shared is not consumed by any other workspace`.
    #[must_use]
    pub fn message(&self) -> String {
        format!(
            "workspace export '{}' in {} is not consumed by any other workspace",
            self.subpath, self.package_name
        )
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn message_names_subpath_and_package() {
        let export = UnconsumedWorkspaceExport {
            path: PathBuf::from("packages/shared/package.json"),
            package_name: "@mono/shared".to_string(),
            subpath: "./legacy".to_string(),
            target: "./src/legacy.ts".to_string(),
            line: 8,
        };
        assert_eq!(
            export.message(),
            "workspace export './legacy' in @mono/shared is not consumed by any other workspace"
        );
    }
}
