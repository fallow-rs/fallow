//! The files of a project that production mode leaves out.
//!
//! The `test-only-export` rule and the test importers of a production
//! `unused-export` finding use this one definition.

use std::path::PathBuf;
use std::sync::OnceLock;

use fallow_config::ResolvedConfig;
use fixedbitset::FixedBitSet;
use globset::GlobSet;
use rustc_hash::FxHashSet;

use crate::discover::{FileId, production_exclude_globs, test_file_patterns};
use crate::graph::{ModuleGraph, ModuleNode};

/// Decides which files of a graph without production mode are test-side.
///
/// A file is test-side when an entry point reaches it and one of these is
/// true:
///
/// - a production exclude pattern or a `production.ignore` glob matches its
///   root-relative path (test, story, fixture, bench and config files);
/// - no runtime entry point reaches it, as for a test helper below `src/`
///   that only tests import, or a file that only a support entry seeds.
///
/// An unreachable file is never test-side: an unused test helper is not an
/// importer.
///
/// [`Self::with_support_reach`] narrows both rules. The second rule applies
/// only to the files that no support entry reaches either. Production mode
/// analyzes most files that a support entry reaches, for example a source
/// file that a bundler config names, so the `test-only-export` rule treats
/// them as production code. The first rule leaves out the tooling-config
/// patterns (`*.config.*` and dot-prefixed files): a tool config such as
/// `vite.config.ts` runs in the production build, so it is not a test. The
/// config of a test runner, such as `vitest.config.ts`, stays test-side.
pub struct TestSideMatcher {
    root: PathBuf,
    excludes: Option<GlobSet>,
    support_reachable: Option<FixedBitSet>,
}

impl TestSideMatcher {
    /// Build the matcher for the project of `config`, in any mode. A file
    /// that only a support entry reaches is test-side.
    ///
    /// The test importers of a production finding use this rule. The
    /// export of such a finding is unused in production mode, so a file that
    /// production mode analyzes cannot import it.
    #[must_use]
    pub fn new(config: &ResolvedConfig) -> Self {
        Self {
            root: config.root.clone(),
            excludes: production_exclude_globs(config),
            support_reachable: None,
        }
    }

    /// Build the matcher for `graph`, where a file that a support entry
    /// reaches is not test-side unless a production exclude glob matches it.
    #[must_use]
    pub fn with_support_reach(config: &ResolvedConfig, graph: &ModuleGraph) -> Self {
        Self {
            root: config.root.clone(),
            excludes: test_side_globs(config),
            support_reachable: Some(graph.support_reachable()),
        }
    }

    /// Whether `node` is a test-side file. See [`TestSideMatcher`].
    #[must_use]
    pub fn is_test_side(&self, node: &ModuleNode) -> bool {
        if !node.is_reachable() {
            return false;
        }
        let support_reached = self
            .support_reachable
            .as_ref()
            .is_some_and(|reach| reach.contains(node.file_id.0 as usize));
        if !node.is_runtime_reachable() && !support_reached {
            return true;
        }
        self.matches_exclude(node)
    }

    /// Whether `node` counts as a test-side importer in the production safety
    /// scan.
    ///
    /// Returns `true` for every file that [`Self::is_test_side`] accepts, and
    /// also for unreachable files whose root-relative path matches a standalone
    /// test pattern (`*.test.*`, `*.spec.*`, `__tests__/**`, and related test
    /// patterns). A project that runs `node --test` without a test script,
    /// runner dependency, or runner config does not seed those files as entry
    /// points, so the production safety scan still protects exports they import
    /// without changing reachability for other analyses.
    #[must_use]
    pub fn is_production_test_importer(&self, node: &ModuleNode) -> bool {
        self.is_test_side(node) || self.matches_unseeded_test_file(node)
    }

    fn matches_exclude(&self, node: &ModuleNode) -> bool {
        let relative = node.path.strip_prefix(&self.root).unwrap_or(&node.path);
        self.excludes
            .as_ref()
            .is_some_and(|excludes| excludes.is_match(relative))
    }

