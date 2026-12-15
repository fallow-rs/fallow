//! Changesets versioning plugin.
//!
//! Detects Changesets projects, marks `.changeset/config.json` as always used,
//! and resolves `changelog` and `commit` module specifiers from it.

use std::borrow::Cow;
use std::path::Path;

use super::config_parser;
use super::module_request::has_source_extension;
use super::{PathRule, Plugin, PluginResult, REQUEST_EXTENSIONS, UsedExportRule};

const ENABLERS: &[&str] = &["@changesets/cli"];

const CONFIG_PATTERNS: &[&str] = &[".changeset/config.json"];

const ALWAYS_USED: &[&str] = &[".changeset/config.json"];

const TOOLING_DEPENDENCIES: &[&str] = &[
    "@changesets/cli",
    "@changesets/changelog-github",
    "@changesets/changelog-git",
];

const CHANGELOG_EXPORTS: &[&str] = &["default", "getReleaseLine", "getDependencyReleaseLine"];
const COMMIT_EXPORTS: &[&str] = &["default", "getAddMessage", "getVersionMessage"];

define_plugin! {
    struct ChangesetsPlugin => "changesets",
    enablers: ENABLERS,
    config_patterns: CONFIG_PATTERNS,
    always_used: ALWAYS_USED,
    tooling_dependencies: TOOLING_DEPENDENCIES,
    resolve_config(config_path, source, root) {
        resolve_changeset_config(config_path, source, root, root)
    },
    resolve_config_in_project(config_path, source, root, project_root) {
        resolve_changeset_config(config_path, source, root, project_root)
    },
}

fn resolve_changeset_config(
    config_path: &Path,
    source: &str,
    root: &Path,
    project_root: &Path,
) -> PluginResult {
    let mut result = PluginResult::default();
    let Ok(json) = serde_json::from_str::<serde_json::Value>(source.trim_start_matches('\u{FEFF}'))
    else {
        return result;
    };
    let Some(obj) = json.as_object() else {
        return result;
    };

    let abs_config_path = if config_path.has_root() {
        Cow::Borrowed(config_path)
    } else {
        Cow::Owned(root.join(config_path))
    };

    for (key, exports) in [("changelog", CHANGELOG_EXPORTS), ("commit", COMMIT_EXPORTS)] {
        let Some(specifier) = obj.get(key).and_then(extract_module_specifier) else {
            continue;
        };
        credit_module_specifier(
            &mut result,
            specifier,
            &abs_config_path,
            root,
            project_root,
            exports,
        );
    }

    result
}

fn extract_module_specifier(value: &serde_json::Value) -> Option<&str> {
    match value {
        serde_json::Value::String(s) => Some(s.as_str()),
        serde_json::Value::Array(items) => items.first().and_then(serde_json::Value::as_str),
        _ => None,
    }
}

fn is_local_specifier(specifier: &str) -> bool {
    specifier == "."
        || specifier == ".."
        || specifier.starts_with("./")
        || specifier.starts_with("../")
        || specifier.starts_with(".\\")
        || specifier.starts_with("..\\")
        || specifier.starts_with('/')
        || Path::new(specifier).is_absolute()
}

enum LocalPathTarget {
    /// A path strictly inside the target root, normalized to forward slashes.
    Relative(String),
    /// The target root itself (for example `".."` from `.changeset/config.json`),
    /// which Node resolves to `index.<ext>` in that directory.
    RootIndex,
}

fn resolve_local_path_in_root(
    specifier: &str,
    config_path: &Path,
    target_root: &Path,
) -> Option<LocalPathTarget> {
    if let Some(normalized) =
        config_parser::normalize_filesystem_config_path(specifier, config_path, target_root)
    {
        return Some(LocalPathTarget::Relative(normalized));
    }
    let normalized_spec = specifier.replace('\\', "/");
    let raw_path = Path::new(&normalized_spec);
    let candidate = if raw_path.is_absolute() || normalized_spec.starts_with('/') {
        config_parser::lexical_normalize(raw_path)
    } else {
        let base = config_path.parent().unwrap_or(target_root);
        config_parser::lexical_normalize(&base.join(raw_path))
    };
    let normalized_root = config_parser::lexical_normalize(target_root);
    (candidate == normalized_root).then_some(LocalPathTarget::RootIndex)
}

