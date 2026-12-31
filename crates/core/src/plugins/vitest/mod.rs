//! Vitest test runner plugin.
//!
//! Detects Vitest projects and marks test/bench files as entry points.
//! Parses vitest.config to extract test.include, setupFiles, globalSetup,
//! and custom test environments as referenced dependencies.

use std::path::{Component, Path, PathBuf};

use fallow_config::{JsxImportSourceRule, PackageJson};
use oxc_ast::ast::{
    ArrayExpressionElement, Expression, ObjectExpression, ObjectPropertyKind, Program,
};

use super::config_parser;
use super::package_major::{installed_version, package_major};
use super::test_alias;
use super::{PathRule, Plugin, PluginResult};

pub struct VitestPlugin;

/// Vite+ bundles Vitest and runs it as `vp test`.
const ENABLERS: &[&str] = &["vitest", "vite-plus"];

/// Binaries that read a `--config` / `-c` file as a vitest config.
const SCRIPT_CONFIG_BINARIES: &[&str] = &["vitest"];

const ENTRY_PATTERNS: &[&str] = &[
    VITEST_DEFAULT_INCLUDE,
    VITEST_TESTS_DIR_CONVENTION,
    VITEST_DEFAULT_BENCH_INCLUDE,
];

/// The files below a `__tests__` directory. The Vitest default include does
/// not select a file without a test marker there, but the pattern keeps the
/// helper modules of a Jest-style layout used. The mutation plan does not
/// read it as a runner include.
pub(super) const VITEST_TESTS_DIR_CONVENTION: &str =
    "**/__tests__/**/*.{js,jsx,ts,tsx,mjs,cjs,mts,cts}";

const CONFIG_PATTERNS: &[&str] = &[
    "**/vitest.config.{ts,js,mts,mjs,cts,cjs}",
    "**/vitest.workspace.{ts,js}",
    // A vite config carrying a `test` block IS the vitest config for that
    // project; vitest reads it directly. Every extraction below is keyed under
    // `test`, so a vite config without one contributes nothing.
    "**/vite.config.{ts,js,mts,mjs,cts,cjs}",
];

const ALWAYS_USED: &[&str] = &[
    "vitest.config.{ts,js,mts,mjs,cts,cjs}",
    "vitest.setup.{ts,js}",
    "vitest.workspace.{ts,js}",
    "**/src/setupTests.{ts,tsx,js,jsx}",
    "**/src/test-setup.{ts,tsx,js,jsx}",
];

const TOOLING_DEPENDENCIES: &[&str] = &["vitest"];
const CONFIG_EXPORTS: &[&str] = &["default"];

const FIXTURE_PATTERNS: &[&str] = &[
    "**/__fixtures__/**/*.{ts,tsx,js,jsx,json}",
    "**/fixtures/**/*.{ts,tsx,js,jsx,json}",
];

/// Built-in Vitest reporter names that should not be treated as dependencies.
const BUILTIN_REPORTERS: &[&str] = &[
    "agent",
    "basic",
    "blob",
    "default",
    "dot",
    "github-actions",
    "hanging-process",
    "html",
    "json",
    "junit",
    "minimal",
    "tap",
    "tap-flat",
    "tree",
    "verbose",
];

/// Vitest config filenames for file-based activation.
/// In monorepos, `vitest` may only be in some workspaces, but shared vite configs
/// embed vitest test configuration. Activate when these files exist.
pub(super) const VITEST_CONFIG_FILES: &[&str] = &[
    "vitest.config.ts",
    "vitest.config.js",
    "vitest.config.mts",
    "vitest.config.mjs",
    "vitest.config.cts",
    "vitest.config.cjs",
    "vite.config.ts",
    "vite.config.js",
    "vite.config.mts",
    "vite.config.mjs",
    "vite.config.cts",
    "vite.config.cjs",
];

impl Plugin for VitestPlugin {
    fn name(&self) -> &'static str {
        "vitest"
    }

    fn enablers(&self) -> &'static [&'static str] {
        ENABLERS
    }

    /// Activate when `vitest` is in deps OR when a vitest/vite config file exists.
    /// Vitest often embeds its config in `vite.config.{ts,js}` via `defineConfig({ test: {...} })`,
    /// so the presence of a vite config in a workspace implies vitest may be used there.
    fn is_enabled_with_deps(&self, deps: &[String], root: &Path) -> bool {
        let enablers = self.enablers();
        if enablers.iter().any(|e| deps.iter().any(|d| d == e)) {
            return true;
        }
        VITEST_CONFIG_FILES
            .iter()
            .any(|f| crate::discover::project_read::probed_exists(&root.join(f)))
    }

    fn entry_patterns(&self) -> &'static [&'static str] {
        ENTRY_PATTERNS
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

    fn used_exports(&self) -> Vec<(&'static str, &'static [&'static str])> {
        vec![
            ("vitest.config.{ts,js,mts,mjs,cts,cjs}", CONFIG_EXPORTS),
            ("vitest.workspace.{ts,js}", CONFIG_EXPORTS),
        ]
    }

    fn fixture_glob_patterns(&self) -> &'static [&'static str] {
        FIXTURE_PATTERNS
    }

    fn script_config_binaries(&self) -> &'static [&'static str] {
        SCRIPT_CONFIG_BINARIES
    }

    fn resolve_config(
        &self,
        ast: &config_parser::ParsedConfigAst<'_, '_>,
        root: &Path,
    ) -> PluginResult {
        self.resolve_config_in_project(ast, root, root)
    }

    /// A script that runs `vitest --typecheck` without a config runs the
    /// default type tests.
    fn resolve_package_json(&self, pkg: &PackageJson, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        let scripts: Vec<&str> = pkg
            .scripts
            .iter()
            .flat_map(|scripts| scripts.values())
            .map(String::as_str)
            .collect();
        typecheck::add_configless_type_tests(&mut result, &scripts, root);
        result
    }

    fn resolve_config_in_project(
        &self,
        ast: &config_parser::ParsedConfigAst<'_, '_>,
        root: &Path,
        project_root: &Path,
    ) -> PluginResult {
        let config_path = ast.path;
        let run_dir = vitest_run_dir(config_path, root);
        let read = ConfigRead {
            run_dir: &run_dir,
            replaces: !is_ancestor_config(config_path, root),
            typecheck: typecheck::script_switch(config_path, &run_dir, project_root),
        };
        resolve_followed_config(ast, root, project_root, &read)
    }

    fn resolve_script_config(
        &self,
        ast: &config_parser::ParsedConfigAst<'_, '_>,
        root: &Path,
        project_root: &Path,
    ) -> PluginResult {
        let config_path = ast.path;
        let read = ConfigRead {
            run_dir: root,
            replaces: true,
            typecheck: typecheck::script_switch(config_path, root, project_root),
        };
        resolve_followed_config(ast, root, project_root, &read)
    }
}

/// Whether `config_path` is in a directory above `root`. The workspace run
/// reads the config of the project root too. The includes of that config add
/// patterns, but they do not replace the default patterns of the workspace.
fn is_ancestor_config(config_path: &Path, root: &Path) -> bool {
    config_path
        .parent()
        .is_some_and(|dir| !dir.as_os_str().is_empty() && dir != root && root.starts_with(dir))
}

/// How Vitest uses one config file.
struct ConfigRead<'a> {
    /// The directory that Vitest runs in, which is the base of
    /// `test.include` and of a reporter path.
    run_dir: &'a Path,
    /// Whether the `test.include` of the config can replace the default
    /// test patterns.
    replaces: bool,
    /// Whether a package script enables the type tests of the config.
    typecheck: typecheck::TypecheckSwitch,
}

/// Read a Vitest config, or the config that it re-exports as its default
/// export. Vitest loads the re-exported config, so the includes of that
/// config apply. The directory that Vitest runs in does not change.
fn resolve_followed_config(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
    project_root: &Path,
    read: &ConfigRead<'_>,
) -> PluginResult {
    let config_path = ast.path;
    let resolve = |ast: &config_parser::ParsedConfigAst<'_, '_>| {
        resolve_vitest_config(ast, root, project_root, read)
    };
    if is_shadowed_vite_config(config_path, project_root) {
        return resolve(ast);
    }
    reexport::read_config(ast, project_root, resolve)
}

