//! Dependency credit for packages used through framework-controlled module
//! generation.
//!
//! The automatic JSX transform imports `<source>/jsx-runtime` (or
//! `jsx-dev-runtime`) into each file with JSX. No import statement shows
//! that use, so the runtime package would look unused. This pass credits the
//! package when a file with JSX and no runtime pragma uses the automatic
//! runtime, so a project without JSX files still gets the finding. These
//! settings select the automatic runtime with the `react` source:
//!
//! - a Vite or Vitest config without a JSX import source, for the files that
//!   the config transforms (a credit rule of the plugin);
//! - a tsconfig `jsx` mode of `react-jsx` or `react-jsxdev` without
//!   `jsxImportSource`, for the files below that tsconfig;
//! - a framework that compiles JSX with the automatic runtime, such as
//!   Next.js, for the files of the package where the framework is active.
//!
//! A tsconfig `jsxImportSource` credits its package in the TypeScript plugin.
//!
//! A framework can also serve imports that name no npm package: SvelteKit
//! generates `$app/state`, `$env/static/public` and the `./$types` of each
//! route directory inside its build. Those specifiers credit the provider
//! package a plugin declares through `Plugin::virtual_module_package`.
//!
//! The compiler of a component format emits imports of the framework runtime:
//! a compiled `.vue` file imports `vue`, and a compiled `.svelte` file imports
//! `svelte`. A reachable file with that extension credits the package.
//!
//! The credit goes to one manifest only, as for an import: the nearest
//! manifest in the chain of the file (its workspace, the ancestor workspaces,
//! then the root) that declares the package. Thus a JSX file or virtual-module
//! import in one workspace does not hide an unused package in a different
//! workspace.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use fallow_config::{PackageJson, WorkspaceInfo};
use fallow_types::trace::{ToolingCredit, TraceProvenance};

use super::workspace_index::WorkspaceRootIndex;
use crate::extract::ModuleInfo;
use crate::graph::ModuleGraph;
use crate::plugins::registry::{JsxPackageCreditRule, TsconfigJsxDir};
use crate::plugins::{AggregatedPluginResult, module_specifiers};

/// Extensions of the files that Vite transforms with the tsconfig JSX
/// settings.
const TYPESCRIPT_EXTENSIONS: &[&str] = &["ts", "tsx", "mts", "cts"];

const PACKAGE_JSON: &str = "package.json";

/// The package that the automatic JSX runtime imports when no setting names
/// an import source.
const DEFAULT_JSX_IMPORT_SOURCE: &str = "react";

/// The built-in plugins of frameworks that compile JSX with the automatic
/// runtime by default.
const AUTOMATIC_JSX_FRAMEWORK_PLUGINS: &[&str] = &["nextjs"];

/// The component file extensions and the package that the compiled code of
/// each one imports.
const COMPONENT_RUNTIMES: &[(&str, &str)] = &[("vue", "vue"), ("svelte", "svelte")];

/// The path of the component file `module` and the package that its compiled
/// code imports, when the file is reachable.
fn component_runtime<'a>(
    module: &ModuleInfo,
    graph: &'a ModuleGraph,
) -> Option<(&'a Path, &'static str)> {
    let node = graph.module(module.file_id)?;
    let extension = node.path.extension()?.to_str()?;
    let (_, package) = COMPONENT_RUNTIMES
        .iter()
        .find(|(candidate, _)| *candidate == extension)?;
    node.is_reachable()
        .then_some((node.path.as_path(), *package))
}

/// What selects an automatic JSX runtime package for a source file.
#[derive(Clone, Copy)]
enum JsxRuntimeSelector<'a> {
    /// An active framework plugin compiles JSX with the automatic runtime.
    Framework { plugin: &'a str, dir: &'a Path },
    /// A config file selects the automatic runtime.
    Config {
        plugin: &'a str,
        config_path: &'a Path,
    },
}

