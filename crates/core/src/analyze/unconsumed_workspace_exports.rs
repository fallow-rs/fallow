//! Report concrete `package.json#exports` subpaths of private workspace
//! packages that no file outside that workspace imports.

use std::path::Path;

use fallow_config::Severity;
use fallow_types::output_dead_code::UnconsumedWorkspaceExportFinding;
use fallow_types::results::UnconsumedWorkspaceExport;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::discover::FileId;
use crate::graph::ModuleGraph;

use super::DeadCodeDetectorInput;
use super::package_json_utils::{dep_line, read_pkg_json_content};
use super::workspace_index::WorkspaceRootIndex;

/// Non-code asset extensions that may be imported from CSS, HTML, or bundler
/// configs not represented in the JS/TS module graph.
const NON_CODE_ASSET_EXTENSIONS: &[&str] = &[
    ".css", ".scss", ".sass", ".less", ".styl", ".svg", ".png", ".jpg", ".jpeg", ".gif", ".webp",
    ".avif", ".ico", ".woff", ".woff2", ".ttf", ".otf", ".eot", ".wasm",
];

/// Shared lookup context for checking private workspace exports.
struct WorkspaceExportCheckContext<'a> {
    graph: &'a ModuleGraph,
    config: &'a fallow_config::ResolvedConfig,
    workspace_index: &'a WorkspaceRootIndex<'a>,
    specifier_importers: FxHashMap<&'a str, FxHashSet<Option<&'a Path>>>,
    resolved_by_file: FxHashMap<FileId, &'a crate::resolve::ResolvedModule>,
    path_to_file_id: FxHashMap<&'a Path, FileId>,
    plugin_referenced_packages: FxHashSet<&'a str>,
    canonical_root: std::path::PathBuf,
}

/// Find concrete `package.json#exports` subpaths declared by private workspace
/// packages that no other workspace (or root file) imports.
pub(super) fn run_unconsumed_workspace_export_detector(
    input: DeadCodeDetectorInput<'_>,
) -> Vec<UnconsumedWorkspaceExportFinding> {
    let config = input.config;
    if config.rules.unconsumed_workspace_exports == Severity::Off || input.workspaces.is_empty() {
        return Vec::new();
    }

    let workspace_index = WorkspaceRootIndex::from_workspaces(input.workspaces);
    let specifier_importers = collect_specifier_importers(
        input.resolved_modules,
        input.modules,
        input.graph,
        &workspace_index,
    );
    let resolved_by_file: FxHashMap<FileId, &crate::resolve::ResolvedModule> = input
        .resolved_modules
        .iter()
        .map(|resolved| (resolved.file_id, resolved))
        .collect();
    let path_to_file_id: FxHashMap<&Path, FileId> = input
        .graph
        .modules()
        .iter()
        .map(|module| (module.path.as_path(), module.file_id))
        .collect();
    let plugin_referenced_packages = collect_plugin_referenced_packages(input.plugin_result);
    let canonical_root = dunce::canonicalize(&config.root).unwrap_or_else(|_| config.root.clone());

    let ctx = WorkspaceExportCheckContext {
        graph: input.graph,
        config,
        workspace_index: &workspace_index,
        specifier_importers,
        resolved_by_file,
        path_to_file_id,
        plugin_referenced_packages,
        canonical_root,
    };

    let mut findings = Vec::new();
    for workspace in input.workspaces {
        check_workspace_exports(&ctx, workspace, &mut findings);
    }

    fallow_types::sort_rows(&mut findings, |a, b| {
        a.export
            .path
            .cmp(&b.export.path)
            .then(a.export.line.cmp(&b.export.line))
            .then(a.export.subpath.cmp(&b.export.subpath))
    });
    findings
}

fn collect_plugin_referenced_packages(
    plugin_result: Option<&crate::plugins::AggregatedPluginResult>,
) -> FxHashSet<&str> {
    let Some(plugin) = plugin_result else {
        return FxHashSet::default();
    };
    plugin
        .referenced_dependencies
        .iter()
        .map(String::as_str)
        .chain(
            plugin
                .package_referenced_dependencies
                .iter()
                .map(|(_, dep)| dep.as_str()),
        )
        .chain(
            plugin
                .required_dependencies
                .iter()
                .map(|req| req.package_name.as_str()),
        )
        .collect()
}