/// Read a Vitest config.
fn resolve_vitest_config(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
    project_root: &Path,
    read: &ConfigRead<'_>,
) -> PluginResult {
    let config_path = ast.path;
    let run_dir = read.run_dir;
    let mut result = PluginResult::default();

    let imports = ast.imports();
    add_import_dependencies(&mut result, &imports);
    result
        .referenced_dependencies
        .extend(ast.vite_plugin_option_dependencies());

    apply_vitest_aliases(&mut result, ast, root);
    crate::plugins::style_load_paths::add_style_load_paths(&mut result, ast, root, &[]);
    let dirs = VitestDirs::read(ast, run_dir);
    // Vitest does not load a vite config that a vitest config shadows, so
    // the includes and the JSX settings of that vite config apply to no file.
    if !is_shadowed_vite_config(config_path, project_root) {
        // The Vitest version matters only for inline projects, so the
        // disk reads run only for a config that names `projects`.
        let jsx = JsxContext {
            inherit_by_default: !ast.source.contains("projects")
                || vitest_inherits_by_default(config_path, root),
        };
        let includes = apply_vitest_includes(&mut result, ast, root, (&dirs, &read.typecheck));
        let projects_cover_run = add_inline_project_includes(
            &mut result,
            ast,
            (root, project_root),
            (run_dir, &dirs.root),
            jsx,
        );
        if let Some(includes) = includes {
            // An inline project can set its own `root`, so without a
            // `test.include` the default bench include stays below the run
            // directory, as the static pattern.
            let bench_prefix = if includes.test {
                Some(includes.prefix.as_str())
            } else {
                projects_cover_run.then_some("")
            };
            if let Some(bench_prefix) = bench_prefix {
                replace_static_entries(&mut result, read, root, includes.bench, bench_prefix);
            }
        }
        add_vitest_jsx_import_sources(&mut result, ast, project_root, jsx);
        add_vitest_project_config_files(&mut result, ast, (root, project_root), &dirs.root, jsx);
    }
    add_vitest_setup_files(&mut result, ast, &dirs.root, run_dir);

    add_vitest_environment_dependency(&mut result, ast);
    add_vitest_reporter_dependencies(&mut result, ast, root, &dirs.root);
    module_options::credit_module_options(&mut result, ast, root, &dirs.root);
    add_vitest_coverage_dependency(&mut result, ast);
    add_vitest_typecheck_dependency(&mut result, ast);
    add_vitest_browser_dependency(&mut result, ast);

    result
}

fn add_import_dependencies(result: &mut PluginResult, imports: &[String]) {
    for imp in imports {
        let dep = crate::resolve::extract_package_name(imp);
        result.referenced_dependencies.push(dep);
    }
}

fn apply_vitest_aliases(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
) {
    let config_path = ast.path;
    if ast.source.contains("alias") {
        test_alias::apply_test_block_aliases(result, ast, root);
        for (find, replacement, is_bare) in ast.aliases_kinded(&["resolve", "alias"]) {
            test_alias::process_test_alias(result, &find, &replacement, is_bare, config_path, root);
        }
        test_alias::credit_regex_alias_packages(result, ast, &["resolve", "alias"]);
        test_alias::apply_workspace_aliases(result, ast, root);
    }
    test_alias::debug_unreachable_config(ast);
}

/// Register the `test.include` and `test.benchmark.include` globs of a
/// config as entry patterns, and return what the config sets.
///
/// Vitest resolves the globs against the directory that it runs in. A config
/// below `root` (a fixture or a package that is not a workspace) therefore
/// gives patterns below its own directory. [`replace_static_entries`] decides
/// whether the config replaces the default patterns.
fn apply_vitest_includes(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
    (dirs, typecheck): (&VitestDirs, &typecheck::TypecheckSwitch),
) -> Option<ConfigIncludes> {
    // Every result accumulates, so a replacing config keeps the patterns of
    // the configs below `root` that the registry merged before it.
    result.accumulate_config_entry_patterns = true;
    push_config_includes(result, ast, root, (dirs, typecheck))
}

/// Replace the static entry patterns of the plugin when the config runs in
/// `root`. Call it only when the globs of the config give every test file
/// of the run: a `test.include`, or inline projects that each register their
/// globs. Unless the config sets `test.benchmark.include`, the default bench
/// include stays below `bench_prefix`.
fn replace_static_entries(
    result: &mut PluginResult,
    read: &ConfigRead<'_>,
    root: &Path,
    sets_bench: bool,
    bench_prefix: &str,
) {
    if !read.replaces || !dir_prefix(read.run_dir, root).is_some_and(|prefix| prefix.is_empty()) {
        return;
    }
    result.replace_entry_patterns = true;
    if !sets_bench {
        push_vitest_include_entries(result, &[VITEST_DEFAULT_BENCH_INCLUDE], bench_prefix, root);
    }
}

/// The directories of one Vitest config.
struct VitestDirs {
    /// The Vitest root: `test.root`, else the Vite `root`, against the
    /// directory that Vitest runs in. `setupFiles` and reporter paths are
    /// relative to it.
    root: PathBuf,
    /// `test.dir` against the directory that Vitest runs in, else the root.
    /// Vitest does not resolve `test.dir` against the root. The include
    /// globs are relative to it.
    include: PathBuf,
}

impl VitestDirs {
    fn read(ast: &config_parser::ParsedConfigAst<'_, '_>, run_dir: &Path) -> Self {
        let value = |path: &[&str]| ast.string(path);
        let root = if ast.source.contains("root") {
            value(&["test", "root"]).or_else(|| value(&["root"]))
        } else {
            None
        }
        .map_or_else(|| run_dir.to_path_buf(), |dir| lexical_join(run_dir, &dir));
        let include = if ast.source.contains("dir") {
            value(&["test", "dir"])
        } else {
            None
        }
        .map_or_else(|| root.clone(), |dir| lexical_join(run_dir, &dir));
        Self { root, include }
    }
}

/// What [`push_config_includes`] found in one config.
struct ConfigIncludes {
    /// The include directory relative to the plugin root.
    prefix: String,
    /// Whether the config sets `test.include`.
    test: bool,
    /// Whether the config sets `test.benchmark.include`.
    bench: bool,
}

impl ConfigIncludes {
    fn is_empty(&self) -> bool {
        !self.test
    }
}

/// Register the `test.include` and `test.benchmark.include` globs of one
/// config below its include directory. `None` when that directory is
/// outside `root`, because no entry pattern can reach those files.
fn push_config_includes(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
    (dirs, typecheck): (&VitestDirs, &typecheck::TypecheckSwitch),
) -> Option<ConfigIncludes> {
    let prefix = dir_prefix(&dirs.include, root)?;
    let has_test_include = ast.source.contains("include") && ast.source.contains("test");
    let test_includes = if has_test_include {
        ast.string_array(&["test", "include"])
    } else {
        Vec::new()
    };
    let bench_includes = if has_test_include && ast.source.contains("benchmark") {
        ast.string_array(&["test", "benchmark", "include"])
    } else {
        Vec::new()
    };
    push_vitest_include_entries(result, &test_includes, &prefix, root);
    push_vitest_include_entries(result, &bench_includes, &prefix, root);
    let typecheck_includes = typecheck::typecheck_includes(ast, typecheck);
    push_vitest_include_entries(result, &typecheck_includes, &prefix, root);
    Some(ConfigIncludes {
        prefix,
        test: !test_includes.is_empty(),
        bench: !bench_includes.is_empty(),
    })
}

/// `dir` relative to `root` as a glob prefix, or `None` outside `root`.
fn dir_prefix(dir: &Path, root: &Path) -> Option<String> {
    dir.strip_prefix(root)
        .ok()
        .map(config_parser::path_to_config_string)
}

/// `glob` below the directory `prefix`.
fn prefixed_glob(prefix: &str, glob: &str) -> String {
    if prefix.is_empty() {
        glob.to_string()
    } else {
        format!("{prefix}/{glob}")
    }
}

