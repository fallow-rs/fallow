//! Unused `package.json#imports` keys and missing `package.json` `imports`/`exports` targets.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::serde_path;

/// A `#...` subpath mapping in `package.json#imports` that no file in the
/// package imports.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UnusedPackageImport {
    /// Path to the `package.json` declaring the `#imports` key.
    #[serde(serialize_with = "serde_path::serialize")]
    pub path: PathBuf,
    /// Package name from `package.json` (or directory name when unnamed).
    pub package_name: String,
    /// Unused `#...` key in `package.json#imports` (for example `"#legacy"` or `"#internal/*"`).
    pub specifier: String,
    /// First target path string from the entry in `package.json#imports`.
    pub target: String,
    /// 1-based line number of the key in `package.json`, defaulting to 1.
    pub line: u32,
}

impl UnusedPackageImport {
    /// The message of the finding, for example `package.json #imports key
    /// '#legacy' in my-app is unused`.
    #[must_use]
    pub fn message(&self) -> String {
        format!(
            "package.json #imports key '{}' in {} is unused",
            self.specifier, self.package_name
        )
    }
}

/// A local target file referenced by `package.json#imports` or
/// `package.json#exports` that does not exist on disk and maps to no source file.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MissingPackageTarget {
    /// Path to the `package.json` referencing the missing target.
    #[serde(serialize_with = "serde_path::serialize")]
    pub path: PathBuf,
    /// Package name from `package.json` (or directory name when unnamed).
    pub package_name: String,
    /// Manifest field that declares the target (`"imports"` or `"exports"`).
    pub field: String,
    /// Entry key in `imports` or `exports` (for example `"#utils"`, `"."`, or `"./legacy"`).
    pub specifier: String,
    /// Target path string that does not exist on disk (for example `"./src/missing.ts"`).
    pub target: String,
    /// 1-based line number of the key in `package.json`, defaulting to 1.
    pub line: u32,
}

impl MissingPackageTarget {
    /// The message of the finding, for example `package.json exports target
    /// './src/missing.ts' for './legacy' in my-pkg does not exist`.
    #[must_use]
    pub fn message(&self) -> String {
        format!(
            "package.json {} target '{}' for '{}' in {} does not exist",
            self.field, self.target, self.specifier, self.package_name
        )
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn unused_package_import_message_names_specifier_and_package() {
        let import = UnusedPackageImport {
            path: PathBuf::from("package.json"),
            package_name: "my-app".to_string(),
            specifier: "#legacy".to_string(),
            target: "./src/legacy.ts".to_string(),
            line: 6,
        };
        assert_eq!(
            import.message(),
            "package.json #imports key '#legacy' in my-app is unused"
        );
    }

    #[test]
    fn missing_package_target_message_names_field_target_specifier_and_package() {
        let missing = MissingPackageTarget {
            path: PathBuf::from("packages/shared/package.json"),
            package_name: "@mono/shared".to_string(),
            field: "exports".to_string(),
            specifier: "./legacy".to_string(),
            target: "./src/missing.ts".to_string(),
            line: 9,
        };
        assert_eq!(
            missing.message(),
            "package.json exports target './src/missing.ts' for './legacy' in @mono/shared does not exist"
        );
    }
}