struct CompiledJsxCreditRule<'a> {
    meta: &'a JsxPackageCreditRule,
    compiled: Vec<fallow_graph::resolve::CompiledJsxRule<'a>>,
}

fn compile_jsx_credit_rules(rules: &[JsxPackageCreditRule]) -> Vec<CompiledJsxCreditRule<'_>> {
    rules
        .iter()
        .map(|meta| CompiledJsxCreditRule {
            meta,
            compiled: fallow_graph::resolve::compile_jsx_rules(std::slice::from_ref(&meta.rule)),
        })
        .collect()
}

/// The `(package.json path, package)` credits of the automatic JSX runtime,
/// the component runtimes and the plugin virtual/generated module providers.
/// The result is sorted.
pub(super) fn collect_implicit_package_credits<'a>(
    plugin_result: Option<&AggregatedPluginResult>,
    modules: impl IntoIterator<Item = &'a ModuleInfo>,
    graph: &ModuleGraph,
    root: &Path,
    workspaces: &[WorkspaceInfo],
) -> Vec<(PathBuf, String)> {
    let modules: Vec<&ModuleInfo> = modules.into_iter().collect();
    let mut manifests = ManifestChain::new(root, workspaces);
    let mut credited: FxHashSet<(PathBuf, String)> = FxHashSet::default();
    for module in &modules {
        if let Some((path, package)) = component_runtime(module, graph) {
            let manifest = manifests.credited_manifest(path, package);
            credited.insert((manifest, package.to_string()));
        }
    }
    if let Some(plugin_result) = plugin_result {
        for_each_plugin_package(plugin_result, &modules, graph, root, |path, package| {
            let manifest = manifests.credited_manifest(path, package);
            credited.insert((manifest, package.to_string()));
        });
    }
    let mut credits: Vec<(PathBuf, String)> = credited.into_iter().collect();
    credits.sort_unstable();
    credits
}

/// Give `credit` each package that the active plugins credit for a module.
fn for_each_plugin_package(
    plugin_result: &AggregatedPluginResult,
    modules: &[&ModuleInfo],
    graph: &ModuleGraph,
    root: &Path,
    mut credit: impl FnMut(&Path, &str),
) {
    let framework_scopes = FrameworkScopeIndex::new(plugin_result, root);
    let tsconfig_jsx = TsconfigJsxIndex::new(plugin_result);
    let has_virtual_module_providers = !plugin_result.virtual_module_providers.is_empty();
    if plugin_result.jsx_package_credits.is_empty()
        && plugin_result.tsconfig_jsx_dirs.is_empty()
        && framework_scopes.is_empty()
        && !has_virtual_module_providers
    {
        return;
    }
    let rules = compile_jsx_credit_rules(&plugin_result.jsx_package_credits);
    let packages_of = |module: &ModuleInfo, path: &Path| -> FxHashSet<&str> {
        let mut packages: FxHashSet<&str> = FxHashSet::default();
        if module.jsx_runtime_from_config() {
            for (package, _) in
                jsx_runtime_selections(&tsconfig_jsx, &framework_scopes, &rules, path)
            {
                packages.insert(package);
            }
        }
        if has_virtual_module_providers {
            for specifier in module_specifiers(module) {
                packages.extend(
                    plugin_result
                        .virtual_module_providers
                        .iter()
                        .filter(|rule| rule.matches(root, path, specifier))
                        .map(|rule| rule.package.as_str()),
                );
            }
        }
        packages
    };
    // The packages of each module come from read-only rules, so the modules
    // run in parallel. The manifest lookup of the caller keeps a cache and
    // runs in order.
    let module_packages: Vec<(&Path, FxHashSet<&str>)> = modules
        .par_iter()
        .filter(|module| module.jsx_runtime_from_config() || has_virtual_module_providers)
        .filter_map(|module| {
            let path = graph.module(module.file_id)?.path.as_path();
            Some((path, packages_of(module, path)))
        })
        .collect();
    for (path, packages) in module_packages {
        for package in packages {
            credit(path, package);
        }
    }
}