/// Register the include globs of each inline project in `test.projects`.
///
/// An inline project merges its base config as Vitest does, so it gets the
/// includes, excludes, `root` and `dir` of that base. A project without an
/// include runs the default include below its own directory. A `root` that
/// the project inherits is relative to `run_dir`, as in the declaring
/// config. A `root` of its own is relative to the root of the declaring
/// config, `dirs.root`.
///
/// Returns whether these globs give every test file of the run: each entry
/// of `test.projects` is an inline object, the plugin read the include
/// values of each project and its base in full, and each project registers
/// its globs. A string entry, a spread or a call can add projects that the
/// plugin does not read here, so the static defaults then stay.
fn add_inline_project_includes(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    (root, project_root): (&Path, &Path),
    (run_dir, vitest_root): (&Path, &Path),
    jsx: JsxContext,
) -> bool {
    let config_path = ast.path;
    if !ast.source.contains("projects") {
        return false;
    }
    let Some((scopes, base_root, all_inline)) = ast.read(|program| {
        let configs = config_parser::find_merged_config_objects(program);
        let projects = declared_projects(&configs)?;
        let all_inline = !projects.is_empty()
            && projects.iter().all(|element| {
                element
                    .as_expression()
                    .and_then(config_parser::object_expression)
                    .is_some()
            });
        let base_root = merged_scope(&configs).and_then(|scope| scope.root().map(str::to_owned));
        let scopes = collect_project_scopes(program, &configs, config_path, project_root, jsx).0;
        Some((scopes, base_root, all_inline))
    }) else {
        return false;
    };
    let mut covers_run = all_inline;
    for scope in scopes {
        covers_run &= scope.complete;
        let base = if scope.root() == base_root.as_deref() {
            run_dir
        } else {
            vitest_root
        };
        let (Some(prefix), Some(groups)) = (dir_prefix(base, root), scope.glob_groups(base)) else {
            covers_run = false;
            continue;
        };
        // `test.exclude` does not apply to the type tests.
        if let Some(dir) = scope.include_dir(base) {
            let dir = if dir.is_empty() {
                prefix.clone()
            } else {
                prefixed_glob(&prefix, &dir)
            };
            push_vitest_include_entries(result, &scope.typecheck.include(), &dir, root);
        }
        for (includes, excludes) in groups {
            let excludes: Vec<String> = excludes
                .iter()
                .map(|glob| prefixed_glob(&prefix, glob))
                .collect();
            result.entry_patterns.extend(includes.iter().map(|include| {
                PathRule::new(prefixed_glob(&prefix, include)).with_excluded_globs(&excludes)
            }));
        }
    }
    covers_run
}

/// The directory that Vitest runs in for `config_path`. Vitest finds a
/// `vitest.config.<ext>` or `vite.config.<ext>` file in the directory that
/// it runs in, so that directory is the directory of the config. A config
/// with another name, such as `vitest.config.e2e.ts`, loads only through
/// `--config`, from a package script that runs in `root`. A config outside
/// `root` also gives `root`.
fn vitest_run_dir(config_path: &Path, root: &Path) -> PathBuf {
    let discovered = config_path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(is_discovered_config_name);
    match config_path.parent() {
        Some(dir) if discovered && dir.starts_with(root) => dir.to_path_buf(),
        _ => root.to_path_buf(),
    }
}

/// Whether Vitest finds a config with this file name without `--config`:
/// `vitest.config.<ext>` or `vite.config.<ext>`. The config patterns of the
/// plugin find the same names.
fn is_discovered_config_name(name: &str) -> bool {
    name.strip_prefix("vitest.config.")
        .or_else(|| name.strip_prefix("vite.config."))
        .is_some_and(|extension| VITEST_CONFIG_EXTENSIONS.contains(&extension))
}

/// Register each Vitest include glob as an entry pattern below `prefix`. The
/// extglob groups of the glob go through the shared rewrite, so a group such
/// as `@(test|spec)` matches the files that Vitest runs. A negated entry is
/// an exclude for Vitest and stays as written.
fn push_vitest_include_entries<S: AsRef<str>>(
    result: &mut PluginResult,
    includes: &[S],
    prefix: &str,
    root: &Path,
) {
    result
        .entry_patterns
        .extend(includes.iter().filter_map(|include| {
            let include = include.as_ref();
            let glob = if include.starts_with('!') {
                vitest_extglob(include)
            } else {
                scoped_glob(prefix, include, root)?
            };
            Some(PathRule::from_extglob(&glob))
        }));
}

/// The Vitest default `test.include`, `**/*.{test,spec}.?(c|m)[jt]s?(x)`, as
/// brace groups that the glob matcher supports.
pub(super) const VITEST_DEFAULT_INCLUDE: &str = "**/*.{test,spec}.{js,jsx,ts,tsx,mjs,cjs,mts,cts}";

/// The Vitest default `test.benchmark.include`,
/// `**/*.{bench,benchmark}.?(c|m)[jt]s?(x)`, as brace groups.
const VITEST_DEFAULT_BENCH_INCLUDE: &str = "**/*.{bench,benchmark}.{js,jsx,ts,tsx,mjs,cjs,mts,cts}";

/// The Vitest default `test.typecheck.include`,
/// `**/*.{test,spec}-d.?(c|m)[jt]s?(x)`, as brace groups.
const VITEST_DEFAULT_TYPECHECK_INCLUDE: &str = "**/*.{test,spec}-d.{js,jsx,ts,tsx,mjs,cjs,mts,cts}";

/// The Vitest default `test.exclude`. A config `exclude` replaces it.
const VITEST_DEFAULT_EXCLUDE: &[&str] = &["**/node_modules/**", "**/.git/**"];

/// The package that Vite imports the JSX runtime from when a config sets no
/// import source.
const DEFAULT_JSX_IMPORT_SOURCE: &str = "react";

/// The first Vitest major in which an inline project without `extends`
/// merges the declaring config.
const VITEST_INHERIT_BY_DEFAULT_MAJOR: u64 = 5;

/// The file names that make Vitest ignore a sibling `vite.config.*`.
/// The extensions of the config files that Vitest finds without `--config`.
const VITEST_CONFIG_EXTENSIONS: &[&str] = &["ts", "js", "mts", "mjs", "cts", "cjs"];

const VITEST_CONFIG_NAMES: &[&str] = &[
    "vitest.config.ts",
    "vitest.config.js",
    "vitest.config.mts",
    "vitest.config.mjs",
    "vitest.config.cts",
    "vitest.config.cjs",
];

/// The maximum number of project config files that one glob entry in
/// `test.projects` reads.
const MAX_PROJECT_GLOB_CONFIGS: usize = 64;

/// The facts outside the config file that change how the plugin reads the
/// JSX settings of test projects.
#[derive(Clone, Copy)]
struct JsxContext {
    /// Whether an inline project without `extends` merges the declaring
    /// config. Vitest 5 does this, Vitest 4 and older do not.
    inherit_by_default: bool,
}

/// Whether `config_path` is a `vite.config.*` that Vitest does not load,
/// because a `vitest.config.*` is next to it.
///
/// A vitest config that names the vite config still loads it: an import for
/// `mergeConfig`, a `projects` entry or an `extends` path. Then the vite
/// config applies. Any mention of `vite.config` counts, so a dynamic path
/// keeps the vite config too.
fn is_shadowed_vite_config(config_path: &Path, project_root: &Path) -> bool {
    let (Some(name), Some(config_dir)) = (
        config_path.file_name().and_then(|name| name.to_str()),
        config_path.parent(),
    ) else {
        return false;
    };
    if !name.starts_with("vite.config.") {
        return false;
    }
    let Some(vitest_config) = VITEST_CONFIG_NAMES
        .iter()
        .map(|name| config_dir.join(name))
        .find(|path| crate::discover::project_read::is_probed_file_if_cached(path))
    else {
        return false;
    };
    let Some(vitest_source) =
        crate::discover::project_read::read_project_file(project_root, &vitest_config)
    else {
        return true;
    };
    !vitest_source.contains("vite.config")
}

/// Whether the Vitest version of the project that owns `config_path` merges
/// the declaring config into an inline project without `extends`.
///
/// The installed version wins over the declared range. When neither gives a
/// major, the plugin follows Vitest 5.
fn vitest_inherits_by_default(config_path: &Path, root: &Path) -> bool {
    let major = config_path
        .parent()
        .and_then(|dir| package_major("vitest", dir, root));
    major.is_none_or(|major| major >= VITEST_INHERIT_BY_DEFAULT_MAJOR)
}