    fn matches_unseeded_test_file(&self, node: &ModuleNode) -> bool {
        let relative = node.path.strip_prefix(&self.root).unwrap_or(&node.path);
        unseeded_test_file_globs().is_some_and(|globs| globs.is_match(relative))
    }
}

/// Standalone test file patterns that count as production test importers even
/// when no test runner plugin seeds them as entry points.
///
/// Generic helper directories such as `test/` and `tests/` are omitted so
/// unreachable helper files do not keep dead exports alive.
const UNSEEDED_TEST_FILE_PATTERNS: &[&str] = &[
    "**/*.test.*",
    "**/*.spec.*",
    "**/*.e2e.*",
    "**/*.e2e-spec.*",
    "**/*.bench.*",
    "**/__tests__/**",
    "**/test-d/**",
];

fn unseeded_test_file_globs() -> Option<&'static GlobSet> {
    static GLOBS: OnceLock<Option<GlobSet>> = OnceLock::new();
    GLOBS
        .get_or_init(|| {
            let mut builder = globset::GlobSetBuilder::new();
            for pattern in UNSEEDED_TEST_FILE_PATTERNS {
                if let Ok(glob) = globset::GlobBuilder::new(pattern)
                    .literal_separator(true)
                    .build()
                {
                    builder.add(glob);
                }
            }
            builder.build().ok()
        })
        .as_ref()
}

/// The config files of test runners. Only a test run reads them, so an
/// import from one is a test-side use, unlike an import from a build config.
const TEST_RUNNER_CONFIG_PATTERNS: &[&str] = &[
    "**/vitest.*",
    "**/jest.config.*",
    "**/jest.setup.*",
    "**/playwright.config.*",
    "**/playwright-ct.config.*",
    "**/cypress.config.*",
    "**/.mocharc.*",
    "**/karma.conf.*",
    "**/ava.config.*",
    "**/wdio.conf.*",
];

/// The test, story, fixture and benchmark patterns, the test runner config
/// patterns and the `production.ignore` globs. A pattern that does not
/// compile is left out.
fn test_side_globs(config: &ResolvedConfig) -> Option<GlobSet> {
    let mut builder = globset::GlobSetBuilder::new();
    let built_in = test_file_patterns()
        .chain(TEST_RUNNER_CONFIG_PATTERNS.iter().copied())
        .map(str::to_owned);
    for pattern in built_in.chain(config.production_ignore.iter().cloned()) {
        if let Ok(glob) = globset::GlobBuilder::new(&pattern)
            .literal_separator(true)
            .build()
        {
            builder.add(glob);
        }
    }
    builder.build().ok()
}