fn credit_module_specifier(
    result: &mut PluginResult,
    raw: &str,
    config_path: &Path,
    root: &Path,
    project_root: &Path,
    exports: &[&str],
) {
    let specifier = raw.trim();
    if specifier.is_empty() {
        return;
    }

    if is_local_specifier(specifier) {
        if let Some(target) = resolve_local_path_in_root(specifier, config_path, root) {
            push_local_module_patterns(result, &target, false, exports);
        } else if root != project_root
            && let Some(target) = resolve_local_path_in_root(specifier, config_path, project_root)
        {
            match target {
                LocalPathTarget::Relative(project_rel) => {
                    if let Some(parent_rel) =
                        config_parser::parent_relative_path(&project_root.join(project_rel), root)
                    {
                        push_local_module_patterns(
                            result,
                            &LocalPathTarget::Relative(parent_rel),
                            true,
                            exports,
                        );
                    }
                }
                LocalPathTarget::RootIndex => {
                    if let Some(parent_index) =
                        config_parser::parent_relative_path(&project_root.join("index"), root)
                    {
                        let pattern =
                            format!("{}.{REQUEST_EXTENSIONS}", globset::escape(&parent_index));
                        result.push_parent_relative_entry_pattern(pattern.clone());
                        result.push_parent_relative_entry_export_credit(
                            pattern,
                            exports.iter().copied(),
                        );
                    }
                }
            }
        }
        return;
    }

    if let Some(package) = config_parser::config_string_package_name(specifier) {
        result.referenced_dependencies.push(package);
    }
}