/// The JSX transform settings of one config object (`oxc.jsx` or the older
/// `esbuild` form).
#[derive(Clone, Default)]
struct JsxTransform {
    /// `Some(false)` when the transform imports no runtime (classic runtime,
    /// `preserve`, `oxc: false`, or esbuild `transform`). `None` when the
    /// config is silent.
    automatic: Option<bool>,
    import_source: Option<String>,
    /// The config sets `oxc: false`.
    disabled: bool,
    /// The config sets `oxc` to an object. Vite `mergeConfig` then replaces
    /// an earlier `oxc: false`.
    sets_options: bool,
}

/// The runtime that the JSX transform of one test project imports.
enum JsxRuntime {
    /// The transform adds no runtime import.
    None,
    /// The config sets no import source, so Vite uses the `react` runtime.
    Default,
    /// The config sets this import source.
    Source(String),
}

impl JsxTransform {
    /// Read the settings of one config object. `oxc` wins over `esbuild`,
    /// because Vite maps the older `esbuild` options to `oxc`.
    fn read(config: &ObjectExpression<'_>) -> Self {
        if let Some(oxc) = config_parser::property_expr(config, "oxc") {
            if matches!(oxc, Expression::BooleanLiteral(value) if !value.value) {
                // `oxc: false` turns the transform off, so no runtime import
                // is added.
                return Self {
                    automatic: Some(false),
                    disabled: true,
                    ..Self::default()
                };
            }
            let options = config_parser::object_expression(oxc);
            let transform = options
                .and_then(|oxc| config_parser::property_expr(oxc, "jsx"))
                .map_or_else(Self::default, Self::read_oxc_jsx);
            return Self {
                sets_options: options.is_some(),
                ..transform
            };
        }
        config_parser::property_object(config, "esbuild").map_or_else(Self::default, |esbuild| {
            Self {
                automatic: config_parser::property_string(esbuild, "jsx")
                    .map(|mode| mode == "automatic"),
                import_source: config_parser::property_string(esbuild, "jsxImportSource"),
                ..Self::default()
            }
        })
    }

    fn read_oxc_jsx(jsx: &Expression<'_>) -> Self {
        let Some(jsx) = config_parser::object_expression(jsx) else {
            // `jsx: 'preserve'` keeps the JSX, so no runtime import is added.
            return Self {
                automatic: config_parser::expression_to_string(jsx).map(|_| false),
                ..Self::default()
            };
        };
        Self {
            automatic: config_parser::property_string(jsx, "runtime")
                .map(|runtime| runtime != "classic"),
            import_source: config_parser::property_string(jsx, "importSource"),
            ..Self::default()
        }
    }

    /// Apply `self` over `base`, as Vite merges a project config over the
    /// config that it extends.
    fn over(self, base: &Self) -> Self {
        if self.disabled || (self.sets_options && base.disabled) {
            return self;
        }
        Self {
            automatic: self.automatic.or(base.automatic),
            import_source: self.import_source.or_else(|| base.import_source.clone()),
            disabled: base.disabled,
            sets_options: self.sets_options || base.sets_options,
        }
    }

    fn runtime(self) -> JsxRuntime {
        if self.automatic == Some(false) {
            return JsxRuntime::None;
        }
        match self.import_source {
            None => JsxRuntime::Default,
            Some(source) if source.is_empty() => JsxRuntime::None,
            Some(source) => JsxRuntime::Source(source),
        }
    }
}

/// The settings of one config object that decide which files a test project
/// transforms with which JSX runtime.
#[derive(Clone, Default)]
struct ProjectScope {
    jsx: JsxTransform,
    /// The `test.include` patterns as written. Empty when the config sets
    /// none.
    include: Vec<String>,
    /// The `test.exclude` patterns as written. Empty when the config sets
    /// none.
    exclude: Vec<String>,
    /// `test.root`. It wins over `vite_root`, also when a later merged
    /// config sets `vite_root`.
    test_root: Option<String>,
    /// The Vite `root`.
    vite_root: Option<String>,
    /// `test.dir`, relative to the root.
    dir: Option<String>,
    /// The `test.typecheck` values that decide the type tests.
    typecheck: typecheck::ProjectTypecheck,
    /// Whether the plugin read every value above that decides the test files
    /// of the project. A spread, or a value held in a variable, gives `false`.
    complete: bool,
}

impl ProjectScope {
    fn read(config: &ObjectExpression<'_>) -> Self {
        let test = config_parser::property_object(config, "test");
        let complete = scope_values_are_literal(config, test);
        let patterns = |key: &str| {
            test.and_then(|test| config_parser::property_expr(test, key))
                .map_or_default(config_parser::expression_to_string_or_array)
        };
        Self {
            jsx: JsxTransform::read(config),
            include: patterns("include"),
            exclude: patterns("exclude"),
            test_root: test.and_then(|test| config_parser::property_string(test, "root")),
            vite_root: config_parser::property_string(config, "root"),
            dir: test.and_then(|test| config_parser::property_string(test, "dir")),
            typecheck: typecheck::ProjectTypecheck::read(test),
            complete,
        }
    }

    /// Apply `self` over `base`, as Vite `mergeConfig` merges a project config
    /// over the config that it extends: arrays concatenate with the base
    /// values first, and other values of `self` replace the base values.
    fn over(self, base: &Self) -> Self {
        let concat = |base: &[String], own: Vec<String>| {
            let mut merged = base.to_vec();
            merged.extend(own);
            merged
        };
        Self {
            jsx: self.jsx.over(&base.jsx),
            include: concat(&base.include, self.include),
            exclude: concat(&base.exclude, self.exclude),
            test_root: self.test_root.or_else(|| base.test_root.clone()),
            vite_root: self.vite_root.or_else(|| base.vite_root.clone()),
            dir: self.dir.or_else(|| base.dir.clone()),
            typecheck: self.typecheck.over(&base.typecheck),
            complete: self.complete && base.complete,
        }
    }

    /// `test.root`, else the Vite `root`.
    fn root(&self) -> Option<&str> {
        self.test_root.as_deref().or(self.vite_root.as_deref())
    }

    /// The include and exclude globs, relative to `config_dir`, of the files
    /// that this project transforms, in one or more groups. `None` when the
    /// project directory is outside `config_dir`, because no rule glob can
    /// reach those files.
    ///
    /// The excludes of a negated extglob group apply only to the include
    /// glob of that group, so such an include gets a group of its own.
    fn glob_groups(&self, config_dir: &Path) -> Option<Vec<(Vec<String>, Vec<String>)>> {
        let (includes, exclude) = self.globs(config_dir)?;
        let mut plain = Vec::new();
        let mut groups = Vec::new();
        for include in includes {
            let rewritten = fallow_config::extglob::rewrite_include(&include);
            if rewritten.excludes.is_empty() {
                plain.push(rewritten.include);
            } else {
                let mut own_exclude = exclude.clone();
                own_exclude.extend(rewritten.excludes);
                groups.push((vec![rewritten.include], own_exclude));
            }
        }
        if !plain.is_empty() {
            groups.insert(0, (plain, exclude));
        }
        Some(groups)
    }

    /// The directory that the globs of the project are relative to:
    /// `test.dir` below the root of the project, relative to `config_dir`.
    /// `None` when that directory is outside `config_dir`.
    fn include_dir(&self, config_dir: &Path) -> Option<String> {
        let mut base = lexical_join(config_dir, self.root().unwrap_or("."));
        if let Some(dir) = &self.dir {
            base = lexical_join(&base, dir);
        }
        // A glob needs forward slashes, also on Windows.
        Some(config_parser::path_to_config_string(
            base.strip_prefix(config_dir).ok()?,
        ))
    }