/// Record why the unused-dependency check credits each installed package that
/// generated code imports: the component runtimes and the automatic JSX
/// runtime. `modules` holds the files that take part in the analysis.
pub fn push_runtime_trace_credits<'a>(
    provenance: &mut TraceProvenance,
    root: &Path,
    workspaces: &[WorkspaceInfo],
    modules: impl IntoIterator<Item = &'a ModuleInfo>,
    graph: &ModuleGraph,
    plugin_result: &AggregatedPluginResult,
) {
    let modules: Vec<&ModuleInfo> = modules.into_iter().collect();
    let mut manifests = ManifestChain::new(root, workspaces);
    push_component_runtime_trace_credits(provenance, &modules, graph, &mut manifests);
    push_jsx_runtime_trace_credits(provenance, &modules, graph, plugin_result, &mut manifests);
}

/// Record, for each component runtime package that an installed manifest
/// declares, the first reachable component file in path order.
fn push_component_runtime_trace_credits(
    provenance: &mut TraceProvenance,
    modules: &[&ModuleInfo],
    graph: &ModuleGraph,
    manifests: &mut ManifestChain<'_>,
) {
    let mut components: Vec<(&Path, &str)> = modules
        .iter()
        .filter_map(|module| component_runtime(module, graph))
        .collect();
    components.sort_unstable();
    for (path, package) in components {
        let credited = manifests.credited_manifest(path, package);
        if !manifests.declares_installed(&credited, package) {
            continue;
        }
        provenance.push_tooling_credit(
            package.to_owned(),
            ToolingCredit {
                reason: "component-runtime".to_owned(),
                plugin: None,
                config: None,
                reference: Some(root_relative(manifests.root, path)),
            },
        );
    }
}

fn root_relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// Record, for each runtime package that the automatic JSX runtime credits in
/// an installed manifest, the first eligible JSX file in path order and the
/// setting that selects the runtime (issue #5738).
fn push_jsx_runtime_trace_credits(
    provenance: &mut TraceProvenance,
    modules: &[&ModuleInfo],
    graph: &ModuleGraph,
    plugin_result: &AggregatedPluginResult,
    manifests: &mut ManifestChain<'_>,
) {
    let root = manifests.root;
    let framework_scopes = FrameworkScopeIndex::new(plugin_result, root);
    let tsconfig_jsx = TsconfigJsxIndex::new(plugin_result);
    if plugin_result.jsx_package_credits.is_empty()
        && plugin_result.tsconfig_jsx_dirs.is_empty()
        && framework_scopes.is_empty()
    {
        return;
    }
    let rules = compile_jsx_credit_rules(&plugin_result.jsx_package_credits);
    let mut paths: Vec<&Path> = modules
        .iter()
        .filter(|module| module.jsx_runtime_from_config())
        .filter_map(|module| Some(graph.module(module.file_id)?.path.as_path()))
        .collect();
    paths.sort_unstable();
    for path in paths {
        let selections = jsx_runtime_selections(&tsconfig_jsx, &framework_scopes, &rules, path);
        if selections.is_empty() {
            continue;
        }
        let reference = root_relative(root, path);
        for (package, selector) in selections {
            let credited = manifests.credited_manifest(path, package);
            if !manifests.declares_installed(&credited, package) {
                continue;
            }
            let (plugin, config_source) = match selector {
                JsxRuntimeSelector::Framework { plugin, dir } => {
                    (plugin, Cow::Owned(dir.join(PACKAGE_JSON)))
                }
                JsxRuntimeSelector::Config {
                    plugin,
                    config_path,
                } => (plugin, Cow::Borrowed(config_path)),
            };
            let config_source = config_source.as_ref();
            let config = config_source
                .strip_prefix(root)
                .unwrap_or(config_source)
                .to_path_buf();
            provenance.push_tooling_credit(
                package.to_owned(),
                ToolingCredit {
                    reason: "jsx-runtime".to_owned(),
                    plugin: Some(plugin.to_owned()),
                    config: Some(config),
                    reference: Some(reference.clone()),
                },
            );
        }
    }
}

