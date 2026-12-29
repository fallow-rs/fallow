//! Mintlify documentation plugin.
//!
//! Mintlify sites are driven by a `docs.json` (or legacy `mint.json`)
//! configuration file, MDX content, and `.css` stylesheets inside the content
//! directory that the `mint` / `mintlify` CLI includes on every page without
//! imports. This plugin keeps the config file and the `{md,mdx}` and `.css`
//! files under its directory alive, and credits the Mintlify CLI dependency
//! as tooling. A `*.module.css` file is a CSS Module, not a global stylesheet,
//! so it stays under normal analysis. Mintlify also loads each `.js` file of the
//! content directory on every page. It leaves out the `.js` files of a site in
//! the package root, of a site folder with a `package.json`, and of each
//! workspace package below a site, because a package also holds other code.
//! A stylesheet or a script that `.mintignore` excludes is not loaded.
//!
//! A site is often a folder without a `package.json`. A `docs.json` below the
//! project root activates the plugin when its `$schema` is a Mintlify schema.
//! Mintlify resolves an import such as `/snippets/note.mdx` from the folder of
//! the config, so that folder gets a path alias for its own files.

use crate::plugins::config_parser::{self, ParsedConfigAst};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use fallow_graph::resolve::ScopedPathAlias;
use oxc_ast::ast::Expression;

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

    fn is_enabled_with_files(
        &self,
        deps: &[String],
        root: &Path,
        _discovered_files: &[PathBuf],
        candidate_index: Option<&super::registry::ConfigCandidateIndex>,
    ) -> bool {
        // In production mode (`candidate_index` is `None`) only a dependency
        // or a config in the root activates the plugin.
        self.is_enabled_with_deps(deps, root)
            || candidate_index.is_some_and(|index| {
                CONFIG_PATTERNS.iter().any(|name| {
                    index
                        .descendant_dirs_with(root, OsStr::new(name))
                        .any(|dir| has_mintlify_schema(root, &dir.join(name)))
                })
            })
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

    fn resolve_config(&self, ast: &ParsedConfigAst<'_, '_>, root: &Path) -> PluginResult {
        let config_path = ast.path;
        let mut result = PluginResult::default();

        let Some(docs_dir) = config_path.parent() else {
            return result;
        };
        let Ok(relative_dir) = docs_dir.strip_prefix(root) else {
            return result;
        };
        let relative_dir = relative_dir.to_string_lossy().replace('\\', "/");
        let relative_dir = relative_dir.trim_matches('/');
        if !relative_dir.is_empty() && !is_site_config(ast) {
            return result;
        }

        let docs_glob =
            |suffix: &str| fallow_config::glob_validation::literal_dir_glob(relative_dir, suffix);
        let ignored: Vec<String> = mintignore_globs(root, docs_dir)
            .iter()
            .map(|glob| docs_glob(glob))
            .collect();
        result.push_entry_pattern(docs_glob(&format!("**/*.{CONTENT_EXTENSIONS}")));
        // A CSS Module is not a global stylesheet: a component imports it and
        // reads its classes, so it stays under normal export analysis.
        result.entry_patterns.push(
            PathRule::new(docs_glob("**/*.css"))
                .with_excluded_globs([docs_glob("**/*.module.css")])
                .with_excluded_globs(ignored.clone()),
        );
        if !relative_dir.is_empty() {
            if !crate::discover::project_read::is_probed_file(&docs_dir.join("package.json")) {
                result.entry_patterns.push(
                    PathRule::new(docs_glob("**/*.js"))
                        .with_excluded_globs(ignored)
                        .with_excluded_globs(nested_package_globs(root, docs_dir)),
                );
            }
            result.scoped_path_aliases.push(ScopedPathAlias {
                scope: relative_dir.to_owned(),
                prefix: "/".to_owned(),
                replacement: relative_dir.to_owned(),
                fallback_scope: None,
            });
        }

        result
    }
}