    /// The include globs, with their extglob groups, and the rewritten
    /// exclude globs, relative to `config_dir`. An exclude glob never matches
    /// more files than Vitest excludes, so an exclude with a negated group
    /// is dropped.
    fn globs(&self, config_dir: &Path) -> Option<(Vec<String>, Vec<String>)> {
        let prefix = self.include_dir(config_dir)?;
        let scoped = |pattern: &str| scoped_glob(&prefix, pattern, config_dir);

        // Vitest reads a negated include entry as an exclude.
        let (negated, positive): (Vec<&String>, Vec<&String>) = self
            .include
            .iter()
            .partition(|pattern| pattern.starts_with('!'));
        let mut include: Vec<String> = positive
            .iter()
            .filter_map(|pattern| scoped(pattern.as_str()))
            .collect();
        if positive.is_empty() {
            include.extend(scoped(VITEST_DEFAULT_INCLUDE));
        }

        // A config exclude replaces the default exclude. Vitest ignores a
        // negated exclude entry.
        let exclude_patterns: Vec<&str> = if self.exclude.is_empty() {
            VITEST_DEFAULT_EXCLUDE.to_vec()
        } else {
            self.exclude
                .iter()
                .map(String::as_str)
                .filter(|pattern| !pattern.starts_with('!'))
                .collect()
        };
        let mut exclude = Vec::new();
        for pattern in exclude_patterns
            .into_iter()
            .chain(negated.iter().map(|pattern| &pattern[1..]))
        {
            let Some(glob) =
                scoped(pattern).and_then(|glob| fallow_config::extglob::rewrite_exclude(&glob))
            else {
                continue;
            };
            // An exclude pattern that names a directory also excludes the
            // files in it.
            let trimmed = glob.trim_end_matches('/');
            exclude.push(trimmed.to_string());
            if !trimmed.ends_with("/**") && trimmed != "**" {
                exclude.push(format!("{trimmed}/**"));
            }
        }
        Some((include, exclude))
    }
}

/// Whether the plugin can read the values of `config` that decide the test
/// files: no spread in `config` or in its `test` object, a `test` object
/// literal, and a literal `include`, `root` and `dir`.
fn scope_values_are_literal(
    config: &ObjectExpression<'_>,
    test: Option<&ObjectExpression<'_>>,
) -> bool {
    let has_spread = |object: &ObjectExpression<'_>| {
        object
            .properties
            .iter()
            .any(|property| matches!(property, ObjectPropertyKind::SpreadProperty(_)))
    };
    let string_is_literal = |object: &ObjectExpression<'_>, key: &str| {
        config_parser::property_expr(object, key)
            .is_none_or(|value| config_parser::expression_to_string(value).is_some())
    };
    if has_spread(config) || !string_is_literal(config, "root") {
        return false;
    }
    let Some(test) = test else {
        return config_parser::property_expr(config, "test").is_none();
    };
    // An include in a variable can resolve in part, so only a literal string
    // or a literal array whose every entry the plugin read counts.
    let include_is_literal = config_parser::property_expr(test, "include").is_none_or(|value| {
        let read = config_parser::expression_to_string_or_array(value).len();
        match config_parser::array_expression(value) {
            Some(array) => array.elements.len() == read,
            None => {
                matches!(
                    value,
                    Expression::StringLiteral(_) | Expression::TemplateLiteral(_)
                ) && read == 1
            }
        }
    });
    !has_spread(test)
        && include_is_literal
        && string_is_literal(test, "root")
        && string_is_literal(test, "dir")
}

/// A Vitest include or exclude pattern as a glob relative to `config_dir`, with
/// its extglob groups.
/// `prefix` is the project directory relative to `config_dir`. An absolute
/// pattern outside `config_dir` matches no project file, so it gives `None`.
fn scoped_glob(prefix: &str, pattern: &str, config_dir: &Path) -> Option<String> {
    if pattern.starts_with('/') {
        let relative = Path::new(pattern).strip_prefix(config_dir).ok()?;
        return Some(vitest_extglob(&config_parser::path_to_config_string(
            relative,
        )));
    }
    let glob = vitest_extglob(pattern);
    if prefix.is_empty() {
        return Some(glob);
    }
    Some(format!("{prefix}/{glob}"))
}

/// Join a relative path to a directory and remove `.` and `..` segments. An
/// absolute `relative` replaces `dir`.
fn lexical_join(dir: &Path, relative: &str) -> PathBuf {
    let mut joined = dir.to_path_buf();
    for component in Path::new(relative).components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                joined.pop();
            }
            other => joined.push(other.as_os_str()),
        }
    }
    joined
}

/// What the `extends` value of an inline project merges into it.
enum ProjectBase {
    /// The declaring config. Vitest 5 merges it unless `extends` is `false`
    /// or a path. Vitest 4 merges it only with `extends: true`.
    DeclaringConfig,
    /// Nothing: `extends: false`.
    None,
    /// The config file at this path.
    File(PathBuf),
}

fn project_base(
    project: &ObjectExpression<'_>,
    config_path: &Path,
    jsx: JsxContext,
) -> ProjectBase {
    let Some(extends) = config_parser::property_expr(project, "extends") else {
        return if jsx.inherit_by_default {
            ProjectBase::DeclaringConfig
        } else {
            ProjectBase::None
        };
    };
    if let Expression::BooleanLiteral(value) = extends {
        return if value.value {
            ProjectBase::DeclaringConfig
        } else {
            ProjectBase::None
        };
    }
    let (Some(path), Some(config_dir)) = (
        config_parser::expression_to_string(extends),
        config_path.parent(),
    ) else {
        return ProjectBase::DeclaringConfig;
    };
    let path = lexical_join(config_dir, &path);
    // A path to the declaring config is the same as `extends: true`.
    if path == lexical_join(config_dir, &config_path.to_string_lossy()) {
        return ProjectBase::DeclaringConfig;
    }
    ProjectBase::File(path)
}

/// The scope of each test project that a config declares, and the config
/// files that inline projects extend.
///
/// Without `test.projects`, the config itself is the one test project. With
/// it, each inline project merges the declaring config into its own values,
/// as Vitest 5 does, unless `extends` is `false` or a path. On Vitest 4, a
/// project merges it only with `extends: true`. A path names a config file
/// that the project merges instead. A string entry names a project config
/// file, which the plugin reads on its own. An extended file outside
/// `project_root` is not read, so the project keeps only its own values.
fn collect_project_scopes<'a>(
    program: &'a Program<'a>,
    configs: &[&'a ObjectExpression<'a>],
    config_path: &Path,
    project_root: &Path,
    jsx: JsxContext,
) -> (Vec<ProjectScope>, Vec<PathBuf>) {
    let Some(root_scope) = merged_scope(configs) else {
        return (Vec::new(), Vec::new());
    };
    let Some(projects) = declared_projects(configs) else {
        return (vec![root_scope], Vec::new());
    };
    let mut scopes = Vec::new();
    let mut extended_files = Vec::new();
    for element in projects
        .into_iter()
        .filter_map(|element| element.as_expression())
    {
        let Some((objects, merged)) = config_parser::array_element_objects(program, element) else {
            continue;
        };
        // A merged project can name an imported or computed base that the
        // plugin cannot read, so its scope is never complete.
        let Some(own) = merged_scope(&objects).map(|own| ProjectScope {
            complete: own.complete && !merged,
            ..own
        }) else {
            continue;
        };
        let extends_from = objects
            .iter()
            .rev()
            .find(|object| config_parser::property_expr(object, "extends").is_some())
            .or_else(|| objects.last());
        let Some(extends_from) = extends_from else {
            continue;
        };
        let scope = match project_base(extends_from, config_path, jsx) {
            ProjectBase::DeclaringConfig => own.over(&root_scope),
            ProjectBase::None => own,
            ProjectBase::File(path) if !config_parser::is_inside_root(&path, project_root) => {
                ProjectScope {
                    complete: false,
                    ..own
                }
            }
            ProjectBase::File(path) => match read_config_scope(project_root, &path) {
                Some(base) => {
                    extended_files.push(path);
                    own.over(&base)
                }
                None => ProjectScope {
                    complete: false,
                    ..own
                },
            },
        };
        scopes.push(scope);
    }
    (scopes, extended_files)
}

