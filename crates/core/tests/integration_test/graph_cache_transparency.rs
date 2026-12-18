//! Correctness gate for the persisted graph cache.
//!
//! The persisted graph cache (`crate::cache`, gated on `no_cache == false`)
//! loads a previously-built `ModuleGraph` from `.fallow/graph-cache.bin` and
//! skips the graph build when the file set + fingerprints + graph-affecting
//! options are byte-identical. The non-negotiable invariant is TRANSPARENCY: a
//! cache hit must produce identical analysis results to a cold build. These
//! tests run each fixture cold (clean cache, persists) then warm (loads) and
//! assert the full `AnalysisResults` is identical.
//!
//! The edit cases (source edits, renames, options, manifests, install state)
//! live in the cache model tests of `fallow-engine`
//! (`crates/engine/tests/integration/cache_model`). Those tests compare each
//! warm run with a cache-free run over generated edit sequences, and check
//! that the graph cache key covers each path that import resolution reads.

use fallow_config::ResolvedConfigFlags;
use fallow_core::graph_cache::{GraphCacheFileHashes, GraphCacheManifest, GraphCacheMode};
use fallow_types::discover::FileId;

use super::common::{copy_fixture_tree, create_config_with_cache, fixture_path};

/// Run the same fixture cold (clean cache) then warm (cache present) and assert
/// the full results are byte-identical. The cold run persists `graph-cache.bin`;
/// the warm run loads it and skips the graph build.
fn assert_cold_warm_identical(fixture: &str) {
    let temp = tempfile::tempdir().expect("create temp dir");
    let root = temp.path().join("project");
    copy_fixture_tree(&fixture_path(fixture), &root);

    // Cache dir lives OUTSIDE the project root so it is not itself an analyzed
    // source tree; the graph cache writes `graph-cache.bin` here.
    let cache_dir = temp.path().join("cache");

    let config = create_config_with_cache(root, cache_dir.clone());

    // Cold: no cache exists yet, graph is built fresh and persisted.
    let cold = crate::run(&config).expect("cold analysis succeeds");
    assert!(
        cache_dir.join("graph-cache.bin").exists(),
        "{fixture}: cold run must persist graph-cache.bin"
    );

    // Warm: graph-cache.bin exists; the graph build is skipped and the cached
    // graph is loaded (with namespace_imported reconstructed).
    let warm = crate::run(&config).expect("warm analysis succeeds");

    // Full structural equality: serialize both and compare every issue vec.
    let cold_json = serde_json::to_value(&cold).expect("serialize cold results");
    let warm_json = serde_json::to_value(&warm).expect("serialize warm results");
    assert_eq!(
        cold_json, warm_json,
        "{fixture}: warm (cache hit) results must be byte-identical to cold results"
    );
    assert_eq!(
        cold.total_findings(),
        warm.total_findings(),
        "{fixture}: total issue count must match cold vs warm"
    );
}

fn current_manifest_with_cached_mode(
    config: &fallow_config::ResolvedConfig,
    store: &fallow_core::graph_cache::GraphCacheStore,
) -> GraphCacheManifest {
    let files = fallow_core::discover::discover_files(config);
    let hashes = content_hashes_for(&files);
    GraphCacheManifest::from_discovered_files(&config.root, &files, store.manifest.mode, |file| {
        hashes
            .get(file.id.0 as usize)
            .copied()
            .unwrap_or(GraphCacheFileHashes::NO_MODULE)
    })
}

/// The manifest hashes per `FileId`, mirroring what the analysis path feeds
/// the manifest. Parsing without a cache is what the production builder gets
/// from the parse stage it runs anyway.
fn content_hashes_for(
    files: &[fallow_types::discover::DiscoveredFile],
) -> Vec<GraphCacheFileHashes> {
    let parsed = fallow_core::extract::parse_all_files(files, None, false);
    let mut hashes = vec![GraphCacheFileHashes::NO_MODULE; files.len()];
    for module in &parsed.modules {
        if let Some(slot) = hashes.get_mut(module.file_id.0 as usize) {
            *slot = GraphCacheFileHashes::of_module(module);
        }
    }
    hashes
}

