//! The files around the tests that can affect any test: lockfiles,
//! manifests, runner configs, setup files and their imports, `.env` files,
//! and source files whose imports the graph cannot follow. A change to one
//! of them sets `full_run_required`.

use std::path::{Path, PathBuf};

use fallow_graph::graph::ModuleGraph;
use fallow_output::FullRunReason;
use fallow_types::discover::{EntryPoint, EntryPointSource, FileId};
use oxc_ast::ast::{Argument, CallExpression, Expression, ImportExpression};
use oxc_ast_visit::{Visit, walk};
use rustc_hash::FxHashMap;

/// File names of package manager lockfiles.
const LOCKFILE_NAMES: &[&str] = &[
    "package-lock.json",
    "npm-shrinkwrap.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "bun.lock",
    "bun.lockb",
];

/// File-name stems of test runner and bundler configs. A file whose name is
/// one of these stems followed by an extension is a runner config.
const RUNNER_CONFIG_STEMS: &[&str] = &[
    "vitest.config",
    "vitest.workspace",
    "vitest.projects",
    "vite.config",
    "jest.config",
    "babel.config",
    "ava.config",
    ".mocharc",
];

/// Exact file names of runner configs.
const RUNNER_CONFIG_NAMES: &[&str] = &[
    "bunfig.toml",
    ".babelrc",
    ".swcrc",
    "node.config.json",
    ".mocharc",
];

/// Extensions of the source files that the module graph reads.
const SOURCE_EXTENSIONS: &[&str] = &[
    "js", "jsx", "mjs", "cjs", "ts", "tsx", "mts", "cts", "vue", "svelte", "astro",
];

/// Plugins of unit test runners. An entry point that one of them declares
/// and that is not a test file is a config or a setup file of the runner.
const RUNNER_PLUGINS: &[&str] = &[
    "ava", "bun", "jasmine", "jest", "mocha", "rstest", "tap", "vitest",
];

/// Plugins whose test entry points can be end-to-end specs.
const E2E_PLUGINS: &[&str] = &["cypress", "playwright", "webdriverio"];

/// Import specifiers of end-to-end frameworks. A spec of an end-to-end
/// plugin that imports one of them is an end-to-end spec.
const E2E_PACKAGES: &[&str] = &[
    "@playwright/test",
    "playwright/test",
    "playwright",
    "cypress",
    "@wdio/globals",
    "webdriverio",
];

/// Directory names of end-to-end specs. Cypress specs use globals, so their
/// directory names them.
const E2E_DIR_NAMES: &[&str] = &["e2e", "cypress", "playwright"];

/// The modules whose change can affect any test, with the reason of each.
pub(super) struct RunnerSupport {
    /// The reason of each module that a runner config, a setup file or a test
    /// alias loads, the config, the setup file or the alias target included.
    reasons: FxHashMap<FileId, FullRunReason>,
    /// The setup and preload files that a test runner loads, as absolute
    /// paths. A path can be in this list without being a module of the
    /// graph.
    setup_paths: Vec<PathBuf>,
    /// The source files that a test runner alias names, in the same form.
    alias_paths: Vec<PathBuf>,
}

/// The runner-named `files` as absolute paths.
fn runner_paths(root: &Path, files: &[PathBuf]) -> Vec<PathBuf> {
    files
        .iter()
        .map(|file| {
            normalize(&if file.is_absolute() {
                file.clone()
            } else {
                root.join(file)
            })
        })
        .collect()
}