/// The scope of the configs that Vite merges, in merge order: each config
/// applies over the configs before it. `None` when `configs` is empty.
fn merged_scope(configs: &[&ObjectExpression<'_>]) -> Option<ProjectScope> {
    configs
        .iter()
        .map(|config| ProjectScope::read(config))
        .reduce(|base, next| next.over(&base))
}

/// The elements of `test.projects` across the configs that Vite merges.
/// Vite concatenates the lists. `None` when no config sets the list.
fn declared_projects<'a>(
    configs: &[&'a ObjectExpression<'a>],
) -> Option<Vec<&'a ArrayExpressionElement<'a>>> {
    let mut found = false;
    let mut elements = Vec::new();
    for config in configs {
        let Some(projects) = config_parser::property_object(config, "test")
            .and_then(|test| config_parser::property_expr(test, "projects"))
            .and_then(config_parser::array_expression)
        else {
            continue;
        };
        found = true;
        elements.extend(projects.elements.iter());
    }
    found.then_some(elements)
}

/// Read the scope of the config file that an inline project extends. A Vite
/// config has no top-level `extends`, so one level is enough.
fn read_config_scope(project_root: &Path, path: &Path) -> Option<ProjectScope> {
    let source = crate::discover::project_read::read_project_file(project_root, path)?;
    config_parser::ParsedConfigAst::with(&source, path, |ast| {
        ast.read(|program| config_parser::find_config_object(program).map(ProjectScope::read))
    })
}

/// Record the JSX runtime of each test project that the config declares,
/// with the files that the project transforms.
///
/// A relative import source gives a graph edge rule. A package import source
/// credits the package. A config without an import source gives a `react`
/// credit rule, which the analysis applies only when a matching file has
/// JSX.
fn add_vitest_jsx_import_sources(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    project_root: &Path,
    jsx: JsxContext,
) {
    let config_path = ast.path;
    let Some(config_dir) = config_path.parent() else {
        return;
    };
    let Some((scopes, extended_files)) = ast.read(|program| {
        let configs = config_parser::find_merged_config_objects(program);
        (!configs.is_empty())
            .then(|| collect_project_scopes(program, &configs, config_path, project_root, jsx))
    }) else {
        return;
    };
    for path in extended_files {
        if !result.setup_files.contains(&path) {
            result.setup_files.push(path);
        }
    }
    for scope in scopes {
        let Some(groups) = scope.glob_groups(config_dir) else {
            continue;
        };
        let rules = |source: &str| -> Vec<JsxImportSourceRule> {
            groups
                .iter()
                .map(|(include, exclude)| JsxImportSourceRule {
                    source: source.to_string(),
                    config_dir: config_dir.to_path_buf(),
                    include: include.clone(),
                    exclude: exclude.clone(),
                })
                .collect()
        };
        match scope.jsx.runtime() {
            JsxRuntime::None => {}
            JsxRuntime::Default => {
                result.jsx_package_credits.extend(
                    rules(DEFAULT_JSX_IMPORT_SOURCE).into_iter().map(|rule| {
                        super::registry::JsxPackageCreditRule {
                            rule,
                            plugin: "vitest".to_string(),
                            config_path: config_path.to_path_buf(),
                        }
                    }),
                );
            }
            // A package runtime has no project file to reach, so it only
            // credits the package. A graph edge from test files alone would
            // also make a runtime dependency of the app look test-only.
            JsxRuntime::Source(source) if !is_path_source(&source) => result
                .referenced_dependencies
                .push(crate::resolve::extract_package_name(&source)),
            JsxRuntime::Source(source) => result.jsx_import_sources.extend(rules(&source)),
        }
    }
}

/// Read the project config files that `test.projects` names by path or by
/// glob.
///
/// Vitest loads such a file as a project config with its own root, and no
/// import shows that use. The config patterns already find a file with a
/// standard name, such as `vitest.config.ts`. A file with another name, such
/// as `vitest.e2e.config.ts` or `vitest.config.browser.mts`, is read here:
/// the file is credited, its JSX rules apply, and its include globs, setup
/// files and module options count below its own directory, which is the root
/// of that project. Vitest resolves an entry from its root, `vitest_root`. A
/// glob entry is expanded on disk. A file that two entries name is read one
/// time. A file outside the project root is not read.
fn add_vitest_project_config_files(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    (root, project_root): (&Path, &Path),
    vitest_root: &Path,
    jsx: JsxContext,
) {
    if !ast.source.contains("projects") {
        return;
    }
    let entries = ast.string_or_array(&["test", "projects"]);
    let excluded = excluded_project_globs(&entries);
    let mut seen = rustc_hash::FxHashSet::default();
    for entry in entries.iter().filter(|entry| !entry.starts_with('!')) {
        for path in project_config_paths(entry, vitest_root, project_root, &excluded) {
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if !is_vitest_config_name(name)
                || is_discovered_config_name(name)
                || !seen.insert(path.clone())
            {
                continue;
            }
            let Some(project_source) =
                crate::discover::project_read::read_project_file(project_root, &path)
            else {
                continue;
            };
            config_parser::ParsedConfigAst::with(&project_source, &path, |project| {
                add_vitest_jsx_import_sources(result, project, project_root, jsx);
                add_project_file_includes(result, project, root);
                add_project_file_packages(result, project, root);
            });
            if !result.setup_files.contains(&path) {
                result.setup_files.push(path);
            }
        }
    }
}

/// Register the include globs and the setup files of a project config file.
/// Vitest uses the directory of the file as the project root. A project
/// without `test.include` runs the default include below its directory.
fn add_project_file_includes(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
) {
    let path = ast.path;
    let Some(project_dir) = path.parent() else {
        return;
    };
    let dirs = VitestDirs::read(ast, project_dir);
    if let Some(includes) = push_config_includes(
        result,
        ast,
        root,
        (&dirs, &typecheck::TypecheckSwitch::Config),
    ) && includes.is_empty()
    {
        push_vitest_include_entries(result, &[VITEST_DEFAULT_INCLUDE], &includes.prefix, root);
    }
    add_vitest_setup_files(result, ast, &dirs.root, project_dir);
}

/// Credit the packages and the local modules that the options of a project
/// config file name. Discovery reads a file with a standard name as a config
/// of its own, and credits the same options there.
fn add_project_file_packages(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
) {
    let Some(project_dir) = ast.path.parent() else {
        return;
    };
    let dirs = VitestDirs::read(ast, project_dir);
    result
        .referenced_dependencies
        .extend(ast.vite_plugin_option_dependencies());
    add_vitest_environment_dependency(result, ast);
    module_options::credit_module_options(result, ast, root, &dirs.root);
    add_vitest_typecheck_dependency(result, ast);
    add_vitest_browser_dependency(result, ast);
}

/// The negated globs of a `test.projects` list, such as `!packages/old/**`.
fn excluded_project_globs(entries: &[String]) -> Vec<globset::GlobMatcher> {
    entries
        .iter()
        .filter_map(|entry| entry.strip_prefix('!'))
        .filter_map(|glob| fallow_config::compile_path_glob(relative_project_entry(glob)).ok())
        .map(|glob| glob.compile_matcher())
        .collect()
}

/// A `test.projects` entry relative to the Vitest root. Vitest replaces
/// `<rootDir>` with that root.
fn relative_project_entry(entry: &str) -> &str {
    let entry = entry
        .strip_prefix("<rootDir>")
        .map_or(entry, |rest| rest.trim_start_matches('/'));
    entry.strip_prefix("./").unwrap_or(entry)
}

/// The files that one `test.projects` string entry names. A plain path gives
/// itself. A glob gives the files that match it, without `node_modules` and
/// without the paths that a glob of `excluded` matches. The glob walk does not enter `node_modules`, `.git`, or a gitignored path. A
/// path outside `project_root` gives nothing, because the config comes from
/// the analyzed repository.
fn project_config_paths(
    entry: &str,
    vitest_root: &Path,
    project_root: &Path,
    excluded: &[globset::GlobMatcher],
) -> Vec<PathBuf> {
    // A glob that starts with `**` walks the whole source tree on each run.
    // Vitest configs name project directories, so such an entry is not
    // followed.
    let relative = relative_project_entry(entry);
    if relative.starts_with("**") {
        return Vec::new();
    }
    if !relative.contains(['*', '?', '[', '{']) {
        let path = lexical_join(vitest_root, relative);
        return if config_parser::is_inside_root(&path, project_root) {
            vec![path]
        } else {
            Vec::new()
        };
    }
    if !config_parser::glob_base_is_inside_root(vitest_root, relative, project_root) {
        return Vec::new();
    }
    super::project_glob::expand(vitest_root, relative, project_root)
        .paths
        .into_iter()
        .filter(|path| {
            crate::discover::project_read::is_probed_file_if_cached(path)
                && config_parser::is_inside_root(path, project_root)
                && !super::project_glob::is_in_node_modules(path, project_root)
        })
        .map(|path| config_parser::lexical_normalize(&path))
        .filter(|path| {
            let relative = path.strip_prefix(vitest_root).unwrap_or(path);
            !relative
                .ancestors()
                .any(|path| excluded.iter().any(|glob| glob.is_match(path)))
        })
        .take(MAX_PROJECT_GLOB_CONFIGS)
        .collect()
}