#[test]
fn namespace_imports_cold_vs_warm_identical() {
    // Exercises `import * as ns` so the `namespace_imported` reconstruction on
    // cache load is on the path.
    assert_cold_warm_identical("namespace-imports");
}

#[test]
fn effective_export_resolution_cold_vs_warm_identical() {
    assert_cold_warm_identical("effective-export-explicit-shadow");
    assert_cold_warm_identical("effective-export-ambiguous-star");
    assert_cold_warm_identical("effective-export-ambiguous-star-partial");
    assert_cold_warm_identical("effective-export-ambiguous-star-nested");
    assert_cold_warm_identical("effective-export-convergent-star");
    assert_cold_warm_identical("declaration-merge");
    assert_cold_warm_identical("renamed-star-surface");
}

#[test]
fn cross_package_members_cold_vs_warm_identical() {
    // Exercises cross-package member crediting (ExportSymbol.members round-trip).
    assert_cold_warm_identical("cross-package-enum-class-members");
}

#[test]
fn basic_project_cold_vs_warm_identical() {
    assert_cold_warm_identical("basic-project");
}

#[test]
fn warm_graph_cache_hit_skips_import_resolution() {
    let temp = tempfile::tempdir().expect("create temp dir");
    let root = temp.path().join("project");
    copy_fixture_tree(&fixture_path("barrel-exports"), &root);
    let cache_dir = temp.path().join("cache");

    let config = create_config_with_cache(root, cache_dir);

    let cold = crate::common::trace(&config).expect("cold analysis");
    let warm = crate::common::trace(&config).expect("warm analysis");

    let cold_json = serde_json::to_value(&cold.results).expect("serialize cold results");
    let warm_json = serde_json::to_value(&warm.results).expect("serialize warm results");
    assert_eq!(
        cold_json, warm_json,
        "warm graph-cache hit must preserve analysis output"
    );

    let warm_timings = warm.timings.expect("trace timings retained");
    assert!(
        warm_timings.resolve_imports_ms.abs() <= f64::EPSILON,
        "warm graph-cache hit must skip import resolution, got {}ms",
        warm_timings.resolve_imports_ms
    );
}