fn jsx_runtime_selections<'a>(
    tsconfig_jsx: &'a TsconfigJsxIndex<'a>,
    framework_scopes: &'a FrameworkScopeIndex<'a>,
    rules: &'a [CompiledJsxCreditRule<'a>],
    path: &Path,
) -> Vec<(&'a str, JsxRuntimeSelector<'a>)> {
    let mut selections = Vec::new();
    if let Some(selector) = default_runtime_selector(tsconfig_jsx, framework_scopes, path) {
        selections.push((DEFAULT_JSX_IMPORT_SOURCE, selector));
    }
    // A tsconfig JSX setting replaces the default runtime of a bundler
    // config for the TypeScript files below that tsconfig.
    if !(is_typescript(path) && tsconfig_jsx.has_non_automatic(path)) {
        for credit in rules {
            if credit.compiled.iter().any(|rule| rule.matches(path)) {
                selections.push((
                    credit.meta.rule.source.as_str(),
                    JsxRuntimeSelector::Config {
                        plugin: credit.meta.plugin.as_str(),
                        config_path: credit.meta.config_path.as_path(),
                    },
                ));
            }
        }
    }
    selections
}

/// Indexed `(package root -> plugin)` map for frameworks with an automatic JSX
/// runtime, queried by ancestor lookup so nested workspaces win in `O(depth)`.
struct FrameworkScopeIndex<'a> {
    by_dir: FxHashMap<PathBuf, &'a str>,
}

impl<'a> FrameworkScopeIndex<'a> {
    fn new(plugin_result: &'a AggregatedPluginResult, root: &Path) -> Self {
        let mut by_dir: FxHashMap<PathBuf, &'a str> = FxHashMap::default();
        for (plugin, prefix) in &plugin_result.active_plugin_scopes {
            if !AUTOMATIC_JSX_FRAMEWORK_PLUGINS.contains(&plugin.as_str()) {
                continue;
            }
            let dir = if prefix.is_empty() {
                root.to_path_buf()
            } else {
                root.join(prefix)
            };
            by_dir
                .entry(dir)
                .and_modify(|current| {
                    if plugin.as_str() < *current {
                        *current = plugin.as_str();
                    }
                })
                .or_insert(plugin.as_str());
        }
        Self { by_dir }
    }

    fn is_empty(&self) -> bool {
        self.by_dir.is_empty()
    }

    fn deepest_match(&self, path: &Path) -> Option<(&'a str, &Path)> {
        if self.by_dir.is_empty() {
            return None;
        }
        path.ancestors().find_map(|ancestor| {
            self.by_dir
                .get_key_value(ancestor)
                .map(|(dir, &plugin)| (plugin, dir.as_path()))
        })
    }
}

/// Indexed `tsconfig_jsx_dirs` lookup by directory ancestor.
struct TsconfigJsxIndex<'a> {
    automatic: FxHashMap<&'a Path, &'a TsconfigJsxDir>,
    non_automatic: FxHashSet<&'a Path>,
}

impl<'a> TsconfigJsxIndex<'a> {
    fn new(plugin_result: &'a AggregatedPluginResult) -> Self {
        let mut automatic: FxHashMap<&'a Path, &'a TsconfigJsxDir> = FxHashMap::default();
        let mut non_automatic: FxHashSet<&'a Path> = FxHashSet::default();
        for entry in &plugin_result.tsconfig_jsx_dirs {
            let dir = entry.dir.as_path();
            if entry.automatic_react {
                automatic
                    .entry(dir)
                    .and_modify(|current| {
                        if entry.config_path < current.config_path {
                            *current = entry;
                        }
                    })
                    .or_insert(entry);
            } else {
                non_automatic.insert(dir);
            }
        }
        Self {
            automatic,
            non_automatic,
        }
    }