/// Whether a file name matches the Vitest project config pattern
/// `vite(st)(.<name>).config.<ext>`.
fn is_vitest_config_name(name: &str) -> bool {
    let Some(rest) = name
        .strip_prefix("vitest.")
        .or_else(|| name.strip_prefix("vite."))
    else {
        return false;
    };
    if rest.starts_with("config.") {
        return true;
    }
    rest.split_once(".config.").is_some_and(|(middle, _)| {
        !middle.is_empty()
            && middle
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    })
}

/// Whether a JSX import source or a reporter names a path, not a package.
fn is_path_source(source: &str) -> bool {
    source.starts_with('.') || source.starts_with('/')
}

/// A Vitest include or exclude pattern in the extglob syntax that
/// [`fallow_config::extglob`] rewrites.
///
/// Vitest matches globs with picomatch, which also reads a plain `(a|b)`
/// group as one of its alternatives. This function marks each plain group
/// as the equivalent `@(a|b)` group, so `(*.)+(spec|test)` becomes
/// `@(*.)+(spec|test)`. It also removes a leading `./`.
fn vitest_extglob(pattern: &str) -> String {
    let pattern = pattern.strip_prefix("./").unwrap_or(pattern);
    let mut out = String::with_capacity(pattern.len() + 2);
    let mut previous = None;
    let mut escaped = false;
    for character in pattern.chars() {
        if character == '(' && !escaped && !matches!(previous, Some('@' | '?' | '+' | '*' | '!')) {
            out.push('@');
        }
        escaped = character == '\\' && !escaped;
        previous = Some(character);
        out.push(character);
    }
    out
}

