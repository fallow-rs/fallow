//! Select the targets of a package.json `exports` or `imports` map entry for
//! the active conditions.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::super::path_info::{extract_package_name, is_bare_specifier};
use super::super::types::{PackageManifestInfo, ResolveContext, ResolveResult};
use super::{
    exports_target_asset, find_package_manifest, package_map_target_path,
    resolve_package_map_targets,
};
use crate::read_trace::TracedPath;
use crate::resolve::style_context::{StyleLookup, stylesheet_exports};

/// Outcome of attempting workspace resolution through a matching package
/// manifest's `exports` map or source layout.
pub(super) enum ManifestWorkspaceResolution {
    /// A target was resolved.
    Resolved(ResolveResult),
    /// An `exports` map exists but the subpath is unmatched or null-blocked.
    Blocked,
    /// No manifest matched, or it had no usable resolution; keep trying.
    Continue,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::resolve) enum PackageMapTarget {
    NoMatch,
    Blocked,
    Targets(Vec<String>),
}

pub(in crate::resolve) fn package_map_target(
    map: &Value,
    specifier_key: &str,
    condition_names: &[String],
) -> PackageMapTarget {
    package_map_target_for_lookup(map, specifier_key, condition_names, StyleLookup::Script)
}

fn package_map_target_for_lookup(
    map: &Value,
    specifier_key: &str,
    condition_names: &[String],
    lookup: StyleLookup,
) -> PackageMapTarget {
    let targets = |value: &Value, capture: Option<&str>| {
        let mut entry = Cow::Borrowed(value);
        if lookup == StyleLookup::Css && (value.is_object() || value.is_array()) {
            stylesheet_exports(entry.to_mut(), Some("style"));
        }
        resolve_package_map_value(&entry, condition_names, capture)
            .filter(|targets| !targets.is_empty())
            .map_or(PackageMapTarget::Blocked, PackageMapTarget::Targets)
    };
    let Some(obj) = map.as_object() else {
        if specifier_key == "." {
            return targets(map, None);
        }
        return PackageMapTarget::NoMatch;
    };

    let has_subpath_keys = obj
        .keys()
        .any(|key| key == "." || key.starts_with("./") || key.starts_with('#'));
    if !has_subpath_keys {
        if specifier_key == "." {
            return targets(map, None);
        }
        return PackageMapTarget::NoMatch;
    }

    if let Some(value) = obj.get(specifier_key) {
        return targets(value, None);
    }

    let mut patterns: Vec<(&str, &Value, String)> = obj
        .iter()
        .filter_map(|(pattern, value)| {
            package_map_pattern_capture(pattern, specifier_key)
                .map(|capture| (pattern.as_str(), value, capture))
        })
        .collect();
    patterns.sort_by(|(left, _, _), (right, _, _)| {
        package_map_pattern_specificity(right).cmp(&package_map_pattern_specificity(left))
    });

    patterns
        .first()
        .map_or(PackageMapTarget::NoMatch, |(_, value, capture)| {
            targets(value, Some(capture))
        })
}

pub(super) fn resolve_package_map_value(
    value: &Value,
    condition_names: &[String],
    capture: Option<&str>,
) -> Option<Vec<String>> {
    match value {
        Value::String(target) => Some(vec![match capture {
            Some(capture) => target.replace('*', capture),
            None => target.clone(),
        }]),
        // Every active condition contributes its targets in manifest order. A
        // caller tries them in turn, so a `types` branch with an unbuilt
        // declaration file falls through to a later `source` branch.
        Value::Object(map) => flatten_package_map_values(
            map.iter()
                .filter(|(condition, _)| {
                    *condition == "default" || condition_names.iter().any(|name| name == *condition)
                })
                .map(|(_, value)| value),
            condition_names,
            capture,
        ),
        Value::Array(values) => flatten_package_map_values(values.iter(), condition_names, capture),
        Value::Bool(_) | Value::Null | Value::Number(_) => None,
    }
}

fn flatten_package_map_values<'a>(
    values: impl Iterator<Item = &'a Value>,
    condition_names: &[String],
    capture: Option<&str>,
) -> Option<Vec<String>> {
    let targets: Vec<String> = values
        .filter_map(|value| resolve_package_map_value(value, condition_names, capture))
        .flatten()
        .collect();
    (!targets.is_empty()).then_some(targets)
}