/// Globs for each workspace package below `docs_dir`, relative to `root`.
/// A nested folder with a `package.json` that is no workspace package keeps
/// the credit, because Mintlify loads its scripts.
fn nested_package_globs(root: &Path, docs_dir: &Path) -> Vec<String> {
    let project_root = crate::discover::project_read::config_project_root(root);
    super::extends_walk::workspace_package_dirs(&project_root)
        .into_iter()
        .filter(|dir| dir != docs_dir && dir.starts_with(docs_dir))
        .filter_map(|dir| {
            let relative = dir.strip_prefix(root).ok()?;
            let dir = relative.to_string_lossy().replace('\\', "/");
            let dir = dir.trim_matches('/');
            (!dir.is_empty()).then(|| fallow_config::glob_validation::literal_dir_glob(dir, "**"))
        })
        .collect()
}

/// Whether a `$schema` value names a schema of Mintlify, such as
/// `https://mintlify.com/docs.json`.
fn is_mintlify_schema(schema: &str) -> bool {
    schema
        .split(['/', '.'])
        .any(|part| matches!(part, "mintlify" | "@mintlify"))
}

/// The globs of the files that the `.mintignore` in `docs_dir` excludes,
/// relative to that directory. The file has the syntax of `.gitignore`. A
/// negated pattern can include a file again, so only the patterns after the
/// last one are read.
fn mintignore_globs(root: &Path, docs_dir: &Path) -> Vec<String> {
    let Some(source) =
        crate::discover::project_read::read_project_file(root, &docs_dir.join(".mintignore"))
    else {
        return Vec::new();
    };
    let mut globs = Vec::new();
    for line in source.lines().map(str::trim) {
        if line.starts_with('!') {
            globs.clear();
        } else if !line.is_empty() && !line.starts_with('#') {
            let pattern = line.trim_end_matches('/');
            let prefix = if pattern.contains('/') { "" } else { "**/" };
            let pattern = format!("{prefix}{}", pattern.trim_start_matches('/'));
            if fallow_config::compile_path_glob(&pattern).is_ok() {
                if !line.ends_with('/') {
                    globs.push(pattern.clone());
                }
                globs.push(format!("{pattern}/**"));
            }
        }
    }
    globs
}

/// Whether the config file at `path` declares a Mintlify schema.
fn has_mintlify_schema(root: &Path, path: &Path) -> bool {
    crate::discover::project_read::read_project_file(root, path)
        .and_then(|source| fallow_config::jsonc::parse_to_value::<serde_json::Value>(&source).ok())
        .and_then(|config| Some(is_mintlify_schema(config.get("$schema")?.as_str()?)))
        .unwrap_or(false)
}