/// Resolve an inline project's Vitest root (`test.root`, else `root`) against
/// the declaring config's Vitest root. A project from `mergeConfig(...)` has
/// one object for each argument. The last object that sets the key wins, as
/// in Vite `mergeConfig`.
fn inline_project_root(project: &[&ObjectExpression<'_>], vitest_root: &Path) -> PathBuf {
    let read = |path: &[&str]| {
        project
            .iter()
            .rev()
            .find_map(|object| config_parser::object_nested_string(object, path))
    };
    read(&["test", "root"])
        .or_else(|| read(&["root"]))
        .map_or_else(
            || vitest_root.to_path_buf(),
            |dir| lexical_join(vitest_root, &dir),
        )
}

/// A `setupFiles` or `globalSetup` value and the path that it has as a file.
struct SetupEntry {
    value: String,
    path: PathBuf,
}

/// Extract `test.<key>` and inline `test.projects[*].test.<key>` entries,
/// resolving each inline project against its own `root` or `test.root`.
fn root_and_project_entries(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    vitest_root: &Path,
    key: &str,
) -> Vec<SetupEntry> {
    if !ast.source.contains(key) {
        return Vec::new();
    }
    let entry = |root: &Path, value: String| SetupEntry {
        path: test_file_path(ast, root, &value),
        value,
    };
    let mut entries: Vec<SetupEntry> = ast
        .string_or_array(&["test", key])
        .into_iter()
        .map(|value| entry(vitest_root, value))
        .collect();
    if ast.source.contains("projects") {
        ast.visit_config_array_objects(&["test", "projects"], |project, program| {
            let project_root = inline_project_root(project, vitest_root);
            let files = merged_project_list(project, &["test", key], program);
            entries.extend(files.into_iter().map(|value| entry(&project_root, value)));
        });
    }
    entries
}

/// The module whose helpers give Vitest the Vite config of a Nuxt project.
const NUXT_TEST_CONFIG_MODULE: &str = "@nuxt/test-utils/config";

/// The first `@nuxt/test-utils` version that removes the Vite root of Nuxt.
const NUXT_TEST_UTILS_WITHOUT_ROOT: (u64, u64) = (3, 22);

/// The path of a setup file, relative to the Vitest root `root`. The Vite
/// root of a Nuxt project is its `srcDir`. `@nuxt/test-utils` before 3.22
/// keeps that root, and later versions remove it. The installed version
/// decides which directory goes first. The other directory counts when the
/// first one does not hold the file, because the version can be unknown.
fn test_file_path(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
    file: &str,
) -> PathBuf {
    let path = lexical_join(root, file);
    if !ast.source.contains(NUXT_TEST_CONFIG_MODULE) {
        return path;
    }
    let in_src_dir = lexical_join(&super::nuxt::layers::project_src_dir(root), file);
    let keeps_src_dir =
        installed_nuxt_test_utils(root).is_some_and(|v| v < NUXT_TEST_UTILS_WITHOUT_ROOT);
    let candidates = if keeps_src_dir {
        [&in_src_dir, &path]
    } else {
        [&path, &in_src_dir]
    };
    candidates
        .into_iter()
        .find(|file| crate::discover::project_read::is_probed_project_file(root, file))
        .unwrap_or(&path)
        .clone()
}

/// The major and minor of the `@nuxt/test-utils` that a package in `root`
/// loads. The search stays inside the project scope.
fn installed_nuxt_test_utils(root: &Path) -> Option<(u64, u64)> {
    let root = dunce::canonicalize(root).ok()?;
    let scope = fallow_config::project_scope_base(&root);
    let version = root
        .ancestors()
        .take_while(|dir| dir.starts_with(&scope))
        .find_map(|dir| installed_version(&scope, dir, "@nuxt/test-utils"))?;
    let mut parts = version.split('.').map(|part| part.parse().ok());
    Some((parts.next()??, parts.next()??))
}

/// The values at `path` across the objects of one project, as Vite
/// `mergeConfig` merges them. A list on either side concatenates. A later
/// single string replaces an earlier single string. A value that the plugin
/// cannot read counts as a list, so no earlier value is dropped.
fn merged_project_list(
    project: &[&ObjectExpression<'_>],
    path: &[&str],
    program: &Program<'_>,
) -> Vec<String> {
    let mut values = Vec::new();
    let mut is_list = false;
    for object in project {
        let Some(value) = config_parser::get_nested_expression(object, path) else {
            continue;
        };
        let single = matches!(
            value.get_inner_expression(),
            Expression::StringLiteral(_) | Expression::TemplateLiteral(_)
        );
        if single && !is_list {
            values.clear();
        }
        is_list |= !single;
        values.extend(config_parser::object_nested_string_or_array(
            object, path, program,
        ));
    }
    values
}

/// The paths of [`root_and_project_entries`].
fn setup_paths(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    vitest_root: &Path,
    key: &str,
) -> Vec<PathBuf> {
    root_and_project_entries(ast, vitest_root, key)
        .into_iter()
        .map(|entry| entry.path)
        .collect()
}

/// Emit the Vite env file paths for one config or inline project object when
/// its `envDir` differs from `run_dir` or its `mode` differs from `"test"`.
fn collect_object_env_files(
    objects: &[&ObjectExpression<'_>],
    project_root: &Path,
    run_dir: &Path,
    out: &mut Vec<PathBuf>,
) {
    // Vite `mergeConfig` takes each single value from the last object that
    // sets it.
    let last = |key: &str| {
        objects
            .iter()
            .rev()
            .find(|obj| config_parser::property_expr(obj, key).is_some())
    };
    let env_dir_obj = last("envDir");
    if env_dir_obj.is_some_and(|obj| config_parser::object_nested_is_disabled(obj, &["envDir"])) {
        return;
    }
    let env_dir = env_dir_obj
        .and_then(|obj| config_parser::object_nested_string(obj, &["envDir"]))
        .map_or_else(
            || project_root.to_path_buf(),
            |dir| lexical_join(project_root, &dir),
        );
    let mode = last("mode").and_then(|obj| config_parser::object_nested_string(obj, &["mode"]));
    let custom_mode = mode.as_deref().filter(|m| !m.is_empty() && *m != "test");
    if env_dir == run_dir && custom_mode.is_none() {
        return;
    }
    if env_dir != run_dir {
        for name in [".env", ".env.local", ".env.test", ".env.test.local"] {
            out.push(env_dir.join(name));
        }
    }
    if let Some(m) = custom_mode {
        out.push(env_dir.join(format!(".env.{m}")));
        out.push(env_dir.join(format!(".env.{m}.local")));
    }
}

/// Extract `test.setupFiles` paths from a Vitest or Vite config file, resolved
/// against its Vitest root (and each inline project's own root).
#[must_use]
pub(super) fn extract_vitest_setup_files(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    run_dir: &Path,
) -> Vec<PathBuf> {
    let dirs = VitestDirs::read(ast, run_dir);
    setup_paths(ast, &dirs.root, "setupFiles")
}

/// Extract `test.globalSetup` paths from a Vitest or Vite config file, resolved
/// against its Vitest root (and each inline project's own root).
#[must_use]
pub(super) fn extract_vitest_global_setup_files(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    run_dir: &Path,
) -> Vec<PathBuf> {
    let dirs = VitestDirs::read(ast, run_dir);
    setup_paths(ast, &dirs.root, "globalSetup")
}

/// Extract non-default Vite `.env*` file paths configured by `envDir`, `root`,
/// `test.root`, or `mode` in a Vitest or Vite config file (including inline
/// `test.projects`). Default root `.env`, `.env.local`, `.env.test`, and
/// `.env.test.local` are always hashed separately.
#[must_use]
pub(super) fn extract_vitest_env_files(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    run_dir: &Path,
) -> Vec<PathBuf> {
    let dirs = VitestDirs::read(ast, run_dir);
    let mut files = Vec::new();
    ast.visit_config_objects(|obj, _| {
        collect_object_env_files(&[obj], &dirs.root, run_dir, &mut files);
    });
    if ast.source.contains("projects") {
        ast.visit_config_array_objects(&["test", "projects"], |project, _| {
            let project_root = inline_project_root(project, &dirs.root);
            collect_object_env_files(project, &project_root, run_dir, &mut files);
        });
    }
    files
}

/// Register `setupFiles` and `globalSetup` relative to the Vitest root of
/// the config. Vitest loads a value such as `fake-indexeddb/auto` from a
/// package, so the package is credited when no project file has that path.
fn add_vitest_setup_files(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    vitest_root: &Path,
    run_dir: &Path,
) {
    for key in ["setupFiles", "globalSetup"] {
        for SetupEntry { value, path } in root_and_project_entries(ast, vitest_root, key) {
            if config_parser::is_package_specifier(&value)
                && !is_setup_file(&path, run_dir, ast.path)
            {
                result
                    .referenced_dependencies
                    .push(crate::resolve::extract_package_name(&value));
            }
            result.setup_files.push(path);
        }
    }
}

/// Whether `path`, a setup value of a Vitest run in `run_dir`, is a file of the
/// project.
///
/// Each workspace also reads the config of the project root, and a script can
/// run Vitest in a directory above the config. So the file can also be below
/// the config directory or a directory above it.
fn is_setup_file(path: &Path, run_dir: &Path, config_path: &Path) -> bool {
    use crate::discover::project_read::{config_project_root, probed_exists_if_cached};

    if probed_exists_if_cached(path) {
        return true;
    }
    let (Ok(relative), Some(config_dir)) = (path.strip_prefix(run_dir), config_path.parent())
    else {
        return false;
    };
    let project_root = config_project_root(config_dir);
    config_dir
        .ancestors()
        .take_while(|dir| dir.starts_with(&project_root))
        .any(|dir| dir != run_dir && probed_exists_if_cached(&dir.join(relative)))
}

fn add_vitest_environment_dependency(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
) {
    if !ast.source.contains("environment") || !ast.source.contains("test") {
        return;
    }
    let path = &["test", "environment"];
    if let Some(env) = ast.string(path) {
        credit_environment(result, env, EnvironmentScope::Root);
    }
    if ast.source.contains("projects") {
        ast.visit_config_array_objects(&["test", "projects"], |project, _| {
            // Vite skips nullish overrides. A dynamic value can be undefined,
            // so keep the last literal that the project can still use.
            if let Some(env) = project
                .iter()
                .rev()
                .filter_map(|object| config_parser::get_nested_expression(object, path))
                .find_map(|value| config_parser::expression_to_string(value.get_inner_expression()))
            {
                credit_environment(result, env, EnvironmentScope::Inline);
            }
        });
    }
}

#[derive(Clone, Copy)]
enum EnvironmentScope {
    Root,
    Inline,
}

fn credit_environment(result: &mut PluginResult, env: String, scope: EnvironmentScope) {
    match env.as_str() {
        "node" => {}
        path if is_path_source(path) => {}
        "jsdom" | "happy-dom" => {
            result.referenced_dependencies.push(env.clone());
            super::credit_environment_optional_peers(&env, result);
        }
        _ => {
            // A built-in vitest environment names no installable package: there
            // is no `vitest-environment-<value>` package, and the bare name may
            // belong to an unrelated one, so crediting either exempts the wrong
            // dependency while leaving the peer vitest actually loads
            // unreported. The catalogue rows carry that peer instead.
            let credited = super::credit_config_value(
                super::config_value_credits::CreditSurface::VitestBuiltinEnvironment,
                &env,
                result,
            );
            if !credited {
                result
                    .referenced_dependencies
                    .push(format!("vitest-environment-{env}"));
                // Preserve the root reader's bare-name fallback. An inline
                // environment loads the prefixed package alone.
                if matches!(scope, EnvironmentScope::Root) {
                    result.referenced_dependencies.push(env);
                }
            }
        }
    }
}

fn add_vitest_reporter_dependencies(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
    vitest_root: &Path,
) {
    if !ast.source.contains("reporters") || !ast.source.contains("test") {
        return;
    }
    let reporters = ast.nested_shallow_strings(&["test"], "reporters");
    for reporter in &reporters {
        if BUILTIN_REPORTERS.contains(&reporter.as_str()) {
            continue;
        }
        // Vitest imports a reporter path as a module, so the file is used.
        if is_path_source(reporter) {
            let path = lexical_join(vitest_root, reporter);
            if path.starts_with(root) && !result.setup_files.contains(&path) {
                result.setup_files.push(path);
            }
            continue;
        }
        let dep = crate::resolve::extract_package_name(reporter);
        result.referenced_dependencies.push(dep);
    }
}

fn add_vitest_coverage_dependency(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
) {
    if !ast.source.contains("coverage") || !ast.source.contains("provider") {
        return;
    }
    if let Some(provider) = ast.string(&["test", "coverage", "provider"])
        && !matches!(provider.as_str(), "v8" | "istanbul")
    {
        result
            .referenced_dependencies
            .push(format!("@vitest/coverage-{provider}"));
        result.referenced_dependencies.push(provider);
    }
}

fn add_vitest_typecheck_dependency(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
) {
    if !ast.source.contains("typecheck") || !ast.source.contains("checker") {
        return;
    }
    if let Some(checker) = ast.string(&["test", "typecheck", "checker"])
        && !matches!(checker.as_str(), "tsc")
    {
        result.referenced_dependencies.push(checker);
    }
}

fn add_vitest_browser_dependency(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
) {
    if !ast.source.contains("browser") || !ast.source.contains("provider") {
        return;
    }
    if let Some(provider) = ast.string(&["test", "browser", "provider"])
        && !matches!(provider.as_str(), "preview")
    {
        result
            .referenced_dependencies
            .push("@vitest/browser".to_string());
        result.referenced_dependencies.push(provider);
    }
}

mod module_options;
mod reexport;
mod script_flags;
mod typecheck;

#[cfg(test)]
mod setup_tests;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod typecheck_tests;
