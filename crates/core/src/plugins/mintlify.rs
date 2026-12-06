//! Mintlify documentation plugin.
//!
//! Mintlify sites are driven by a `docs.json` (or legacy `mint.json`)
//! configuration file, MDX content, and `.css` stylesheets inside the content
//! directory that the `mint` / `mintlify` CLI includes on every page without
//! imports. This plugin keeps the config file and the `{md,mdx}` and `.css`
//! files under its directory alive, and credits the Mintlify CLI dependency
//! as tooling. A `*.module.css` file is a CSS Module, not a global stylesheet,
//! so it stays under normal analysis.

use std::path::Path;

use super::{PathRule, Plugin, PluginResult};

const ENABLERS: &[&str] = &["mint", "mintlify"];
const CONFIG_PATTERNS: &[&str] = &["docs.json", "mint.json"];
const ALWAYS_USED: &[&str] = &["docs.json", "mint.json"];
const TOOLING_DEPENDENCIES: &[&str] = &["mint", "mintlify"];
const CONTENT_EXTENSIONS: &str = "{md,mdx}";

/// Built-in plugin for Mintlify documentation sites.
pub struct MintlifyPlugin;

impl Plugin for MintlifyPlugin {
    fn name(&self) -> &'static str {
        "mintlify"
    }

    fn enablers(&self) -> &'static [&'static str] {
        ENABLERS
    }

    fn is_enabled_with_deps(&self, deps: &[String], root: &Path) -> bool {
        deps.iter()
            .any(|dep| ENABLERS.iter().any(|enabler| dep == enabler))
            || crate::discover::project_read::is_probed_file(&root.join("docs.json"))
            || crate::discover::project_read::is_probed_file(&root.join("mint.json"))
    }

    fn config_patterns(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn always_used(&self) -> &'static [&'static str] {
        ALWAYS_USED
    }

    fn tooling_dependencies(&self) -> &'static [&'static str] {
        TOOLING_DEPENDENCIES
    }

    fn resolve_config(&self, config_path: &Path, _source: &str, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();

        let Some(docs_dir) = config_path.parent() else {
            return result;
        };
        let Ok(relative_dir) = docs_dir.strip_prefix(root) else {
            return result;
        };
        let relative_dir = relative_dir.to_string_lossy().replace('\\', "/");
        let relative_dir = relative_dir.trim_matches('/');

        let docs_glob =
            |suffix: &str| fallow_config::glob_validation::literal_dir_glob(relative_dir, suffix);
        result.push_entry_pattern(docs_glob(&format!("**/*.{CONTENT_EXTENSIONS}")));
        // A CSS Module is not a global stylesheet: a component imports it and
        // reads its classes, so it stays under normal export analysis.
        result.entry_patterns.push(
            PathRule::new(docs_glob("**/*.css"))
                .with_excluded_globs([docs_glob("**/*.module.css")]),
        );

        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry_patterns(result: &PluginResult) -> Vec<String> {
        result
            .entry_patterns
            .iter()
            .map(|rule| rule.pattern.clone())
            .collect()
    }

    #[test]
    fn activates_from_cli_dependency() {
        let plugin = MintlifyPlugin;
        let tmp = tempfile::tempdir().expect("temp dir");

        assert!(plugin.is_enabled_with_deps(&["mint".to_string()], tmp.path()));
        assert!(plugin.is_enabled_with_deps(&["mintlify".to_string()], tmp.path()));
        assert!(!plugin.is_enabled_with_deps(&["next".to_string()], tmp.path()));
    }

    #[test]
    fn activates_from_docs_or_mint_config_file() {
        let plugin = MintlifyPlugin;
        let tmp = tempfile::tempdir().expect("temp dir");

        assert!(!plugin.is_enabled_with_deps(&[], tmp.path()));

        std::fs::write(tmp.path().join("docs.json"), "{}\n").expect("docs config");
        assert!(plugin.is_enabled_with_deps(&[], tmp.path()));

        std::fs::remove_file(tmp.path().join("docs.json")).expect("remove docs config");
        std::fs::write(tmp.path().join("mint.json"), "{}\n").expect("mint config");
        assert!(plugin.is_enabled_with_deps(&[], tmp.path()));
    }

    #[test]
    fn exposes_static_mintlify_conventions() {
        let plugin = MintlifyPlugin;

        assert!(plugin.always_used().contains(&"docs.json"));
        assert!(plugin.always_used().contains(&"mint.json"));
        assert!(plugin.tooling_dependencies().contains(&"mint"));
        assert!(plugin.tooling_dependencies().contains(&"mintlify"));
    }

    #[test]
    fn resolve_config_scopes_content_to_nested_docs_root() {
        let plugin = MintlifyPlugin;
        let root = Path::new("/repo");
        let config_path = root.join("apps/docs/docs.json");

        let result = plugin.resolve_config(&config_path, "{}", root);

        assert_eq!(
            entry_patterns(&result),
            vec![
                "apps/docs/**/*.{md,mdx}".to_string(),
                "apps/docs/**/*.css".to_string()
            ],
            "content patterns should be scoped to the docs.json directory"
        );
        assert_eq!(
            result.entry_patterns[1].exclude_globs,
            vec!["apps/docs/**/*.module.css".to_string()],
            "a CSS Module in the docs root must stay under normal analysis"
        );
    }

    #[test]
    fn resolve_config_handles_root_level_config() {
        let plugin = MintlifyPlugin;
        let root = Path::new("/repo");
        let config_path = root.join("mint.json");

        let result = plugin.resolve_config(&config_path, "{}", root);

        assert_eq!(
            entry_patterns(&result),
            vec!["**/*.{md,mdx}".to_string(), "**/*.css".to_string()]
        );
        assert_eq!(
            result.entry_patterns[1].exclude_globs,
            vec!["**/*.module.css".to_string()]
        );
    }

    #[test]
    fn resolve_config_does_not_emit_project_wide_pattern_for_nested_docs() {
        let plugin = MintlifyPlugin;
        let root = Path::new("/repo");
        let config_path = root.join("apps/docs/docs.json");

        let result = plugin.resolve_config(&config_path, "{}", root);

        let patterns = entry_patterns(&result);
        assert!(
            !patterns.contains(&"**/*.{md,mdx}".to_string())
                && !patterns.contains(&"**/*.css".to_string()),
            "a nested docs root must not credit MDX or CSS across the whole project"
        );
    }

    #[test]
    fn resolve_config_ignores_config_outside_root() {
        let plugin = MintlifyPlugin;
        let result = plugin.resolve_config(
            Path::new("/elsewhere/docs/docs.json"),
            "{}",
            Path::new("/repo"),
        );

        assert!(result.is_empty());
    }

    #[test]
    fn resolve_config_does_not_inspect_source_so_malformed_json_is_safe() {
        let plugin = MintlifyPlugin;
        let root = Path::new("/repo");
        let result = plugin.resolve_config(&root.join("docs.json"), "{ not valid json", root);

        assert_eq!(
            entry_patterns(&result),
            vec!["**/*.{md,mdx}".to_string(), "**/*.css".to_string()]
        );
    }

    #[test]
    fn resolve_config_escapes_the_docs_directory() {
        let root = Path::new("/repo");
        let config_path = root.join("docs[v2]/docs.json");

        let result = MintlifyPlugin.resolve_config(&config_path, "{}", root);

        let patterns = entry_patterns(&result);
        let matcher = |glob: &str| {
            fallow_config::compile_path_glob(glob)
                .unwrap()
                .compile_matcher()
        };
        let content = matcher(&patterns[0]);
        assert!(content.is_match("docs[v2]/intro.mdx"));
        assert!(!content.is_match("docsv/intro.mdx"));
        let styles = matcher(&patterns[1]);
        assert!(styles.is_match("docs[v2]/custom.css"));
        assert!(!styles.is_match("docsv/custom.css"));
        let css_modules = matcher(&result.entry_patterns[1].exclude_globs[0]);
        assert!(css_modules.is_match("docs[v2]/card.module.css"));
        assert!(!css_modules.is_match("docs[v2]/custom.css"));
    }
}