/// An edit that keeps every import statement keeps the resolver payload: the
/// warm run resolves no specifier, builds the graph again from the edited
/// modules, and still names the reason that the persisted graph was refused.
/// An edit of an import statement resolves the imports again.
#[test]
fn body_edit_reuses_the_resolver_payload_and_matches_the_cache_free_run() {
    let temp = tempfile::tempdir().expect("create temp dir");
    let root = temp.path().join("project");
    copy_fixture_tree(&fixture_path("barrel-exports"), &root);
    let config = create_config_with_cache(root.clone(), temp.path().join("cache"));
    let mut cache_free = create_config_with_cache(root.clone(), temp.path().join("cold-cache"));
    cache_free.runtime = cache_free.runtime.with(ResolvedConfigFlags::NO_CACHE);
    let entry = root.join("src/index.ts");
    let original = std::fs::read_to_string(&entry).expect("read the entry file");

    let cold = crate::common::trace(&config).expect("cold analysis");
    let cold_calls = cold
        .timings
        .expect("trace timings retained")
        .counters
        .resolve_specifier_calls;
    assert!(cold_calls > 0, "the fixture must have imports to resolve");

    let body_edit = original.replace("console.log(foo);", "console.log('foo');");
    assert_ne!(body_edit, original, "the fixture entry must use `foo`");
    std::fs::write(&entry, &body_edit).expect("edit below the imports");
    let warm = crate::common::trace(&config).expect("warm analysis");
    let expected = crate::run(&cache_free).expect("cache-free analysis");
    assert_eq!(
        serde_json::to_value(&warm.results).expect("serialize warm results"),
        serde_json::to_value(&expected).expect("serialize cache-free results"),
        "a run that reuses the resolver payload must match the cache-free run"
    );
    assert_ne!(
        serde_json::to_value(&warm.results).expect("serialize warm results"),
        serde_json::to_value(&cold.results).expect("serialize cold results"),
        "the edit must change the result, or a stale graph would pass"
    );
    let warm_timings = warm.timings.expect("trace timings retained");
    assert_eq!(
        warm_timings.counters.resolve_specifier_calls, 0,
        "an edit below the imports must not resolve a specifier again"
    );
    assert_eq!(
        warm_timings.graph_cache_rejection,
        Some(fallow_types::cache_rejection::CacheRejection::FingerprintChanged),
        "the run must still name why the persisted graph was not reused"
    );

    let reused_cache = std::fs::read(temp.path().join("cache/graph-cache.bin"))
        .expect("the run that reused the resolver payload wrote the graph cache");
    let fresh = create_config_with_cache(root, temp.path().join("fresh-cache"));
    crate::run(&fresh).expect("first run with an empty cache");
    let fresh_cache = std::fs::read(temp.path().join("fresh-cache/graph-cache.bin"))
        .expect("the first run wrote the graph cache");
    assert!(
        reused_cache == fresh_cache,
        "the cache written after a resolver payload reuse must equal the cache of a first run"
    );
    let unchanged = crate::common::trace(&config).expect("run with no change");
    assert_eq!(
        unchanged
            .timings
            .expect("trace timings retained")
            .graph_cache_rejection,
        None,
        "the next run with no change must reuse the graph"
    );

    std::fs::write(&entry, format!("import './missing-module';\n{original}"))
        .expect("edit an import statement");
    let resolved_again = crate::common::trace(&config).expect("warm analysis");
    let expected = crate::run(&cache_free).expect("cache-free analysis");
    assert_eq!(
        serde_json::to_value(&resolved_again.results).expect("serialize warm results"),
        serde_json::to_value(&expected).expect("serialize cache-free results"),
    );
    assert!(
        resolved_again
            .timings
            .expect("trace timings retained")
            .counters
            .resolve_specifier_calls
            > 0,
        "an edit of an import statement must resolve the imports again"
    );
}

/// Force the resolver-payload reuse path: the manifest still passes
/// `classify_resolution_mismatch` while the persisted graph is unusable, so the
/// graph is rebuilt from the cached `ResolvedProject` alone. Every import field
/// the graph reads must survive that mirror, so the rebuilt output has to match
/// the cold output exactly.
fn assert_resolver_cache_hit_matches_cold(fixture: &str) {
    let temp = tempfile::tempdir().expect("create temp dir");
    let root = temp.path().join("project");
    copy_fixture_tree(&fixture_path(fixture), &root);
    let cache_dir = temp.path().join("cache");

    let config = create_config_with_cache(root, cache_dir.clone());

    let cold = crate::common::trace(&config).expect("cold analysis");
    let mut store = fallow_core::graph_cache::GraphCacheStore::load(
        fallow_io::path_guard::CacheTarget::inside(&cache_dir),
    )
    .expect("persisted graph cache exists after cold run");
    let current = current_manifest_with_cached_mode(&config, &store);

    for file in &mut store.manifest.files {
        file.file_id = FileId(file.file_id.0 + 10_000);
    }
    store.graph.modules_mut().clear();
    store.graph.package_usage.clear();
    store.graph.type_only_package_usage.clear();
    store.graph.entry_points.clear();
    store.graph.runtime_entry_points.clear();
    store.graph.test_entry_points.clear();
    store.graph.set_reverse_deps_for_test(&[]);

    assert!(
        !store.manifest.matches_inputs(&current),
        "shifted FileIds must not trust the persisted graph"
    );
    assert!(
        store
            .manifest
            .classify_resolution_mismatch(&current)
            .is_none(),
        "stable file keys and content hashes should still allow resolver reuse"
    );
    store.save(fallow_io::path_guard::CacheTarget::inside(&cache_dir));

    let warm = crate::common::trace(&config).expect("resolver-cache analysis");
    let cold_json = serde_json::to_value(&cold.results).expect("serialize cold results");
    let warm_json = serde_json::to_value(&warm.results).expect("serialize warm results");
    assert_eq!(
        cold_json, warm_json,
        "resolver-cache hit must rebuild the graph and preserve analysis output"
    );

    let warm_timings = warm.timings.expect("trace timings retained");
    assert!(
        warm_timings.resolve_imports_ms.abs() <= f64::EPSILON,
        "resolver-cache hit must skip import resolution, got {}ms",
        warm_timings.resolve_imports_ms
    );
    assert!(
        warm_timings.build_graph_ms > f64::EPSILON,
        "resolver-cache hit must rebuild the graph, got {}ms",
        warm_timings.build_graph_ms
    );
}

