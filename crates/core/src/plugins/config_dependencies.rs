//! Dependencies that a config names without a source import: the packages
//! that config imports credit, and the packages that a config needs installed.

use std::path::{Path, PathBuf};

use super::{PluginResult, config_parser};

/// Credit each package that a config file imports.
pub(super) fn add_import_referenced_dependencies(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
) {
    let imports = ast.imports();
    for import in &imports {
        result
            .referenced_dependencies
            .push(crate::resolve::extract_package_name(import));
    }
}

/// A package that a config needs installed, although no source file imports
/// it. A tool loads the package by name, for example a TypeScript language
/// service plugin, or the config sets a key that needs a companion package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequiredDependency {
    /// The package name, without a subpath.
    pub package_name: String,
    /// The absolute path of the config file.
    pub config_path: PathBuf,
    /// 1-based line of the value that names the need.
    pub line: u32,
    /// 0-based byte column of that value.
    pub col: u32,
    /// True when only a development tool loads the package. A `--production`
    /// run does not report a development requirement.
    pub dev_only: bool,
    /// Other packages that also provide the need. A manifest that lists one
    /// of them satisfies the requirement, and that package counts as used.
    pub provided_by: &'static [&'static str],
    /// True when the requirement counts as a use in every manifest. False
    /// when the config scope moved that credit to the manifests that the
    /// tool resolves the package from.
    pub credits_every_manifest: bool,
}

/// A dependency name that an active plugin credits from a config or a
/// package.json, with the plugin and the file. The trace reads it to name
/// the config that makes the unused-dependency check credit the name.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DependencyReference {
    /// The credited package name.
    pub name: String,
    /// The plugin that read the file.
    pub plugin: String,
    /// The absolute path of the config or the package.json. `None` when the
    /// plugin read package.json metadata without a file path.
    pub config: Option<PathBuf>,
    /// The absolute path of the one `package.json` that the credit applies
    /// to. `None` when the credit applies to every manifest.
    pub manifest: Option<PathBuf>,
}

impl RequiredDependency {
    /// Build a requirement at byte `offset` of the config `source`.
    #[must_use]
    pub(crate) fn at_offset(
        package_name: String,
        config_path: &Path,
        source: &str,
        offset: usize,
        dev_only: bool,
    ) -> Self {
        let offset = offset.min(source.len());
        let before = source.get(..offset).unwrap_or_default();
        let line = before.matches('\n').count() + 1;
        let line_start = before.rfind('\n').map_or(0, |index| index + 1);
        Self {
            package_name,
            config_path: config_path.to_path_buf(),
            line: u32::try_from(line).unwrap_or(u32::MAX),
            col: u32::try_from(offset - line_start).unwrap_or(u32::MAX),
            dev_only,
            provided_by: &[],
            credits_every_manifest: true,
        }
    }

    /// Set the other packages that also provide the need.
    #[must_use]
    pub(crate) const fn with_providers(mut self, provided_by: &'static [&'static str]) -> Self {
        self.provided_by = provided_by;
        self
    }
}