fn check_workspace_exports(
    ctx: &WorkspaceExportCheckContext<'_>,
    workspace: &fallow_config::WorkspaceInfo,
    findings: &mut Vec<UnconsumedWorkspaceExportFinding>,
) {
    if workspace.root == ctx.config.root
        || fallow_config::workspace_is_public(&workspace.name, &ctx.config.public_packages)
    {
        return;
    }
    let Some(pkg) = fallow_config::load_dir_package_json(&workspace.root) else {
        return;
    };
    if pkg.private != Some(true) {
        return;
    }
    let Some(exports) = pkg.exports.as_ref() else {
        return;
    };

    let package_name = pkg
        .name
        .as_deref()
        .filter(|name| !name.is_empty())
        .unwrap_or(&workspace.name);
    if ctx.plugin_referenced_packages.contains(package_name) {
        return;
    }

    let subpaths = collect_concrete_export_subpaths(exports);
    if subpaths.is_empty() {
        return;
    }

    let manifest_path = workspace.root.join("package.json");
    let manifest_content = read_pkg_json_content(&manifest_path);
    let output_map = crate::discover::LazyTsconfigOutputMap::new(&workspace.root);
    let concrete_specifiers: FxHashSet<String> = subpaths
        .iter()
        .map(|(subpath, _)| expected_import_specifier(package_name, subpath))
        .collect();

    for (subpath, targets) in subpaths {
        let expected_specifier = expected_import_specifier(package_name, &subpath);
        if is_consumed_by_specifier(
            &ctx.specifier_importers,
            &expected_specifier,
            &workspace.root,
        ) || targets
            .iter()
            .all(|target| is_non_code_asset_target(target))
            || is_consumed_via_resolved_target(
                ctx.graph,
                &ctx.resolved_by_file,
                &ctx.path_to_file_id,
                ctx.workspace_index,
                &workspace.root,
                &ctx.canonical_root,
                &output_map,
                &targets,
                &expected_specifier,
                &concrete_specifiers,
            )
        {
            continue;
        }

        let line = dep_line(manifest_content.as_deref(), &subpath, "exports");
        findings.push(UnconsumedWorkspaceExportFinding::with_actions(
            UnconsumedWorkspaceExport {
                path: manifest_path.clone(),
                package_name: package_name.to_owned(),
                subpath,
                target: targets[0].clone(),
                line,
            },
        ));
    }
}

/// Map each bare/scoped import specifier to the set of workspace roots (or
/// `None` for root-level files) that import, re-export, dynamically import, or
/// resolve it via `import.meta.resolve` / `require.resolve`.
fn collect_specifier_importers<'a>(
    resolved_modules: &'a [crate::resolve::ResolvedModule],
    modules: &'a [fallow_types::extract::ModuleInfo],
    graph: &ModuleGraph,
    workspace_index: &'a WorkspaceRootIndex<'a>,
) -> FxHashMap<&'a str, FxHashSet<Option<&'a Path>>> {
    let mut importers: FxHashMap<&'a str, FxHashSet<Option<&'a Path>>> = FxHashMap::default();
    for resolved in resolved_modules {
        let owner = workspace_index.deepest_ancestor(&resolved.path);
        let sources = resolved
            .resolved_imports
            .iter()
            .map(|imp| imp.info.source.as_str())
            .chain(resolved.re_exports.iter().map(|re| re.info.source.as_str()))
            .chain(
                resolved
                    .resolved_dynamic_imports
                    .iter()
                    .map(|dyn_imp| dyn_imp.info.source.as_str()),
            );
        for source in sources {
            if source.starts_with('.') || source.starts_with('/') {
                continue;
            }
            importers.entry(source).or_default().insert(owner);
        }
    }
    for module in modules {
        let Some(node) = graph.module(module.file_id) else {
            continue;
        };
        let owner = workspace_index.deepest_ancestor(&node.path);
        for (specifier, _) in module.package_resolve_specifiers() {
            if specifier.starts_with('.') || specifier.starts_with('/') {
                continue;
            }
            importers
                .entry(specifier.as_str())
                .or_default()
                .insert(owner);
        }
    }
    importers
}

fn expected_import_specifier(package_name: &str, subpath: &str) -> String {
    if subpath == "." {
        package_name.to_owned()
    } else {
        format!("{package_name}/{}", subpath.trim_start_matches("./"))
    }
}

fn is_consumed_by_specifier(
    specifier_importers: &FxHashMap<&str, FxHashSet<Option<&Path>>>,
    specifier: &str,
    workspace_root: &Path,
) -> bool {
    specifier_importers
        .get(specifier)
        .is_some_and(|owners| owners.iter().any(|owner| *owner != Some(workspace_root)))
}

fn is_non_code_asset_target(target: &str) -> bool {
    let lower = target.to_ascii_lowercase();
    NON_CODE_ASSET_EXTENSIONS
        .iter()
        .any(|ext| lower.ends_with(ext))
}

