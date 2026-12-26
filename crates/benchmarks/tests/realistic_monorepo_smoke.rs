#![expect(
    clippy::expect_used,
    reason = "smoke tests use expect for concise fixture assertions"
)]

use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use fallow_benchmarks::monorepo::{WORKSPACE_PACKAGE_COUNT, create_realistic_monorepo};
use fallow_engine::programmatic::{
    AnalysisOptions, DeadCodeOptions, DuplicationOptions, ProjectInfoFlags, ProjectInfoOptions,
    run_dead_code, run_duplication, run_project_info,
};
use fallow_types::source_fingerprint::TIMESTAMP_SETTLE_WINDOW_NS;

fn base_options(root: &Path, no_cache: bool, production: bool) -> AnalysisOptions {
    AnalysisOptions {
        root: Some(root.to_path_buf()),
        no_cache,
        threads: Some(2),
        production,
        production_override: production.then_some(true),
        ..AnalysisOptions::default()
    }
}

#[test]
fn realistic_monorepo_discovery_prunes_node_modules_and_activates_plugins() {
    let fixture = create_realistic_monorepo().expect("fixture generates");
    let options = ProjectInfoOptions {
        analysis: base_options(fixture.root(), true, false),
        flags: fallow_types::flag_set!(ProjectInfoFlags {
            ENTRY_POINTS: true,
            FILES: true,
            PLUGINS: true,
        }),
    };

    let info = run_project_info(&options).expect("project info succeeds");

    let workspaces = fallow_config::discover_workspaces(fixture.root());
    assert_eq!(
        workspaces.len(),
        WORKSPACE_PACKAGE_COUNT,
        "expected {WORKSPACE_PACKAGE_COUNT} workspace packages"
    );
    assert!(
        info.plugin_diagnostics.is_empty(),
        "expected no plugin diagnostics, got: {:?}",
        info.plugin_diagnostics
    );

    let files = info.files.expect("files populated");
    assert!(
        files.len() >= 60,
        "expected substantial source file count, got {}",
        files.len()
    );
    assert!(
        files.iter().all(|path| !path.contains("node_modules/")),
        "node_modules files must be pruned from discovered sources"
    );
    assert!(
        files
            .iter()
            .all(|path| !path.contains("/dist/") && !path.contains("/.next/")),
        "ignored build outputs must be pruned from discovered sources"
    );

    let plugins = info.plugins.expect("plugins populated");
    for expected in [
        "nextjs",
        "vite",
        "vitest",
        "eslint",
        "tailwind",
        "storybook",
    ] {
        assert!(
            plugins.iter().any(|plugin| plugin == expected),
            "expected plugin {expected} to be active; active plugins: {plugins:?}"
        );
    }

    let entry_points = info.entry_points.expect("entry points populated");
    assert!(
        !entry_points.is_empty(),
        "expected discovered entry points across apps and packages"
    );
}

#[test]
fn realistic_monorepo_dead_code_is_deterministic_and_production_filters_tests_and_stories() {
    let first = create_realistic_monorepo().expect("first fixture generates");
    let second = create_realistic_monorepo().expect("second fixture generates");

    let default_first = run_dead_code(&DeadCodeOptions {
        analysis: base_options(first.root(), true, false),
        ..DeadCodeOptions::default()
    })
    .expect("first default dead-code run succeeds");

    let default_second = run_dead_code(&DeadCodeOptions {
        analysis: base_options(second.root(), true, false),
        ..DeadCodeOptions::default()
    })
    .expect("second default dead-code run succeeds");

    assert_eq!(
        default_first.output.total_findings, default_second.output.total_findings,
        "two generated fixtures must yield identical dead-code finding counts"
    );
    let default_first = &default_first.output.results;
    assert!(
        !default_first.unused_files.is_empty(),
        "expected intentional unused files in corpus"
    );
    assert!(
        !default_first.unused_exports.is_empty(),
        "expected intentional unused exports in corpus"
    );

    let production = run_dead_code(&DeadCodeOptions {
        analysis: base_options(first.root(), true, true),
        ..DeadCodeOptions::default()
    })
    .expect("production dead-code run succeeds");
    let production = &production.output.results;

    let default_export_names: Vec<&str> = default_first
        .unused_exports
        .iter()
        .map(|item| item.export.export_name.as_str())
        .collect();
    let production_export_names: Vec<&str> = production
        .unused_exports
        .iter()
        .map(|item| item.export.export_name.as_str())
        .collect();

    assert!(
        production.unused_exports.len() > default_first.unused_exports.len(),
        "production mode must surface test-only and story-only exports (default={}, production={})",
        default_first.unused_exports.len(),
        production.unused_exports.len()
    );
    assert!(
        !default_export_names.contains(&"formatDebugTrace"),
        "formatDebugTrace is used by unit tests in default mode"
    );
    assert!(
        production_export_names.contains(&"formatDebugTrace"),
        "formatDebugTrace must be reported unused in --production mode"
    );
    assert!(
        !default_export_names.contains(&"CardStoryFixture"),
        "CardStoryFixture is used by Storybook stories in default mode"
    );
    assert!(
        production_export_names.contains(&"CardStoryFixture"),
        "CardStoryFixture must be reported unused in --production mode"
    );
}

fn find_duplication_token_cache(root: &Path) -> Option<PathBuf> {
    let cache_dir = root.join(".fallow").join("cache");
    let entries = fs::read_dir(cache_dir).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with("duplication-tokens-v") {
            let candidate = entry.path().join("cache.bin");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[test]
fn realistic_monorepo_duplication_exercises_token_cache_and_clone_groups() {
    let fixture = create_realistic_monorepo().expect("fixture generates");
    let options = DuplicationOptions {
        analysis: base_options(fixture.root(), false, false),
        ..DuplicationOptions::default()
    };

    // Wait past the fingerprint settle window so priming writes settled entries
    // and the warm run hits the metadata-only path without rewriting cache.bin.
    thread::sleep(Duration::from_nanos(TIMESTAMP_SETTLE_WINDOW_NS) + Duration::from_millis(200));

    let cold = run_duplication(&options).expect("cold duplication run succeeds");
    assert!(
        cold.clone_groups().len() >= 2,
        "expected cross-package exact clone groups, got {}",
        cold.clone_groups().len()
    );

    let cache_file = find_duplication_token_cache(fixture.root())
        .expect("priming run must write duplication token cache.bin");
    let before_meta = fs::metadata(&cache_file).expect("cache.bin metadata readable");
    assert!(before_meta.len() > 0, "cache.bin must be non-empty");
    let before_modified = before_meta.modified().expect("cache.bin mtime readable");

    thread::sleep(Duration::from_millis(20));

    let warm = run_duplication(&options).expect("warm token-cache duplication run succeeds");
    let after_meta = fs::metadata(&cache_file).expect("cache.bin metadata still readable");
    let after_modified = after_meta
        .modified()
        .expect("cache.bin mtime still readable");
    assert_eq!(
        before_modified, after_modified,
        "warm token-cache run must not rewrite settled cache.bin"
    );
    assert_eq!(
        before_meta.len(),
        after_meta.len(),
        "warm token-cache run must preserve cache.bin size"
    );
    assert_eq!(
        cold.clone_groups().len(),
        warm.clone_groups().len(),
        "warm token-cache run must match cold clone group count"
    );
    assert_eq!(
        cold.output.report.stats.duplicated_lines, warm.output.report.stats.duplicated_lines,
        "warm token-cache run must match cold duplicated line count"
    );
}