fn push_local_module_patterns(
    result: &mut PluginResult,
    target: &LocalPathTarget,
    parent_relative: bool,
    exports: &[&str],
) {
    let mut push = |pattern: String| {
        if parent_relative {
            result.push_parent_relative_entry_pattern(pattern.clone());
            result.push_parent_relative_entry_export_credit(pattern, exports.iter().copied());
        } else {
            let mut rule = PathRule::new(pattern);
            rule.package_relative = true;
            result.entry_patterns.push(rule.clone());
            result.entry_export_credits.push(UsedExportRule {
                path: rule,
                exports: exports.iter().map(|name| (*name).to_owned()).collect(),
            });
        }
    };

    match target {
        LocalPathTarget::RootIndex => {
            push(format!("index.{REQUEST_EXTENSIONS}"));
        }
        LocalPathTarget::Relative(normalized) => {
            if has_source_extension(normalized) {
                push(globset::escape(normalized));
                return;
            }

            let base = globset::escape(normalized.trim_end_matches('/'));
            push(base.clone());
            push(format!("{base}.{REQUEST_EXTENSIONS}"));
            push(format!("{base}/index.{REQUEST_EXTENSIONS}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::plugins::entry_rules_match;

    fn resolve(source: &str) -> crate::plugins::PluginResult {
        ChangesetsPlugin.resolve_config(
            Path::new("/project/.changeset/config.json"),
            source,
            Path::new("/project"),
        )
    }

    #[test]
    fn resolves_relative_changelog_string_from_changeset_dir() {
        let result = resolve(
            r#"{
                "changelog": "../scripts/changeset-changelog.cjs",
                "commit": false
            }"#,
        );
        assert!(
            entry_rules_match(&result, "scripts/changeset-changelog.cjs"),
            "expected scripts/changeset-changelog.cjs to match, got {:?}",
            result.entry_patterns
        );
        assert!(
            !entry_rules_match(&result, ".changeset/scripts/changeset-changelog.cjs"),
            "path must resolve from .changeset/, not project root"
        );
        assert!(result.referenced_dependencies.is_empty());
    }

    #[test]
    fn resolves_relative_changelog_tuple_and_extensionless_path() {
        let result = resolve(
            r#"{
                "changelog": ["./changelog.mjs", { "repo": "org/repo" }],
                "commit": ["../scripts/changeset-commit", { "skipCI": "version" }]
            }"#,
        );
        assert!(
            entry_rules_match(&result, ".changeset/changelog.mjs"),
            "expected .changeset/changelog.mjs to match, got {:?}",
            result.entry_patterns
        );
        assert!(
            entry_rules_match(&result, "scripts/changeset-commit.cjs"),
            "expected extensionless commit path to match .cjs, got {:?}",
            result.entry_patterns
        );
        assert!(
            entry_rules_match(&result, "scripts/changeset-commit/index.js"),
            "expected extensionless commit path to match directory index, got {:?}",
            result.entry_patterns
        );
        assert!(result.referenced_dependencies.is_empty());
    }

    #[test]
    fn credits_package_specifiers_as_dependencies_not_entries() {
        let result = resolve(
            r#"{
                "changelog": ["@changesets/changelog-github", { "repo": "org/repo" }],
                "commit": "custom-changeset-commit/subpath"
            }"#,
        );
        assert!(
            result.entry_patterns.is_empty(),
            "package names must not become entry patterns, got {:?}",
            result.entry_patterns
        );
        assert_eq!(
            result.referenced_dependencies,
            vec![
                "@changesets/changelog-github".to_string(),
                "custom-changeset-commit".to_string()
            ]
        );
    }

    #[test]
    fn ignores_boolean_fields_and_paths_escaping_project_root() {
        let disabled = resolve(r#"{ "changelog": false, "commit": true }"#);
        assert!(disabled.entry_patterns.is_empty());
        assert!(disabled.referenced_dependencies.is_empty());

        let escaped = resolve(
            r#"{
                "changelog": "../../outside.cjs",
                "commit": "/etc/passwd"
            }"#,
        );
        assert!(escaped.entry_patterns.is_empty());
        assert!(escaped.referenced_dependencies.is_empty());
    }

    #[test]
    fn escapes_glob_metacharacters_in_local_paths() {
        let result = resolve(
            r#"{
                "changelog": "../scripts/[release]/changelog.cjs",
                "commit": "./[hooks]/commit"
            }"#,
        );
        assert!(entry_rules_match(
            &result,
            "scripts/[release]/changelog.cjs"
        ));
        assert!(!entry_rules_match(&result, "scripts/r/changelog.cjs"));
        assert!(entry_rules_match(&result, ".changeset/[hooks]/commit.js"));
        assert!(!entry_rules_match(&result, ".changeset/h/commit.js"));
    }

    #[test]
    fn resolves_parent_root_specifier_to_index_and_marks_package_relative() {
        let result = ChangesetsPlugin.resolve_config(
            Path::new("/project/tools/.changeset/config.json"),
            r#"{
                "changelog": "..",
                "commit": "../tools.cjs"
            }"#,
            Path::new("/project/tools"),
        );
        assert!(
            entry_rules_match(&result, "index.cjs"),
            "expected `..` to match root index, got {:?}",
            result.entry_patterns
        );
        assert!(
            result.entry_export_credits.iter().any(|credit| credit
                .path
                .pattern
                .starts_with("index.")
                && credit.exports.iter().any(|e| e == "getReleaseLine")),
            "expected `..` to credit changelog hook exports on root index"
        );
        let commit_rule = result
            .entry_patterns
            .iter()
            .find(|rule| rule.pattern == "tools.cjs")
            .expect("commit rule");
        assert!(commit_rule.package_relative);
        assert_eq!(commit_rule.prefixed("tools").pattern, "tools/tools.cjs");
    }
}