#[expect(
    clippy::too_many_arguments,
    reason = "each lookup context is borrowed separately to avoid allocation"
)]
fn is_consumed_via_resolved_target(
    graph: &ModuleGraph,
    resolved_by_file: &FxHashMap<FileId, &crate::resolve::ResolvedModule>,
    path_to_file_id: &FxHashMap<&Path, FileId>,
    workspace_index: &WorkspaceRootIndex<'_>,
    workspace_root: &Path,
    canonical_project_root: &Path,
    output_map: &crate::discover::LazyTsconfigOutputMap,
    targets: &[String],
    expected_specifier: &str,
    concrete_specifiers: &FxHashSet<String>,
) -> bool {
    let resolver = graph.package_entry_resolver(workspace_root);
    let file_id_for =
        |path: &Path| resolver.file_id(path, |candidate| path_to_file_id.get(candidate).copied());
    let is_discovered = |path: &Path| file_id_for(path).is_some();

    for target in targets {
        let Some(entry_point) = crate::discover::resolve_entry_path_with_discovered_and_output_map(
            workspace_root,
            target,
            canonical_project_root,
            crate::discover::EntryPointSource::PackageJsonExports,
            &is_discovered,
            output_map,
        ) else {
            continue;
        };
        let Some(file_id) = file_id_for(&entry_point.path) else {
            continue;
        };
        let has_external_importer = graph.reverse_deps(file_id).iter().any(|&dep_id| {
            let Some(dep_module) = graph.module(dep_id) else {
                return false;
            };
            if workspace_index.deepest_ancestor(&dep_module.path) == Some(workspace_root) {
                return false;
            }
            importer_credits_subpath(
                resolved_by_file.get(&dep_id).copied(),
                file_id,
                expected_specifier,
                concrete_specifiers,
            )
        });
        if has_external_importer {
            return true;
        }
    }

    false
}

/// Whether `dep_resolved` imports `target_file_id` in a way that should credit
/// `expected_specifier`. When every edge from `dep_resolved` to `target_file_id`
/// uses an exact sibling export specifier (for example `kit/live` when checking
/// `kit/old`), do not credit the unused sibling alias.
fn importer_credits_subpath(
    dep_resolved: Option<&crate::resolve::ResolvedModule>,
    target_file_id: FileId,
    expected_specifier: &str,
    concrete_specifiers: &FxHashSet<String>,
) -> bool {
    let Some(resolved) = dep_resolved else {
        return true;
    };
    if resolved
        .resolved_dynamic_patterns
        .iter()
        .any(|(_, files)| files.contains(&target_file_id))
    {
        return true;
    }
    let mut saw_edge = false;
    let sources = resolved
        .resolved_imports
        .iter()
        .filter(|imp| imp.target.internal_file_id() == Some(target_file_id))
        .map(|imp| imp.info.source.as_str())
        .chain(
            resolved
                .re_exports
                .iter()
                .filter(|re| re.target.internal_file_id() == Some(target_file_id))
                .map(|re| re.info.source.as_str()),
        )
        .chain(
            resolved
                .resolved_dynamic_imports
                .iter()
                .filter(|dyn_imp| dyn_imp.target.internal_file_id() == Some(target_file_id))
                .map(|dyn_imp| dyn_imp.info.source.as_str()),
        );
    for source in sources {
        saw_edge = true;
        if source == expected_specifier || !concrete_specifiers.contains(source) {
            return true;
        }
    }
    !saw_edge
}

/// Extract concrete `(subpath, targets)` pairs from `package.json#exports`.
///
/// Skips wildcard patterns (`*`), `"./package.json"`, and `null` restricted
/// subpaths.
fn collect_concrete_export_subpaths(exports: &serde_json::Value) -> Vec<(String, Vec<String>)> {
    let mut entries = Vec::new();
    match exports {
        serde_json::Value::String(target) if !target.contains('*') => {
            entries.push((".".to_owned(), vec![target.clone()]));
        }
        serde_json::Value::Array(_) => {
            let mut targets = Vec::new();
            collect_target_strings(exports, &mut targets);
            if !targets.is_empty() {
                entries.push((".".to_owned(), targets));
            }
        }
        serde_json::Value::Object(map) => {
            collect_object_export_subpaths(map, exports, &mut entries);
        }
        _ => {}
    }
    entries
}