impl RunnerSupport {
    /// Collect the runner configs, setup files and test alias files of the
    /// project and every module that they import.
    pub(super) fn collect(
        input: &super::AffectedTestsInput<'_>,
        ids_by_path: &FxHashMap<&Path, FileId>,
        entries: &super::RunnerEntries,
    ) -> Self {
        let graph = input.graph;
        let root = input.root;
        let mut setup_paths = runner_paths(root, input.setup_files);
        setup_paths.retain(|path| {
            !input
                .plugins
                .mocha_files()
                .iter()
                .any(|files| files.ordered.contains(path))
                || ids_by_path
                    .get(path.as_path())
                    .is_none_or(|id| !entries.tests.contains(id))
        });
        let alias_paths = runner_paths(root, input.test_alias_files);
        let mut setup_seeds: Vec<_> = entries.root_hooks.iter().copied().collect();
        let mut alias_seeds = Vec::new();
        let mut config_seeds = Vec::new();
        for module in graph.modules() {
            if matches_setup_path(&setup_paths, &module.path) {
                setup_seeds.push(module.file_id);
            } else if matches_setup_path(&alias_paths, &module.path) {
                alias_seeds.push(module.file_id);
            }
        }
        for entry in input.entry_points {
            let Some(&id) = ids_by_path.get(entry.path.as_path()) else {
                continue;
            };
            if !is_runner_entry(entry)
                || entries.tests.contains(&id)
                || entries.excluded.contains(&id)
                || has_test_marker(&entry.path)
                || !graph.importers_of(id).is_empty()
            {
                continue;
            }
            // The runner config names an alias target itself. That is better
            // evidence than a path such as `test/mock-config.ts`.
            if alias_seeds.contains(&id) {
                continue;
            }
            if is_config_path(entry.path.strip_prefix(root).unwrap_or(&entry.path)) {
                config_seeds.push(id);
            } else {
                setup_seeds.push(id);
            }
        }
        let mut reasons = FxHashMap::default();
        for (seeds, reason) in [
            (config_seeds, FullRunReason::RunnerConfig),
            (setup_seeds, FullRunReason::SetupFile),
            (alias_seeds, FullRunReason::TestAlias),
        ] {
            for id in import_closure(graph, &seeds) {
                reasons.entry(id).or_insert(reason);
            }
        }
        Self {
            reasons,
            setup_paths,
            alias_paths,
        }
    }

    /// True when `id` is a config, a setup file or an alias target of a test
    /// runner, or a module that one of them imports.
    pub(super) fn covers(&self, id: FileId) -> bool {
        self.reasons.contains_key(&id)
    }
}

pub(super) fn has_test_marker(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| crate::runner_entry::has_test_file_marker(&name.to_ascii_lowercase()))
}

/// A runner or a test script can name tests, setup files and configs.
pub(super) fn is_runner_entry(entry: &EntryPoint) -> bool {
    match &entry.source {
        EntryPointSource::Plugin { name } => RUNNER_PLUGINS.contains(&name.as_str()),
        EntryPointSource::PackageJsonScript { script } => script.contains("test"),
        _ => false,
    }
}

/// The modules that `seeds` import, directly or through other modules, the
/// seeds included.
fn import_closure(graph: &ModuleGraph, seeds: &[FileId]) -> Vec<FileId> {
    let capacity = graph.modules().len();
    let mut visited = vec![false; capacity];
    let mut reached = Vec::new();
    let mut stack: Vec<FileId> = seeds.to_vec();
    while let Some(current) = stack.pop() {
        let Some(seen) = visited.get_mut(current.0 as usize) else {
            continue;
        };
        if std::mem::replace(seen, true) {
            continue;
        }
        reached.push(current);
        stack.extend(
            graph
                .outgoing_symbol_edges(current)
                .map(|(target, _)| target),
        );
    }
    reached
}

/// The input of [`full_run_reason`].
pub(super) struct ChangedFile<'a> {
    /// The absolute path of the changed file.
    pub path: &'a Path,
    /// The module of the changed file, when the graph has it.
    pub module: Option<FileId>,
    /// True when the file has an import that does not resolve.
    pub unresolved_import: bool,
}

