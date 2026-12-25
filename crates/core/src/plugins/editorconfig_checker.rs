//! `editorconfig-checker` plugin.
//!
//! `editorconfig-checker` checks project files against `.editorconfig` rules
//! and reads its own settings from `.editorconfig-checker.json` or the legacy
//! `.ecrc` file.

use super::Plugin;

const ENABLERS: &[&str] = &["editorconfig-checker"];

/// Standard (`.editorconfig-checker.json`) and legacy (`.ecrc`) config files.
const CONFIG_PATTERNS: &[&str] = &[".editorconfig-checker.json", ".ecrc"];

const TOOLING_DEPENDENCIES: &[&str] = &["editorconfig-checker"];

pub struct EditorconfigCheckerPlugin;

impl Plugin for EditorconfigCheckerPlugin {
    fn name(&self) -> &'static str {
        "editorconfig-checker"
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

    /// Monorepo setups often place the config file at the project root while a
    /// workspace package declares `editorconfig-checker`.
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
    fn activates_on_editorconfig_checker_dependency() {
        let plugin = EditorconfigCheckerPlugin;
        assert!(plugin.is_enabled_with_deps(
            &["editorconfig-checker".to_string()],
            Path::new("/project"),
        ));
        assert!(!plugin.is_enabled_with_deps(&["editorconfig".to_string()], Path::new("/project")));
    }

    #[test]
    fn config_patterns_cover_standard_and_legacy_files_only() {
        assert!(matches_config(".editorconfig-checker.json"));
        assert!(matches_config(".ecrc"));
        assert!(!matches_config(".editorconfig"));
    }

    #[test]
    fn tooling_dependencies_include_enabler() {
        let plugin = EditorconfigCheckerPlugin;
        assert_eq!(plugin.tooling_dependencies(), &["editorconfig-checker"]);
    }
}