/// The test-side files of `graph` for the `test-only-export` rule. See
/// [`TestSideMatcher::with_support_reach`].
pub(crate) fn test_side_files(graph: &ModuleGraph, config: &ResolvedConfig) -> FxHashSet<FileId> {
    let matcher = TestSideMatcher::with_support_reach(config, graph);
    graph
        .modules()
        .iter()
        .filter(|module| matcher.is_test_side(module))
        // TypeScript reads declaration and ambient script entries without a
        // runtime import. Only a test path or production.ignore makes such an
        // entry test-side.
        .filter(|module| {
            !config.test_only_exports.include_types
                || !module.is_entry_point()
                || (!crate::graph::is_declaration_file_path(&module.path)
                    && !graph.is_ambient_script_entry_point(module.file_id))
                || matcher.matches_exclude(module)
        })
        .map(|module| module.file_id)
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use fallow_config::{FallowConfig, OutputFormat};

    use super::{TestSideMatcher, UNSEEDED_TEST_FILE_PATTERNS};
    use crate::discover::{DiscoveredFile, EntryPoint, EntryPointSource, FileId};
    use crate::graph::ModuleGraph;
    use crate::resolve::ResolvedModule;
    use rustc_hash::FxHashSet;

    fn test_config(root: PathBuf) -> fallow_config::ResolvedConfig {
        FallowConfig::default().resolve(root, OutputFormat::Human, 1, true, true, None)
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "test file counts are small"
    )]
    fn build_graph(
        root: &std::path::Path,
        file_specs: &[(&str, Option<EntryPointSource>)],
    ) -> ModuleGraph {
        let files: Vec<DiscoveredFile> = file_specs
            .iter()
            .enumerate()
            .map(|(i, (rel, _))| DiscoveredFile {
                id: FileId(i as u32),
                path: root.join(rel),
                size_bytes: 0,
            })
            .collect();

        let entry_points: Vec<EntryPoint> = file_specs
            .iter()
            .filter_map(|(rel, source)| {
                source.as_ref().map(|source| EntryPoint {
                    path: root.join(rel),
                    source: source.clone(),
                })
            })
            .collect();

        let resolved_modules: Vec<ResolvedModule> = files
            .iter()
            .map(|f| ResolvedModule {
                file_id: f.id,
                path: f.path.clone(),
                exports: vec![].into(),
                re_exports: vec![],
                resolved_imports: vec![],
                resolved_dynamic_imports: vec![],
                resolved_dynamic_patterns: vec![],
                member_accesses: vec![].into(),
                semantic_facts: std::sync::Arc::default(),
                whole_object_uses: std::sync::Arc::default(),
                has_cjs_exports: false,
                has_angular_component_template_url: false,
                unused_import_bindings: FxHashSet::default(),
                type_referenced_import_bindings: vec![],
                value_referenced_import_bindings: vec![],
                namespace_object_aliases: vec![],
                exported_factory_returns: std::sync::Arc::default(),
                exported_factory_return_object_shapes: std::sync::Arc::default(),
                type_member_types: std::sync::Arc::default(),
                missing_export_targets: vec![],
                resolved_augmentations: Vec::new(),
                multiline_statement_spans: Box::default(),
            })
            .collect();

        ModuleGraph::build(&resolved_modules, &entry_points, &files)
    }

    #[test]
    fn unseeded_test_file_patterns_all_compile() {
        for pattern in UNSEEDED_TEST_FILE_PATTERNS {
            assert!(
                globset::GlobBuilder::new(pattern)
                    .literal_separator(true)
                    .build()
                    .is_ok(),
                "unseeded test file pattern does not compile: {pattern}"
            );
        }
    }

    #[test]
    fn production_test_importer_includes_unseeded_test_files_but_not_orphan_helpers() {
        let root = PathBuf::from("/project");
        let config = test_config(root.clone());
        let matcher = TestSideMatcher::new(&config);
        let graph = build_graph(
            &root,
            &[
                ("src/index.js", Some(EntryPointSource::PackageJsonMain)),
                ("src/lib.test.js", None),
                ("lib.test.js", None),
                ("src/lib.spec.ts", None),
                ("src/__tests__/lib.js", None),
                ("test-d/types.test-d.ts", None),
                ("test/orphan-helper.ts", None),
                ("src/orphan.js", None),
            ],
        );

        let node = |rel: &str| {
            let expected = root.join(rel);
            graph
                .modules()
                .iter()
                .find(|module| module.path == expected)
                .unwrap_or_else(|| panic!("missing module {rel}"))
        };

        // Runtime entry is neither test-side nor a production test importer.
        assert!(!matcher.is_test_side(node("src/index.js")));
        assert!(!matcher.is_production_test_importer(node("src/index.js")));

        // Unseeded test-matching files fail normal reachability (`is_test_side`)
        // but still count for production test-importer safety.
        for rel in [
            "src/lib.test.js",
            "lib.test.js",
            "src/lib.spec.ts",
            "src/__tests__/lib.js",
            "test-d/types.test-d.ts",
        ] {
            let module = node(rel);
            assert!(
                !matcher.is_test_side(module),
                "{rel} must stay non-test-side for normal reachability"
            );
            assert!(
                matcher.is_production_test_importer(module),
                "{rel} must count as a production test importer"
            );
        }

        // Unreachable helpers and source files are rejected by both checks.
        for rel in ["test/orphan-helper.ts", "src/orphan.js"] {
            let module = node(rel);
            assert!(!matcher.is_test_side(module), "{rel}");
            assert!(!matcher.is_production_test_importer(module), "{rel}");
        }
    }
}