pub(super) fn package_map_pattern_capture(pattern: &str, specifier: &str) -> Option<String> {
    let star = pattern.find('*')?;
    if pattern[star + 1..].contains('*') {
        return None;
    }
    let (prefix, suffix_with_star) = pattern.split_at(star);
    let suffix = &suffix_with_star[1..];
    let captured = specifier.strip_prefix(prefix)?.strip_suffix(suffix)?;
    Some(captured.to_string())
}

fn package_map_pattern_specificity(pattern: &str) -> (usize, usize) {
    let star = pattern.find('*').unwrap_or(pattern.len());
    (star, pattern.len())
}

fn workspace_export_conditions(
    condition_names: &[String],
    lookup: StyleLookup,
) -> Cow<'_, [String]> {
    if lookup == StyleLookup::Script {
        return Cow::Borrowed(condition_names);
    }
    Cow::Owned(
        lookup
            .export_conditions()
            .iter()
            .map(ToString::to_string)
            .chain(
                condition_names
                    .iter()
                    .filter(|name| *name != "types")
                    .cloned(),
            )
            .collect(),
    )
}

/// The `exports` key that a package subpath matches: `.` for the package
/// root, else `./<subpath>`.
fn export_key(subpath: &str) -> String {
    if subpath.is_empty() {
        ".".to_string()
    } else {
        format!("./{subpath}")
    }
}

/// The stylesheet that the `sass` or `style` field of the manifest names for the
/// package root.
fn stylesheet_field_targets(manifest: &PackageManifestInfo, lookup: StyleLookup) -> Vec<String> {
    let package_json = &manifest.package_json;
    let fields: &[&Option<String>] = match lookup {
        StyleLookup::Script => &[],
        StyleLookup::Css | StyleLookup::Less => &[&package_json.style],
        StyleLookup::Sass => &[&package_json.sass, &package_json.style],
    };
    fields
        .iter()
        .filter_map(|field| field.as_deref())
        .map(|path| format!("./{}", path.trim_start_matches("./")))
        .collect()
}

/// Return the paths that the `exports` map of a project package names for a
/// bare `specifier` and that do not exist on disk. Without an `exports` map,
/// the `sass` and `style` fields name the paths of a stylesheet import.
///
/// Generated code (`./src/generated/enums.ts`) does not exist before the
/// generator runs, so such an import does not resolve. The unresolved-import
/// check uses these paths to find out if the repository ignores the target.
/// The result is `None` when the specifier does not name a project package,
/// when no `exports` key matches the subpath, or when no target inside the
/// package root is missing.
pub(in crate::resolve) fn missing_package_export_paths(
    ctx: &ResolveContext<'_>,
    specifier: &str,
    lookup: StyleLookup,
) -> Option<Vec<PathBuf>> {
    if !is_bare_specifier(specifier) {
        return None;
    }
    let pkg_name = extract_package_name(specifier);
    let manifest = find_package_manifest(ctx.package_manifests, &pkg_name)?;
    let subpath = specifier
        .strip_prefix(pkg_name.as_str())
        .and_then(|s| s.strip_prefix('/'))
        .unwrap_or("");
    let targets = if let Some(exports) = manifest.package_json.exports.as_ref() {
        let conditions = workspace_export_conditions(ctx.condition_names, lookup);
        let PackageMapTarget::Targets(targets) =
            package_map_target_for_lookup(exports, &export_key(subpath), &conditions, lookup)
        else {
            return None;
        };
        targets
    } else if subpath.is_empty() {
        stylesheet_field_targets(manifest, lookup)
    } else {
        return None;
    };
    let paths: Vec<PathBuf> = targets
        .iter()
        .filter_map(|target| package_map_target_path(manifest, target))
        .filter(|path| !path.traced_exists())
        .collect();
    (!paths.is_empty()).then_some(paths)
}