/// Why a changed file requires the full suite, if it does.
pub(super) fn full_run_reason(
    input: &super::AffectedTestsInput<'_>,
    support: &RunnerSupport,
    changed: &ChangedFile<'_>,
) -> Option<FullRunReason> {
    let path = changed.path;
    let name = path.file_name()?.to_str()?;
    let lower = name.to_ascii_lowercase();
    if LOCKFILE_NAMES.contains(&lower.as_str()) {
        return Some(FullRunReason::Lockfile);
    }
    if lower == "package.json" {
        return Some(FullRunReason::PackageManifest);
    }
    if lower == ".env" || lower.starts_with(".env.") {
        return Some(FullRunReason::EnvFile);
    }
    if is_runner_config_name(&lower) {
        return Some(FullRunReason::RunnerConfig);
    }
    if let Some(&reason) = changed.module.and_then(|id| support.reasons.get(&id)) {
        return Some(reason);
    }
    if matches_setup_path(&support.setup_paths, path) {
        return Some(FullRunReason::SetupFile);
    }
    if matches_setup_path(&support.alias_paths, path) {
        return Some(FullRunReason::TestAlias);
    }
    if is_source_path(path) && !path.exists() {
        return Some(FullRunReason::DeletedSource);
    }
    if changed.unresolved_import
        || has_computed_module_load(input.root, path, input.max_file_size_bytes)
    {
        return Some(FullRunReason::UnresolvedImport);
    }
    None
}

fn is_source_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| SOURCE_EXTENSIONS.contains(&extension))
}

fn is_runner_config_name(lower: &str) -> bool {
    if RUNNER_CONFIG_NAMES.contains(&lower) {
        return true;
    }
    if lower.starts_with("tsconfig")
        && Path::new(lower)
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
    {
        return true;
    }
    RUNNER_CONFIG_STEMS.iter().any(|stem| {
        lower
            .strip_prefix(stem)
            .is_some_and(|rest| rest.starts_with('.') && !rest[1..].contains('/'))
    })
}

/// True when the file name or a directory of the root-relative `path` names
/// a config, for example `vitest.unit.config.ts` or `configs/unit.ts`.
fn is_config_path(path: &Path) -> bool {
    path.components().any(|component| {
        component
            .as_os_str()
            .to_str()
            .is_some_and(|segment| segment.to_ascii_lowercase().contains("config"))
    })
}

/// True when `path` is a setup file of `setup_paths`. A setup file can be
/// listed without its extension.
fn matches_setup_path(setup_paths: &[PathBuf], path: &Path) -> bool {
    let without_extension = path.with_extension("");
    setup_paths.iter().any(|setup| {
        setup == path
            || *setup == without_extension
            || setup.with_extension("") == without_extension
    })
}

/// Remove `.` segments, so `root/./setup.ts` matches `root/setup.ts`.
fn normalize(path: &Path) -> PathBuf {
    path.components()
        .filter(|component| !matches!(component, std::path::Component::CurDir))
        .collect()
}

/// True when a spec of an end-to-end plugin is an end-to-end spec: it imports
/// an end-to-end framework, or a directory of its path names one. A plugin
/// such as Playwright can fall back to broad test patterns, and a unit test
/// that such a pattern matches stays a unit test.
pub(super) fn is_e2e_spec(
    entry_points: &[&EntryPoint],
    path: &Path,
    imports: Option<&[String]>,
) -> bool {
    let declared = entry_points.iter().any(|entry| {
        matches!(&entry.source, EntryPointSource::Plugin { name } if E2E_PLUGINS.contains(&name.as_str()))
    });
    if !declared {
        return false;
    }
    let in_e2e_dir = path.parent().is_some_and(|parent| {
        parent.components().any(|component| {
            component.as_os_str().to_str().is_some_and(|segment| {
                E2E_DIR_NAMES.contains(&segment.to_ascii_lowercase().as_str())
            })
        })
    });
    in_e2e_dir
        || imports.is_some_and(|imports| {
            imports
                .iter()
                .any(|source| E2E_PACKAGES.contains(&source.as_str()))
        })
}

