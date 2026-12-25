//! Tombi plugin.
//!
//! Tombi formats and lints TOML files and reads project settings from
//! `.tombi.toml`, `tombi.toml`, or `.config/tombi.toml`.

use super::Plugin;

const ENABLERS: &[&str] = &["tombi", "@tombi-toml/cli", "@tombi-toml/tombi"];

/// Documented project-level Tombi configuration files.
///
/// `pyproject.toml` is omitted because unrelated Python projects contain it
/// without a `[tool.tombi]` section.
const CONFIG_PATTERNS: &[&str] = &[".tombi.toml", "tombi.toml", ".config/tombi.toml"];

const TOOLING_DEPENDENCIES: &[&str] = &["tombi", "@tombi-toml/cli", "@tombi-toml/tombi"];

pub struct TombiPlugin;

impl Plugin for TombiPlugin {
    fn name(&self) -> &'static str {
        "tombi"
    }

    fn enablers(&self) -> &'static [&'static str] {
        ENABLERS
    }

    fn config_patterns(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn always_used(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    /// Tombi searches upward from the working directory to the filesystem root,
    /// so a workspace package can use a config file at the project root.
    fn project_root_always_used(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn tooling_dependencies(&self) -> &'static [&'static str] {
        TOOLING_DEPENDENCIES
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn matches_config(path: &str) -> bool {
        CONFIG_PATTERNS.iter().any(|pattern| {
            globset::Glob::new(pattern)
                .expect("valid glob")
                .compile_matcher()
                .is_match(path)
        })
    }

    #[test]
    fn activates_on_tombi_packages() {
        let plugin = TombiPlugin;
        for dep in ["tombi", "@tombi-toml/cli", "@tombi-toml/tombi"] {
            assert!(
                plugin.is_enabled_with_deps(&[dep.to_string()], Path::new("/project")),
                "{dep} should activate the Tombi plugin"
            );
        }
        assert!(!plugin.is_enabled_with_deps(&["@taplo/cli".to_string()], Path::new("/project")));
    }

    #[test]
    fn config_patterns_cover_project_level_tombi_files_only() {
        assert!(matches_config(".tombi.toml"));
        assert!(matches_config("tombi.toml"));
        assert!(matches_config(".config/tombi.toml"));
        assert!(!matches_config("pyproject.toml"));
        assert!(!matches_config("Cargo.toml"));
    }

    #[test]
    fn tooling_dependencies_include_all_enablers() {
        let plugin = TombiPlugin;
        assert_eq!(
            plugin.tooling_dependencies(),
            &["tombi", "@tombi-toml/cli", "@tombi-toml/tombi"]
        );
    }
}