/// Resolve a bare specifier through the `exports` map of `manifest` only.
pub(super) fn try_manifest_exports_resolution(
    ctx: &ResolveContext<'_>,
    manifest: &PackageManifestInfo,
    pkg_name: &str,
    subpath: &str,
    source_subpath: &Path,
    lookup: StyleLookup,
) -> ManifestWorkspaceResolution {
    let Some(exports) = manifest.package_json.exports.as_ref() else {
        return ManifestWorkspaceResolution::Continue;
    };
    let mut conditions = workspace_export_conditions(ctx.condition_names, lookup);
    // `svelte-package` libraries publish their entry under the `svelte`
    // condition, which a bundler with the Svelte plugin always matches for a
    // script import.
    if lookup == StyleLookup::Script
        && manifest.package_json.has_svelte_export_condition()
        && !conditions.iter().any(|name| name == "svelte")
    {
        conditions.to_mut().push("svelte".to_string());
    }
    match package_map_target_for_lookup(exports, &export_key(subpath), &conditions, lookup) {
        PackageMapTarget::Targets(targets) => {
            if let Some(file_id) =
                resolve_package_map_targets(ctx, manifest, &targets, Some(source_subpath))
            {
                return ManifestWorkspaceResolution::Resolved(
                    ResolveResult::InternalPackageModule {
                        file_id,
                        package_name: pkg_name.to_string(),
                    },
                );
            }
            exports_target_asset(manifest, &targets, pkg_name).map_or(
                ManifestWorkspaceResolution::Continue,
                ManifestWorkspaceResolution::Resolved,
            )
        }
        PackageMapTarget::NoMatch | PackageMapTarget::Blocked => {
            ManifestWorkspaceResolution::Blocked
        }
    }
}