    fn has_non_automatic(&self, path: &Path) -> bool {
        !self.non_automatic.is_empty()
            && path
                .ancestors()
                .any(|ancestor| self.non_automatic.contains(ancestor))
    }

    fn active_automatic_for(&self, path: &Path, is_ts: bool) -> Option<&'a TsconfigJsxDir> {
        if self.automatic.is_empty() {
            return None;
        }
        for ancestor in path.ancestors() {
            if is_ts && self.non_automatic.contains(ancestor) {
                return None;
            }
            if let Some(&entry) = self.automatic.get(ancestor) {
                return Some(entry);
            }
        }
        None
    }
}

/// The setting that selects the automatic runtime with the default `react`
/// source for the file at `path`, if one does.
///
/// For a TypeScript file, the nearest tsconfig with a JSX setting decides: a
/// deeper tsconfig with `jsxImportSource` or a mode without the automatic
/// runtime replaces an automatic mode of an ancestor tsconfig.
fn default_runtime_selector<'a>(
    tsconfig_jsx: &'a TsconfigJsxIndex<'a>,
    framework_scopes: &'a FrameworkScopeIndex<'a>,
    path: &Path,
) -> Option<JsxRuntimeSelector<'a>> {
    if let Some((plugin, dir)) = framework_scopes.deepest_match(path) {
        return Some(JsxRuntimeSelector::Framework { plugin, dir });
    }
    let entry = tsconfig_jsx.active_automatic_for(path, is_typescript(path))?;
    Some(JsxRuntimeSelector::Config {
        plugin: "typescript",
        config_path: entry.config_path.as_path(),
    })
}

/// The manifests that can own an import of a file, with the declared
/// dependency names of each manifest read once.
struct ManifestChain<'a> {
    root: &'a Path,
    workspace_index: WorkspaceRootIndex<'a>,
    declared: FxHashMap<PathBuf, FxHashSet<String>>,
    installed: FxHashMap<PathBuf, FxHashSet<String>>,
}

impl<'a> ManifestChain<'a> {
    fn new(root: &'a Path, workspaces: &'a [WorkspaceInfo]) -> Self {
        Self {
            root,
            workspace_index: WorkspaceRootIndex::from_workspaces(workspaces),
            declared: FxHashMap::default(),
            installed: FxHashMap::default(),
        }
    }

    /// The nearest manifest of `path` that declares `package`. When no
    /// manifest of the chain declares it, the nearest manifest of the chain.
    fn credited_manifest(&mut self, path: &Path, package: &str) -> PathBuf {
        let mut nearest: Option<PathBuf> = None;
        for dir in self
            .workspace_index
            .ancestors_deepest_first(path)
            .chain(std::iter::once(self.root))
        {
            let manifest = dir.join(PACKAGE_JSON);
            if Self::declares_in(&mut self.declared, &manifest, package) {
                return manifest;
            }
            if nearest.is_none() {
                nearest = Some(manifest);
            }
        }
        nearest.unwrap_or_else(|| self.root.join(PACKAGE_JSON))
    }

    fn declares_in(
        declared: &mut FxHashMap<PathBuf, FxHashSet<String>>,
        manifest: &Path,
        package: &str,
    ) -> bool {
        declared
            .entry(manifest.to_path_buf())
            .or_insert_with(|| {
                PackageJson::load(manifest)
                    .map(|pkg| pkg.all_dependency_names().into_iter().collect())
                    .unwrap_or_default()
            })
            .contains(package)
    }

    fn declares_installed(&mut self, manifest: &Path, package: &str) -> bool {
        self.installed
            .entry(manifest.to_path_buf())
            .or_insert_with(|| {
                PackageJson::load(manifest)
                    .map(|pkg| {
                        pkg.dependencies
                            .iter()
                            .chain(&pkg.dev_dependencies)
                            .chain(&pkg.optional_dependencies)
                            .flat_map(|deps| deps.keys().cloned())
                            .collect()
                    })
                    .unwrap_or_default()
            })
            .contains(package)
    }
}