/// True when the source file at `path` loads a module through `import()` or
/// `require()` with a computed specifier, such as `import(name)`. The graph
/// cannot follow such a load. A template literal and a string concatenation
/// are glob patterns of the graph, so they do not count.
fn has_computed_module_load(root: &Path, path: &Path, max_bytes: Option<u64>) -> bool {
    let Ok(source_type) = oxc_span::SourceType::from_path(path) else {
        return false;
    };
    // A refused file can hold any load, so the listing asks for a full run.
    let Ok(text) = crate::project_text::read_project_text(root, path, max_bytes) else {
        return true;
    };
    // A source that is too deep to parse safely, or that does not parse,
    // counts as computed, so the listing asks for a full run.
    crate::import_bindings::parse_program(&text, source_type, |program| {
        let mut finder = ComputedLoadFinder { found: false };
        finder.visit_program(program);
        finder.found
    })
    .unwrap_or(true)
}

struct ComputedLoadFinder {
    found: bool,
}

impl<'a> Visit<'a> for ComputedLoadFinder {
    fn visit_import_expression(&mut self, expression: &ImportExpression<'a>) {
        if is_computed_specifier(&expression.source) {
            self.found = true;
        }
        walk::walk_import_expression(self, expression);
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        let is_require =
            matches!(&call.callee, Expression::Identifier(callee) if callee.name == "require");
        if is_require
            && let Some(
                Argument::Identifier(_)
                | Argument::CallExpression(_)
                | Argument::StaticMemberExpression(_)
                | Argument::ComputedMemberExpression(_),
            ) = call.arguments.first()
        {
            self.found = true;
        }
        walk::walk_call_expression(self, call);
    }
}

fn is_computed_specifier(expression: &Expression<'_>) -> bool {
    matches!(
        expression,
        Expression::Identifier(_)
            | Expression::CallExpression(_)
            | Expression::StaticMemberExpression(_)
            | Expression::ComputedMemberExpression(_)
            | Expression::ConditionalExpression(_)
            | Expression::LogicalExpression(_)
            | Expression::AwaitExpression(_)
    )
}

#[cfg(test)]
mod tests {
    use super::{has_computed_module_load, is_config_path, is_runner_config_name};
    use std::path::Path;

    #[test]
    fn runner_config_names() {
        for name in [
            "vitest.config.ts",
            "vitest.config.mts",
            "vite.config.js",
            "jest.config.cjs",
            "vitest.workspace.ts",
            "bunfig.toml",
            "tsconfig.json",
            "tsconfig.build.json",
            "node.config.json",
            ".mocharc.yml",
            "ava.config.mjs",
        ] {
            assert!(is_runner_config_name(name), "{name}");
        }
        for name in ["vitest.ts", "config.ts", "vite.configs", "tsconfig.ts"] {
            assert!(!is_runner_config_name(name), "{name}");
        }
        assert!(is_config_path(Path::new("configs/unit.ts")));
        assert!(!is_config_path(Path::new("test/setup.ts")));
    }

    #[test]
    fn computed_module_loads() {
        let dir = tempfile::tempdir().unwrap();
        let cases = [
            ("a.js", "export const f = (name) => import(name);", true),
            ("b.cjs", "const m = require(process.env.MOD);", true),
            ("c.js", "export const f = () => import('./x.js');", false),
            (
                "d.js",
                "export const f = (n) => import(`./pages/${n}.js`);",
                false,
            ),
            ("e.cjs", "const m = require('./x');", false),
        ];
        for (name, text, expected) in cases {
            let path = dir.path().join(name);
            std::fs::write(&path, text).unwrap();
            assert_eq!(
                has_computed_module_load(dir.path(), &path, None),
                expected,
                "{name}"
            );
        }
        // A file over the size limit is not read, so it asks for a full run.
        let plain = dir.path().join("limit.js");
        std::fs::write(&plain, "export {};").unwrap();
        for (limit, expected) in [(None, false), (Some(10), false), (Some(9), true)] {
            assert_eq!(
                has_computed_module_load(dir.path(), &plain, limit),
                expected,
                "{limit:?}"
            );
        }
        // A committed link can name a file that the listing does not read.
        #[cfg(unix)]
        {
            let link = dir.path().join("link.js");
            std::os::unix::fs::symlink("/dev/null", &link).unwrap();
            assert!(has_computed_module_load(dir.path(), &link, None));
        }
    }
}