/// A cached graph whose module paths differ from the discovered files must not
/// be reused. The manifest still matches, so only a check of the graph itself
/// keeps the foreign path out of the findings.
#[test]
fn exact_cache_hit_rebuilds_when_a_module_path_is_outside_the_root() {
    let temp = tempfile::tempdir().expect("create temp dir");
    let root = temp.path().join("project");
    copy_fixture_tree(&fixture_path("basic-project"), &root);
    let cache_dir = temp.path().join("cache");
    let outside = temp.path().join("elsewhere").join("other.ts");

    let config = create_config_with_cache(root, cache_dir.clone());
    let cold = crate::run(&config).expect("cold analysis");
    let mut store = fallow_core::graph_cache::GraphCacheStore::load(
        fallow_io::path_guard::CacheTarget::inside(&cache_dir),
    )
    .expect("persisted graph cache exists after cold run");
    for module in store.graph.modules_mut() {
        module.path.clone_from(&outside);
    }
    store.save(fallow_io::path_guard::CacheTarget::inside(&cache_dir));

    let warm = crate::run(&config).expect("warm analysis");
    let warm_json = serde_json::to_string(&warm).expect("serialize warm results");
    assert!(
        !warm_json.contains("elsewhere"),
        "a cached module path outside the root must not reach the findings"
    );
    assert_eq!(
        serde_json::to_value(&cold).expect("serialize cold results"),
        serde_json::to_value(&warm).expect("serialize warm results"),
        "a rejected graph cache must rebuild to the cold results"
    );
}

/// Persist a cold run, change the cached graph with `edit`, then assert that
/// the warm run rebuilds and matches the cold results.
fn assert_edited_cache_rebuilds(edit: impl FnOnce(&mut fallow_core::graph::ModuleGraph)) {
    let temp = tempfile::tempdir().expect("create temp dir");
    let root = temp.path().join("project");
    copy_fixture_tree(&fixture_path("basic-project"), &root);
    let cache_dir = temp.path().join("cache");
    let config = create_config_with_cache(root, cache_dir.clone());
    let cold = crate::run(&config).expect("cold analysis");
    let mut store = fallow_core::graph_cache::GraphCacheStore::load(
        fallow_io::path_guard::CacheTarget::inside(&cache_dir),
    )
    .expect("persisted graph cache exists after cold run");
    edit(&mut store.graph);
    store.save(fallow_io::path_guard::CacheTarget::inside(&cache_dir));

    let warm = crate::run(&config).expect("warm analysis");
    assert_eq!(
        serde_json::to_value(&cold).expect("serialize cold results"),
        serde_json::to_value(&warm).expect("serialize warm results"),
        "an edited graph cache must rebuild to the cold results"
    );
}

#[test]
fn exact_cache_hit_rebuilds_when_one_module_path_changes() {
    assert_edited_cache_rebuilds(|graph| {
        let modules = graph.modules_mut();
        let last = modules.len() - 1;
        modules[last].path = modules[last].path.with_file_name("other.ts");
    });
}

#[test]
fn exact_cache_hit_rebuilds_when_two_inside_paths_swap() {
    assert_edited_cache_rebuilds(|graph| {
        let modules = graph.modules_mut();
        let (first, second) = (modules[0].path.clone(), modules[1].path.clone());
        modules[0].path = second;
        modules[1].path = first;
    });
}