/// Whether a config below the project root is a Mintlify site. Other tools
/// also use the names `docs.json` and `mint.json`. Mintlify needs the
/// `navigation` object or list, so a site without a `$schema` has it.
fn is_site_config(ast: &ParsedConfigAst<'_, '_>) -> bool {
    if let Some(schema) = ast.string(&["$schema"]) {
        return is_mintlify_schema(&schema);
    }
    let mut has_navigation = false;
    ast.visit_config_objects(|config, _| {
        has_navigation |= matches!(
            config_parser::property_expr(config, "navigation"),
            Some(Expression::ObjectExpression(_) | Expression::ArrayExpression(_))
        );
    });
    has_navigation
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
    fn activates_from_docs_or_mint_config_file() {
        let _scope = crate::discover::project_read::ListingScope::open();
        let plugin = MintlifyPlugin;
        let tmp = tempfile::tempdir().expect("temp dir");

        assert!(!plugin.is_enabled_with_deps(&[], tmp.path()));

        let docs_dir = tempfile::tempdir().expect("docs dir");
        std::fs::write(docs_dir.path().join("docs.json"), "{}\n").expect("docs config");
        assert!(plugin.is_enabled_with_deps(&[], docs_dir.path()));

        let mint_dir = tempfile::tempdir().expect("mint dir");
        std::fs::write(mint_dir.path().join("mint.json"), "{}\n").expect("mint config");
        assert!(plugin.is_enabled_with_deps(&[], mint_dir.path()));
    }

    /// Issue #7216: a site folder without a `package.json`.
    #[test]
    fn activates_from_a_nested_config_with_a_mintlify_schema() {
        let _scope = crate::discover::project_read::ListingScope::open();
        let tmp = tempfile::tempdir().expect("temp dir");
        let config = tmp.path().join("docs/docs.json");
        std::fs::create_dir_all(tmp.path().join("docs")).expect("docs dir");
        let index = super::super::registry::ConfigCandidateIndex::build([config.as_path()]);
        for (schema, expected) in [
            ("https://mintlify.com/docs.json", true),
            ("https://example.com/not-mintlify.json", false),
        ] {
            std::fs::write(&config, format!(r#"{{ "$schema": "{schema}" }}"#)).expect("config");
            assert_eq!(
                MintlifyPlugin.is_enabled_with_files(&[], tmp.path(), &[], Some(&index)),
                expected,
                "{schema}"
            );
        }
    }

    #[test]
    fn resolve_config_scopes_content_to_nested_docs_root() {
        let plugin = MintlifyPlugin;
        let root = Path::new("/repo");
        let config_path = root.join("apps/docs/docs.json");

        let result = plugin.resolve_fixture(&config_path, r#"{ "navigation": {} }"#, root);

        assert_eq!(
            result.scoped_path_aliases,
            [ScopedPathAlias {
                scope: "apps/docs".to_string(),
                prefix: "/".to_string(),
                replacement: "apps/docs".to_string(),
                fallback_scope: None,
            }]
        );
        for unrelated in [
            r#"{ "theme": "dark" }"#,
            r#"{ "navigation": false }"#,
            r#"{ "$schema": "https://example.com/docs.json", "navigation": {} }"#,
        ] {
            let result = plugin.resolve_fixture(&config_path, unrelated, root);
            assert!(result.is_empty(), "{unrelated}");
        }
        assert_eq!(
            entry_patterns(&result),
            vec![
                "apps/docs/**/*.{md,mdx}".to_string(),
                "apps/docs/**/*.css".to_string(),
                "apps/docs/**/*.js".to_string()
            ],
            "content patterns should be scoped to the docs.json directory"
        );
        assert_eq!(
            result.entry_patterns[1].exclude_globs,
            vec!["apps/docs/**/*.module.css".to_string()],
            "a CSS Module in the docs root must stay under normal analysis"
        );
    }

    /// Mintlify loads no stylesheet and no script that `.mintignore` excludes.
    #[test]
    fn mintignore_excludes_stylesheets_and_scripts() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        std::fs::create_dir(root.join("docs")).expect("docs dir");
        std::fs::write(
            root.join("docs/.mintignore"),
            "old/\n!old/keep/\n# Drafts\ndrafts/\n/lint/rules.js\n*.draft.js\n",
        )
        .expect("mintignore");
        let config = r#"{ "navigation": [] }"#;
        let result = MintlifyPlugin.resolve_fixture(&root.join("docs/docs.json"), config, root);
        let scripts = result.entry_patterns.last().expect("script pattern");
        assert_eq!(scripts.pattern, "docs/**/*.js");
        let excluded = |file: &str| {
            scripts.exclude_globs.iter().any(|glob| {
                let glob = fallow_config::compile_path_glob(glob).expect("valid glob");
                glob.compile_matcher().is_match(file)
            })
        };
        for (file, expected) in [
            ("docs/custom.js", false),
            ("docs/old/keep/a.js", false),
            ("docs/drafts/a.js", true),
            ("docs/guides/drafts/a.js", true),
            ("docs/lint/rules.js", true),
            ("docs/guides/lint/rules.js", false),
            ("docs/guides/a.draft.js", true),
        ] {
            assert_eq!(excluded(file), expected, "{file}");
        }
    }

    #[test]
    fn resolve_config_handles_root_level_config() {
        let plugin = MintlifyPlugin;
        let root = Path::new("/repo");
        let config_path = root.join("mint.json");

        let result = plugin.resolve_fixture(&config_path, "{}", root);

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
    fn resolve_config_ignores_config_outside_root() {
        let plugin = MintlifyPlugin;
        let result = plugin.resolve_fixture(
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
        let result = plugin.resolve_fixture(&root.join("docs.json"), "{ not valid json", root);

        assert_eq!(
            entry_patterns(&result),
            vec!["**/*.{md,mdx}".to_string(), "**/*.css".to_string()]
        );
    }

    #[test]
    fn resolve_config_escapes_the_docs_directory() {
        let root = Path::new("/repo");
        let config_path = root.join("docs[v2]/docs.json");

        let config = r#"{ "$schema": "https://mintlify.com/docs.json" }"#;
        let result = MintlifyPlugin.resolve_fixture(&config_path, config, root);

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
