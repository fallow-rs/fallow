//! Detection of `devDependencies` value-imported by production code.

use rustc_hash::FxHashSet;

use fallow_config::{PackageJson, ResolvedConfig};

use crate::graph::ModuleGraph;
use crate::results::DevDependencyInProduction;

use super::super::package_json_utils::{DEV_DEPENDENCIES, dep_line, read_pkg_json_content};
use super::super::workspace_index::WorkspaceRootIndex;
use super::{
    own_peer_dependency_names, plugin_tooling_set, production_exclude_globset,
    production_value_importers,
};

/// Whether the root manifest supplies a runtime value import.
///
/// Files owned by a workspace package are skipped: this rule reasons about the
/// ROOT manifest only, and a workspace file's runtime resolution is governed by
/// the workspace's own `package.json` (a package hoisted into root
/// `devDependencies` but declared in the workspace's `dependencies` would
/// otherwise be a false positive). Per-workspace detection is the shared
/// follow-up with the sibling dependency-family detectors.
fn dependency_has_prod_value_import(
    dep: &str,
    graph: &ModuleGraph,
    config: &ResolvedConfig,
    workspace_index: &WorkspaceRootIndex<'_>,
) -> bool {
    production_value_importers(dep, graph, config)
        .into_iter()
        .any(|id| {
            graph
                .module(id)
                .is_some_and(|module| !workspace_index.contains_ancestor(&module.path))
        })
}

/// Return `true` when the root package produces a self-contained production
/// output that bundles or traces `devDependencies`, so a production-only
/// install does not break runtime imports.
///
/// Published packages (`private != true`), packages exposing runtime entry
/// fields (`main`, `module`, `exports`, `bin`), packages with an independent
/// Node/Bun/Deno start script, and packages whose scripts or Dockerfiles run a
/// production-only install (`--prod`, `--production`, `--omit=dev`) are never
/// exempted.
fn is_root_self_contained_production_output(
    pkg: &PackageJson,
    config: &ResolvedConfig,
    plugin_result: Option<&crate::plugins::AggregatedPluginResult>,
) -> bool {
    if pkg.private != Some(true) {
        return false;
    }
    if pkg.main.is_some() || pkg.module.is_some() || pkg.exports.is_some() || pkg.bin.is_some() {
        return false;
    }
    if !plugin_result.is_some_and(|pr| pr.has_self_contained_production_output("")) {
        return false;
    }
    if crate::scripts::command_args::package_has_server_start_script(pkg, true) {
        return false;
    }
    let script_installs_prod = pkg.scripts.as_ref().is_some_and(|scripts| {
        scripts
            .values()
            .any(|script| crate::scripts::command_args::script_installs_production_only(script))
    });
    if script_installs_prod {
        return false;
    }
    !crate::discover::has_production_only_install_dockerfile(&config.root)
}

/// Find `devDependencies` imported by production code with a runtime/value
/// import.
///
/// The promote-side mirror of [`super::find_test_only_dependencies`]: where the
/// test-only rule demotes a production dependency imported only from tests, this
/// rule promotes a dev dependency imported at runtime from production code.
/// A production-only install (`pnpm install --prod`) omits `devDependencies`, so
/// such a package would break at runtime and belongs in `dependencies`.
///
/// A dev dependency is NOT flagged when its only production imports are
/// type-only (types are erased at build time, mirroring the
/// `type-only-dependency` import-kind analysis) or reads through a webpack
/// asset loader (the bundle holds the file content), when it is also listed in
/// `dependencies` / `peerDependencies` / `optionalDependencies` (runtime is
/// provided by another manifest section), when it is a known tooling package
/// (`@types/*`, `typescript`, ...), a workspace package, config-ignored via
/// `ignoreDependencies`, or when an active framework plugin proves that the
/// package's production output is self-contained (for a private package without
/// a production-only install script or Dockerfile).
///
/// This checks the root `package.json` against the project-wide import graph;
/// per-workspace `package.json` parity is a shared follow-up with the sibling
/// dependency-family detectors.
pub fn find_dev_dependencies_in_production(
    graph: &ModuleGraph,
    pkg: &PackageJson,
    config: &ResolvedConfig,
    workspaces: &[fallow_config::WorkspaceInfo],
    plugin_result: Option<&crate::plugins::AggregatedPluginResult>,
) -> Vec<DevDependencyInProduction> {
    if production_exclude_globset().is_none() {
        return Vec::new();
    }
    if is_root_self_contained_production_output(pkg, config, plugin_result) {
        return Vec::new();
    }

    let root_pkg_path = config.root.join("package.json");
    let root_pkg_content = read_pkg_json_content(&root_pkg_path);
    let workspace_names: FxHashSet<&str> = workspaces.iter().map(|ws| ws.name.as_str()).collect();
    let workspace_index = WorkspaceRootIndex::from_workspaces(workspaces);
    let ignore_deps = &config.ignore_dependencies;

    // Packages resolvable at runtime through another manifest section: a
    // devDependency that is also a prod/peer/optional dependency is legitimately
    // value-imported in production, so it must not be flagged.
    let prod_names = pkg.production_dependency_names();
    let optional_names = pkg.optional_dependency_names();
    let runtime_provided: FxHashSet<&str> = prod_names
        .iter()
        .chain(optional_names.iter())
        .map(String::as_str)
        .chain(own_peer_dependency_names(pkg))
        .collect();

    let plugin_tooling = plugin_tooling_set(plugin_result);
    let mut findings = Vec::new();

    for dep in pkg.dev_dependency_names() {
        if workspace_names.contains(dep.as_str()) {
            continue;
        }
        if runtime_provided.contains(dep.as_str()) {
            continue;
        }
        // `@types/*`, `typescript`, `prettier`, ... are genuine dev tooling and
        // are never promoted, matching the dev category of unused-dep detection.
        if crate::plugins::is_known_tooling_dependency(&dep) {
            continue;
        }
        // A framework's own packages are build-time tooling the same way, and
        // the plugin that recognizes the framework already says which they are.
        // Every sibling dependency rule reads that declaration; this one used
        // to skip it, so a scaffold that keeps its framework in devDependencies
        // was told to promote it.
        if plugin_tooling.contains(dep.as_str()) {
            continue;
        }

        let prod_import = dependency_has_prod_value_import(&dep, graph, config, &workspace_index);
        if prod_import && !ignore_deps.suppresses(&dep) {
            let line = dep_line(root_pkg_content.as_deref(), &dep, DEV_DEPENDENCIES);
            findings.push(DevDependencyInProduction {
                package_name: dep,
                path: root_pkg_path.clone(),
                line,
            });
        }
    }

    findings
}