#[test]
fn resolver_cache_hit_rebuilds_graph_when_file_ids_shift() {
    assert_resolver_cache_hit_matches_cold("barrel-exports");
}

#[test]
fn resolver_cache_hit_preserves_ambient_type_only_star_lane() {
    // Issue #2375: the type-only-star flag rides on `ImportInfo`, so a graph
    // rebuilt from the cached resolver payload alone must still credit the
    // ambient `export type *` target in the type lane only.
    assert_resolver_cache_hit_matches_cold("issue-2375-ambient-type-star");
}

/// The manifest must hit on identical inputs and miss when file content or a
/// graph-affecting mode hash changes. This pins `matches_inputs` against the
/// real `from_discovered_files` shape used by the integration path.
#[test]
fn manifest_matches_only_on_identical_inputs() {
    let temp = tempfile::tempdir().expect("create temp dir");
    let root = temp.path().join("project");
    copy_fixture_tree(&fixture_path("namespace-imports"), &root);

    let config = create_config_with_cache(root, temp.path().join("cache"));
    let files = fallow_core::discover::discover_files(&config);

    let hashes = content_hashes_for(&files);
    let content_hash_provider = |file: &fallow_types::discover::DiscoveredFile| {
        hashes
            .get(file.id.0 as usize)
            .copied()
            .unwrap_or(GraphCacheFileHashes::NO_MODULE)
    };

    let manifest_a = GraphCacheManifest::from_discovered_files(
        &config.root,
        &files,
        GraphCacheMode::new(1, 2, 3),
        content_hash_provider,
    );
    let manifest_same = GraphCacheManifest::from_discovered_files(
        &config.root,
        &files,
        GraphCacheMode::new(1, 2, 3),
        content_hash_provider,
    );
    let manifest_other_mode = GraphCacheManifest::from_discovered_files(
        &config.root,
        &files,
        GraphCacheMode::new(1, 99, 3),
        content_hash_provider,
    );

    assert!(manifest_a.matches_inputs(&manifest_same));
    assert!(!manifest_a.matches_inputs(&manifest_other_mode));
}

#[test]
fn a_graph_cache_from_another_root_never_reuses_original_checkout_paths() {
    let temp = tempfile::tempdir().expect("temp root");
    let original = temp.path().join("original");
    let relocated = temp.path().join("relocated");
    let cache = temp.path().join("cache");
    std::fs::create_dir_all(original.join("src")).unwrap();
    std::fs::write(
        original.join("package.json"),
        r#"{"name":"relocation","main":"src/index.ts"}"#,
    )
    .unwrap();
    std::fs::write(
        original.join("src/index.ts"),
        "import { used } from './lib'; console.log(used);\n",
    )
    .unwrap();
    std::fs::write(
        original.join("src/lib.ts"),
        "export const used = 1; export const unused = 2;\n",
    )
    .unwrap();
    let original_config = create_config_with_cache(original.clone(), cache.clone());
    crate::run(&original_config).expect("prime original cache");
    copy_fixture_tree(&original, &relocated);
    let mut relocated_config = create_config_with_cache(relocated.clone(), cache);
    let warm = crate::run(&relocated_config).expect("relocated warm analysis");
    relocated_config.runtime = relocated_config.runtime.with(ResolvedConfigFlags::NO_CACHE);
    let cold = crate::run(&relocated_config).expect("relocated uncached analysis");
    assert_eq!(format!("{warm:#?}"), format!("{cold:#?}"));
    assert!(
        warm.unused_exports
            .iter()
            .all(|finding| finding.export.path.starts_with(&relocated))
    );
}