fn collect_object_export_subpaths(
    map: &serde_json::Map<String, serde_json::Value>,
    exports: &serde_json::Value,
    entries: &mut Vec<(String, Vec<String>)>,
) {
    if !map.keys().any(|key| key.starts_with('.')) {
        let mut targets = Vec::new();
        collect_target_strings(exports, &mut targets);
        if !targets.is_empty() {
            entries.push((".".to_owned(), targets));
        }
        return;
    }
    for (key, value) in map {
        if !key.starts_with('.') || key == "./package.json" || key.contains('*') || value.is_null()
        {
            continue;
        }
        let mut targets = Vec::new();
        collect_target_strings(value, &mut targets);
        if !targets.is_empty() {
            entries.push((key.clone(), targets));
        }
    }
}

fn collect_target_strings(value: &serde_json::Value, out: &mut Vec<String>) {
    match value {
        serde_json::Value::String(s) => {
            if !s.contains('*') && !out.contains(s) {
                out.push(s.clone());
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_target_strings(item, out);
            }
        }
        serde_json::Value::Object(map) => {
            for val in map.values() {
                collect_target_strings(val, out);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{
        collect_concrete_export_subpaths, expected_import_specifier, is_non_code_asset_target,
    };

    #[test]
    fn collects_concrete_subpaths_and_skips_wildcards_null_and_package_json() {
        let exports = json!({
            ".": { "types": "./dist/index.d.ts", "import": "./dist/index.js" },
            "./legacy": "./src/legacy.ts",
            "./utils/*": "./src/utils/*.ts",
            "./internal": null,
            "./package.json": "./package.json"
        });
        let subpaths = collect_concrete_export_subpaths(&exports);
        assert_eq!(subpaths.len(), 2);
        assert_eq!(subpaths[0].0, ".");
        assert_eq!(subpaths[1].0, "./legacy");
        assert_eq!(subpaths[1].1, vec!["./src/legacy.ts".to_owned()]);
    }

    #[test]
    fn supports_shorthand_string_and_condition_object_exports() {
        let string_exports = json!("./src/index.ts");
        assert_eq!(
            collect_concrete_export_subpaths(&string_exports),
            vec![(".".to_owned(), vec!["./src/index.ts".to_owned()])]
        );

        let cond_exports = json!({ "import": "./dist/index.js" });
        assert_eq!(
            collect_concrete_export_subpaths(&cond_exports),
            vec![(".".to_owned(), vec!["./dist/index.js".to_owned()])]
        );
    }

    #[test]
    fn builds_expected_import_specifier_and_detects_non_code_assets() {
        assert_eq!(
            expected_import_specifier("@mono/shared", "."),
            "@mono/shared"
        );
        assert_eq!(
            expected_import_specifier("@mono/shared", "./legacy"),
            "@mono/shared/legacy"
        );
        assert!(is_non_code_asset_target("./dist/styles.css"));
        assert!(!is_non_code_asset_target("./src/legacy.ts"));
    }

    #[test]
    fn supports_top_level_array_exports() {
        let arr = json!(["./missing.js", "./ok.js"]);
        assert_eq!(
            collect_concrete_export_subpaths(&arr),
            vec![(
                ".".to_owned(),
                vec!["./missing.js".to_owned(), "./ok.js".to_owned()]
            )]
        );
    }

    #[test]
    fn credits_import_meta_resolve_and_reports_unused_sibling_alias() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("packages/kit")).expect("mkdir kit");
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"app","private":true,"type":"module","main":"index.js","workspaces":["packages/*"],"dependencies":{"kit":"*"}}"#,
        )
        .expect("write root pkg");
        std::fs::write(
            root.join("packages/kit/package.json"),
            r#"{"name":"kit","private":true,"exports":{"./version":"./version.json","./live":"./fn.js","./old":"./fn.js"}}"#,
        )
        .expect("write kit pkg");
        std::fs::write(
            root.join("packages/kit/version.json"),
            r#"{"version":"1.0.0"}"#,
        )
        .expect("write version.json");
        std::fs::write(root.join("packages/kit/fn.js"), "export const x = 1;\n")
            .expect("write fn.js");
        std::fs::write(
            root.join("index.js"),
            "import { x } from 'kit/live';\nconsole.log(x, import.meta.resolve('kit/version'));\n",
        )
        .expect("write index.js");

        let mut fallow_config = fallow_config::FallowConfig::default();
        fallow_config.rules.unconsumed_workspace_exports = fallow_config::Severity::Warn;
        let config = fallow_config.resolve(
            root.to_path_buf(),
            fallow_config::OutputFormat::Human,
            2,
            true,
            false,
            None,
        );
        let results = crate::test_config::analyze(config);
        let subpaths: Vec<&str> = results
            .unconsumed_workspace_exports
            .iter()
            .map(|f| f.export.subpath.as_str())
            .collect();
        assert_eq!(
            subpaths,
            vec!["./old"],
            "import.meta.resolve must credit ./version and sibling kit/live must not credit ./old"
        );
    }
}