/// Resolve a bare specifier strictly through the `exports` map of `manifest`.
///
/// Self-shadowed packages (a workspace named `"storybook"` that declares
/// `"storybook"` in its own `devDependencies`) use this helper so explicit
/// Node.js `exports` self-references still resolve internally without falling
/// back to local files when the subpath belongs to the external registry.
pub(in crate::resolve) fn try_workspace_package_exports_fallback(
    ctx: &ResolveContext<'_>,
    manifest: &PackageManifestInfo,
    specifier: &str,
    lookup: StyleLookup,
) -> Option<ResolveResult> {
    if !is_bare_specifier(specifier) || manifest.package_json.exports.is_none() {
        return None;
    }
    let pkg_name = extract_package_name(specifier);
    let subpath = specifier
        .strip_prefix(pkg_name.as_str())
        .and_then(|s| s.strip_prefix('/'))
        .unwrap_or("");
    let source_subpath = PathBuf::from(subpath);
    match try_manifest_exports_resolution(
        ctx,
        manifest,
        &pkg_name,
        subpath,
        &source_subpath,
        lookup,
    ) {
        ManifestWorkspaceResolution::Resolved(result) => Some(result),
        ManifestWorkspaceResolution::Blocked | ManifestWorkspaceResolution::Continue => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conditions() -> Vec<String> {
        [
            "development",
            "import",
            "require",
            "default",
            "types",
            "node",
        ]
        .into_iter()
        .map(String::from)
        .collect()
    }

    #[test]
    fn package_map_exact_entry_beats_pattern_entry() {
        let map = serde_json::json!({
            "#nitro/runtime/task": "./dist/special/task.mjs",
            "#nitro/runtime/*": "./dist/runtime/internal/*.mjs"
        });
        assert_eq!(
            package_map_target(&map, "#nitro/runtime/task", &conditions()),
            PackageMapTarget::Targets(vec!["./dist/special/task.mjs".to_string()])
        );
    }

    #[test]
    fn package_map_wildcard_substitutes_capture() {
        let map = serde_json::json!({
            "#nitro/runtime/*": "./dist/runtime/internal/*.mjs"
        });
        assert_eq!(
            package_map_target(&map, "#nitro/runtime/task", &conditions()),
            PackageMapTarget::Targets(vec!["./dist/runtime/internal/task.mjs".to_string()])
        );
    }

    #[test]
    fn package_map_exact_entry_with_no_target_blocks_pattern_entry() {
        let map = serde_json::json!({
            "#nitro/runtime/task": null,
            "#nitro/runtime/*": "./dist/runtime/internal/*.mjs"
        });
        assert_eq!(
            package_map_target(&map, "#nitro/runtime/task", &conditions()),
            PackageMapTarget::Blocked
        );
    }

    #[test]
    fn package_map_best_pattern_with_no_target_blocks_broader_pattern() {
        let map = serde_json::json!({
            "#nitro/runtime/internal/*": null,
            "#nitro/runtime/*": "./dist/runtime/*.mjs"
        });
        assert_eq!(
            package_map_target(&map, "#nitro/runtime/internal/task", &conditions()),
            PackageMapTarget::Blocked
        );
    }

    #[test]
    fn package_map_unmatched_subpath_is_not_a_target() {
        let map = serde_json::json!({
            "./query": "./dist/query/index.js"
        });
        assert_eq!(
            package_map_target(&map, "./private", &conditions()),
            PackageMapTarget::NoMatch
        );
    }

    #[test]
    fn package_map_nested_conditions_list_targets_in_manifest_order() {
        let map = serde_json::json!({
            "./query/react": {
                "types": "./dist/query/react/index.d.ts",
                "import": {
                    "development": "./src/query/react/index.ts",
                    "default": "./dist/query/react/index.js"
                },
                "default": "./dist/query/react/index.cjs"
            }
        });
        assert_eq!(
            package_map_target(&map, "./query/react", &conditions()),
            PackageMapTarget::Targets(vec![
                "./dist/query/react/index.d.ts".to_string(),
                "./src/query/react/index.ts".to_string(),
                "./dist/query/react/index.js".to_string(),
                "./dist/query/react/index.cjs".to_string(),
            ])
        );
    }

    #[test]
    fn package_map_import_before_types_lists_runtime_branch_first() {
        let map = serde_json::json!({
            ".": {
                "import": "./dist/index.js",
                "types": "./dist/index.d.ts"
            }
        });
        assert_eq!(
            package_map_target(&map, ".", &conditions()),
            PackageMapTarget::Targets(vec![
                "./dist/index.js".to_string(),
                "./dist/index.d.ts".to_string()
            ])
        );
    }

    #[test]
    fn package_map_inactive_conditions_add_no_targets() {
        let map = serde_json::json!({
            "./admin": {
                "types": "./dist/admin/index.d.ts",
                "source": "./admin/index.ts",
                "default": "./dist/admin/index.js"
            }
        });
        assert_eq!(
            package_map_target(&map, "./admin", &conditions()),
            PackageMapTarget::Targets(vec![
                "./dist/admin/index.d.ts".to_string(),
                "./dist/admin/index.js".to_string()
            ])
        );
    }

    #[test]
    fn package_map_arrays_preserve_fallback_order() {
        let map = serde_json::json!({
            "#array": ["./dist/missing.js", "./src/array.ts"],
            "#null": null,
            "#false": false
        });
        assert_eq!(
            package_map_target(&map, "#array", &conditions()),
            PackageMapTarget::Targets(vec![
                "./dist/missing.js".to_string(),
                "./src/array.ts".to_string()
            ])
        );
        assert_eq!(
            package_map_target(&map, "#null", &conditions()),
            PackageMapTarget::Blocked
        );
        assert_eq!(
            package_map_target(&map, "#false", &conditions()),
            PackageMapTarget::Blocked
        );
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn package_imports_fall_through_to_a_later_condition() {
        use std::path::PathBuf;

        use fallow_types::discover::FileId;

        let root = PathBuf::from("/project");
        let source = root.join("src/x.ts");
        let package_json = fallow_config::PackageJson {
            imports: Some(serde_json::json!({
                "#x": { "import": "./missing/x.js", "default": "./src/x.ts" }
            })),
            ..Default::default()
        };
        super::super::tests::with_package_map_ctx(
            root.clone(),
            None,
            package_json,
            &[(source, FileId(3))],
            |ctx, _, _| {
                let result =
                    super::super::try_package_imports_fallback(ctx, &root.join("src/a.ts"), "#x");
                assert!(
                    matches!(
                        result,
                        Some(crate::resolve::ResolveResult::InternalModule(FileId(3)))
                    ),
                    "{result:?}"
                );
            },
        );
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn missing_export_paths_skip_targets_that_exist() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir_all(dir.path().join("committed")).expect("create dir");
        std::fs::write(dir.path().join("committed/x.json"), "{}").expect("write file");
        let package_json = fallow_config::PackageJson {
            exports: Some(serde_json::json!({
                "./x": { "import": "./dist/x.mjs", "default": "./committed/x.json" }
            })),
            ..Default::default()
        };
        super::super::tests::with_package_map_ctx(
            dir.path().to_path_buf(),
            Some("pkg"),
            package_json,
            &[],
            |ctx, _, root| {
                assert_eq!(
                    super::super::missing_package_export_paths(ctx, "pkg/x", StyleLookup::Script),
                    Some(vec![root.join("dist/x.mjs")])
                );
            },
        );
    }
}