#[cfg(unix)]
#[test]
fn warm_graph_cache_invalidates_when_symlink_retargets() {
    let temp = tempfile::tempdir().expect("temp root");
    let root = temp.path().join("project");
    let cache = temp.path().join("cache");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"symlink-retarget","main":"src/index.ts"}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src/index.ts"),
        "import { value } from './link'; console.log(value);\n",
    )
    .unwrap();
    // Keep target-a and target-b byte-identical so invalidation cannot rely
    // on a content-hash change of `src/link.ts`.
    std::fs::write(root.join("src/target-a.ts"), "export const value = 1;\n").unwrap();
    std::fs::write(root.join("src/target-b.ts"), "export const value = 1;\n").unwrap();
    std::os::unix::fs::symlink(root.join("src/target-a.ts"), root.join("src/link.ts")).unwrap();

    let mut config = create_config_with_cache(root.clone(), cache);
    let initial = crate::run(&config).expect("cold initial analysis");
    let initial_unused: Vec<String> = initial
        .unused_files
        .iter()
        .map(|f| {
            f.file
                .path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(initial_unused, vec!["link.ts", "target-b.ts"]);

    // Retarget the symlink from target-a.ts to target-b.ts.
    std::fs::remove_file(root.join("src/link.ts")).unwrap();
    std::os::unix::fs::symlink(root.join("src/target-b.ts"), root.join("src/link.ts")).unwrap();

    let warm = crate::run(&config).expect("warm analysis after symlink retarget");
    config.runtime = config.runtime.with(ResolvedConfigFlags::NO_CACHE);
    let cold = crate::run(&config).expect("cold analysis after symlink retarget");

    assert_eq!(
        serde_json::to_value(&warm).expect("serialize warm"),
        serde_json::to_value(&cold).expect("serialize cold"),
        "warm run after symlink retarget must match cold run"
    );
    let after_unused: Vec<String> = warm
        .unused_files
        .iter()
        .map(|f| {
            f.file
                .path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(after_unused, vec!["link.ts", "target-a.ts"]);
}

#[test]
fn warm_graph_cache_invalidates_when_sibling_workspace_exports_change() {
    let temp = tempfile::tempdir().expect("temp root");
    let root = temp.path().join("monorepo");
    let cache = temp.path().join("cache");
    std::fs::create_dir_all(root.join("packages/app/src")).unwrap();
    std::fs::create_dir_all(root.join("packages/lib/src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"monorepo","private":true,"workspaces":["packages/*"]}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("packages/app/package.json"),
        r#"{"name":"@ws/app","main":"src/index.ts","dependencies":{"@ws/lib":"*"}}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("packages/app/src/index.ts"),
        "import { value } from '@ws/lib'; console.log(value);\n",
    )
    .unwrap();
    std::fs::write(
        root.join("packages/lib/package.json"),
        r#"{"name":"@ws/lib","exports":{".":"./src/a.ts"}}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("packages/lib/src/a.ts"),
        "export const value = 1;\n",
    )
    .unwrap();
    std::fs::write(
        root.join("packages/lib/src/b.ts"),
        "export const value = 2;\n",
    )
    .unwrap();

    let mut config = create_config_with_cache(root.clone(), cache);
    let initial = crate::run(&config).expect("cold monorepo analysis");
    let initial_unused: Vec<String> = initial
        .unused_files
        .iter()
        .map(|f| {
            f.file
                .path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(initial_unused, vec!["b.ts"]);

    // Point sibling package exports from ./src/a.ts to ./src/b.ts (same byte length).
    std::fs::write(
        root.join("packages/lib/package.json"),
        r#"{"name":"@ws/lib","exports":{".":"./src/b.ts"}}"#,
    )
    .unwrap();

    let warm = crate::run(&config).expect("warm analysis after sibling exports change");
    config.runtime = config.runtime.with(ResolvedConfigFlags::NO_CACHE);
    let cold = crate::run(&config).expect("cold analysis after sibling exports change");

    assert_eq!(
        serde_json::to_value(&warm).expect("serialize warm"),
        serde_json::to_value(&cold).expect("serialize cold"),
        "warm run after sibling package.json exports edit must match cold run"
    );
    let after_unused: Vec<String> = warm
        .unused_files
        .iter()
        .map(|f| {
            f.file
                .path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(after_unused, vec!["a.ts"]);
}

/// End-to-end cache invalidation tests covering source edits, source deletions,
/// tsconfig edits, package.json edits, and newly created files matching a
/// recorded missed probe.
#[test]
fn warm_graph_cache_invalidates_on_source_edit_delete_config_manifest_and_missed_probe() {
    let temp = tempfile::tempdir().expect("create temp dir");
    let root = temp.path().join("project");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"app","main":"./src/index.ts"}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("tsconfig.json"),
        r#"{"compilerOptions":{"baseUrl":".","paths":{"@alias":["./src/a.ts"]}}}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src/index.ts"),
        "import { a } from '@alias';\nimport { u } from './util';\nconsole.log(a, u);\n",
    )
    .unwrap();
    std::fs::write(root.join("src/a.ts"), "export const a = 1;\n").unwrap();
    std::fs::write(root.join("src/b.ts"), "export const a = 2;\n").unwrap();
    std::fs::write(root.join("src/util.ts"), "export const u = 1;\n").unwrap();

    let cache_dir = temp.path().join("cache");
    let config = create_config_with_cache(root.clone(), cache_dir);
    let mut no_cache = config.clone();
    no_cache.runtime = no_cache.runtime.with(ResolvedConfigFlags::NO_CACHE);

    let assert_warm_matches_cold = |label: &str| {
        let warm = crate::run(&config).expect("warm run");
        let cold = crate::run(&no_cache).expect("cold run");
        assert_eq!(
            serde_json::to_value(&warm).expect("serialize warm"),
            serde_json::to_value(&cold).expect("serialize cold"),
            "{label}: warm run must match cold run"
        );
        warm
    };

    // Populate warm cache.
    let initial = assert_warm_matches_cold("initial");
    assert_eq!(initial.unused_files.len(), 1);

    // 1. Changed source file (same length edit).
    std::fs::write(
        root.join("src/a.ts"),
        "export const a = 9;\nexport const extra = 1;\n",
    )
    .unwrap();
    let after_source_edit = assert_warm_matches_cold("changed source file");
    assert_eq!(after_source_edit.unused_exports.len(), 1);

    // 2. Changed config file (tsconfig.json path alias switches from a.ts to b.ts).
    std::fs::write(
        root.join("tsconfig.json"),
        r#"{"compilerOptions":{"baseUrl":".","paths":{"@alias":["./src/b.ts"]}}}"#,
    )
    .unwrap();
    let after_tsconfig_edit = assert_warm_matches_cold("changed tsconfig.json");
    assert!(
        after_tsconfig_edit
            .unused_files
            .iter()
            .any(|f| f.file.path.ends_with("src/a.ts")),
        "switching tsconfig alias to b.ts must mark a.ts unused"
    );

    // 3. Changed package.json (main entry switches to src/a.ts).
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"app","main":"./src/a.ts"}"#,
    )
    .unwrap();
    let after_pkg_edit = assert_warm_matches_cold("changed package.json");
    assert!(
        !after_pkg_edit
            .unused_files
            .iter()
            .any(|f| f.file.path.ends_with("src/a.ts")),
        "switching package.json main to src/a.ts must mark a.ts used"
    );

    // Restore main to src/index.ts so src/util.ts is imported via './util'.
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"app","main":"./src/index.ts"}"#,
    )
    .unwrap();
    let _ = assert_warm_matches_cold("restore main");

    // 4. Newly created file matching a recorded MissedProbe: extensionless `src/util`
    // is probed before `src/util.ts` and is not discovered as a source file.
    std::fs::write(root.join("src/util"), "module.exports = {};\n").unwrap();
    let _ = assert_warm_matches_cold("created file matching MissedProbe");
    std::fs::remove_file(root.join("src/util")).unwrap();
    let _ = assert_warm_matches_cold("removed MissedProbe file");

    // 5. Deleted source file.
    std::fs::remove_file(root.join("src/a.ts")).unwrap();
    let after_delete = assert_warm_matches_cold("deleted source file");
    assert!(
        after_delete.unused_files.is_empty(),
        "deleting the only unused file must clear unused_files"
    );
}