fn is_typescript(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| TYPESCRIPT_EXTENSIONS.contains(&extension))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::registry::TsconfigJsxDir;

    fn uses_default_runtime(
        plugin_result: &AggregatedPluginResult,
        framework_scopes: &FrameworkScopeIndex<'_>,
        path: &Path,
    ) -> bool {
        let tsconfig_jsx = TsconfigJsxIndex::new(plugin_result);
        default_runtime_selector(&tsconfig_jsx, framework_scopes, path).is_some()
    }

    fn empty_framework_scopes() -> FrameworkScopeIndex<'static> {
        FrameworkScopeIndex {
            by_dir: FxHashMap::default(),
        }
    }

    fn plugin_result(automatic: &[&str], other: &[&str]) -> AggregatedPluginResult {
        let entries = |dirs: &[&str], automatic_react: bool| -> Vec<TsconfigJsxDir> {
            dirs.iter()
                .map(|dir| TsconfigJsxDir {
                    dir: PathBuf::from(dir),
                    config_path: PathBuf::from(dir).join("tsconfig.json"),
                    automatic_react,
                })
                .collect()
        };
        let mut tsconfig_jsx_dirs = entries(automatic, true);
        tsconfig_jsx_dirs.extend(entries(other, false));
        AggregatedPluginResult {
            tsconfig_jsx_dirs,
            ..AggregatedPluginResult::default()
        }
    }

    #[test]
    fn automatic_tsconfig_covers_the_files_below_it() {
        let result = plugin_result(&["/p"], &[]);
        let scopes = empty_framework_scopes();
        assert!(uses_default_runtime(
            &result,
            &scopes,
            Path::new("/p/src/a.tsx")
        ));
        assert!(uses_default_runtime(
            &result,
            &scopes,
            Path::new("/p/src/a.jsx")
        ));
        assert!(!uses_default_runtime(
            &result,
            &scopes,
            Path::new("/q/a.tsx")
        ));
    }

    #[test]
    fn deeper_tsconfig_with_other_jsx_setting_wins_for_typescript() {
        let result = plugin_result(&["/p"], &["/p/packages/x"]);
        let scopes = empty_framework_scopes();
        assert!(!uses_default_runtime(
            &result,
            &scopes,
            Path::new("/p/packages/x/a.tsx")
        ));
        assert!(uses_default_runtime(
            &result,
            &scopes,
            Path::new("/p/packages/x/a.jsx")
        ));
    }

    #[test]
    fn deeper_automatic_tsconfig_wins_over_an_ancestor_setting() {
        let result = plugin_result(&["/p/packages/x"], &["/p"]);
        let scopes = empty_framework_scopes();
        assert!(uses_default_runtime(
            &result,
            &scopes,
            Path::new("/p/packages/x/a.tsx")
        ));
        assert!(!uses_default_runtime(
            &result,
            &scopes,
            Path::new("/p/a.tsx")
        ));
    }

    #[test]
    fn framework_scope_covers_its_package_only() {
        let result = AggregatedPluginResult {
            active_plugin_scopes: vec![
                ("nextjs".to_string(), "apps/web".to_string()),
                ("vitest".to_string(), String::new()),
            ],
            ..AggregatedPluginResult::default()
        };
        let scopes = FrameworkScopeIndex::new(&result, Path::new("/p"));
        assert_eq!(
            scopes.deepest_match(Path::new("/p/apps/web/app/page.tsx")),
            Some(("nextjs", Path::new("/p/apps/web")))
        );
        assert!(uses_default_runtime(
            &result,
            &scopes,
            Path::new("/p/apps/web/app/page.tsx")
        ));
        assert!(!uses_default_runtime(
            &result,
            &scopes,
            Path::new("/p/packages/lib/a.tsx")
        ));
    }
}
