#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

//! Integration tests for the engine duplication detector against on-disk fixtures.

use std::path::PathBuf;

use fallow_config::{FallowConfig, OutputFormat, RulesConfig};
use fallow_engine::discover::{DiscoveredFile, FileId};
use rustc_hash::FxHashSet;

fn fixture_path(name: &str) -> PathBuf {
    std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    )
    .parent()
    .unwrap()
    .parent()
    .unwrap()
    .join("tests")
    .join("fixtures")
    .join(name)
}

fn create_config(root: PathBuf) -> fallow_config::ResolvedConfig {
    FallowConfig {
        schema: None,
        minimum_version: None,
        type_aware: fallow_config::TypeAwareConfig::default(),
        extends: vec![],
        entry: vec![],
        support_entry: vec![],
        ignore_patterns: vec![],
        ignore_workspaces: vec![],
        ignore_findings: vec![],
        framework: vec![],
        workspaces: None,
        ignore_dependencies: vec![],
        ignore_binaries: vec![],
        ignore_command_entries: vec![],
        ignore_unresolved_imports: vec![],
        ignore_exports: vec![],
        ignore_catalog_references: vec![],
        ignore_dependency_overrides: vec![],
        ignore_exports_used_in_file: fallow_config::IgnoreExportsUsedInFileConfig::default(),
        keep_export_tags: fallow_config::KeepExportTags::default(),
        used_class_members: vec![],
        ignore_decorators: vec![],
        unused_component_props: fallow_config::UnusedComponentPropsConfig::default(),
        circular_dependencies: fallow_config::CircularDependenciesConfig::default(),
        effect: fallow_config::EffectConfig::default(),
        test_only_exports: fallow_config::TestOnlyExportsConfig::default(),
        low_signal_tests: fallow_config::LowSignalTestsConfig::default(),
        duplication: fallow_config::DuplicationConfig::default(),
        similar_code: fallow_config::SimilarCodeConfig::default(),
        mutation: fallow_config::MutationConfig::default(),
        health: fallow_config::HealthConfig::default(),
        rules: RulesConfig::default(),
        boundaries: fallow_config::BoundaryConfig::default(),
        production: false.into(),
        plugins: vec![],
        rule_packs: vec![],
        banned_dependencies: fallow_config::BannedDependenciesConfig::default(),
        dynamically_loaded: vec![],
        contract_consumers: vec![],
        markup_extensions: vec![],
        overrides: vec![],
        audit: fallow_config::AuditConfig::default(),
        baselines: fallow_config::BaselinesConfig::default(),
        codeowners: None,
        public_packages: vec![],
        shared_state_allowlist: Vec::new(),
        flags: fallow_config::FlagsConfig::default(),
        security: fallow_config::SecurityConfig::default(),
        fix: fallow_config::FixConfig::default(),
        resolve: fallow_config::ResolveConfig::default(),
        sealed: false,
        include_entry_exports: false,
        show_cascade: false,
        auto_imports: false,
        credit_merged_namespaces: false,
        fail_on_parse_error: false,
        cache: fallow_config::CacheConfig::default(),
        paths: fallow_config::ConfigPaths::default(),
        outside_keys: fallow_config::OutsideKeys::default(),
        production_sources: fallow_config::ProductionSources::default(),
        code: None,
    }
    .resolve(root, OutputFormat::Human, 4, true, true, None)
}

#[test]
fn duplicate_code_detects_exact_clones() {
    let root = fixture_path("duplicate-code");
    let config = create_config(root.clone());
    let files = fallow_core::discover::discover_files(&config);

    let duplication_config = fallow_config::DuplicationConfig {
        min_tokens: 20,
        min_lines: 3,
        ..fallow_config::DuplicationConfig::default()
    };

    let report = fallow_engine::duplication::find_duplication(&root, &files, &duplication_config);

    assert!(
        !report.clone_groups.is_empty(),
        "Should detect clones in duplicate-code fixture"
    );
    assert!(
        report.stats.files_with_clones >= 2,
        "At least 2 files should have clones"
    );
    assert!(
        report.stats.duplication_percentage > 0.0,
        "Duplication percentage should be > 0"
    );
}

#[test]
fn duplicate_code_semantic_mode_detects_type2_clones() {
    let root = fixture_path("duplicate-code");
    let config = create_config(root.clone());
    let files = fallow_core::discover::discover_files(&config);

    let duplication_config = fallow_config::DuplicationConfig {
        min_tokens: 20,
        min_lines: 3,
        mode: fallow_config::DetectionMode::Loose,
        ..fallow_config::DuplicationConfig::default()
    };

    let report = fallow_engine::duplication::find_duplication(&root, &files, &duplication_config);

    let files_with_clones: rustc_hash::FxHashSet<_> = report
        .clone_groups
        .iter()
        .flat_map(|g| g.instances.iter())
        .map(|inst| inst.file.file_name().unwrap().to_string_lossy().to_string())
        .collect();

    assert!(
        files_with_clones.contains("copy2.ts"),
        "Semantic mode should detect copy2.ts with renamed variables, files found: {files_with_clones:?}"
    );
}

#[test]
fn duplicate_code_unique_file_has_no_clones() {
    let root = fixture_path("duplicate-code");
    let config = create_config(root.clone());
    let files = fallow_core::discover::discover_files(&config);

    let duplication_config = fallow_config::DuplicationConfig {
        min_tokens: 20,
        min_lines: 3,
        ..fallow_config::DuplicationConfig::default()
    };

    let report = fallow_engine::duplication::find_duplication(&root, &files, &duplication_config);

    let all_clone_files: Vec<String> = report
        .clone_groups
        .iter()
        .flat_map(|g| g.instances.iter())
        .map(|inst| inst.file.file_name().unwrap().to_string_lossy().to_string())
        .collect();

    assert!(
        !all_clone_files.contains(&"unique.ts".to_string()),
        "unique.ts should not appear in any clone group, found in: {all_clone_files:?}"
    );
}

#[test]
fn duplicate_code_skip_local_filters_same_directory() {
    let root = fixture_path("duplicate-code");
    let config = create_config(root.clone());
    let files = fallow_core::discover::discover_files(&config);

    let duplication_config = fallow_config::DuplicationConfig {
        min_tokens: 20,
        min_lines: 3,
        skip_local: true,
        ..fallow_config::DuplicationConfig::default()
    };

    let report = fallow_engine::duplication::find_duplication(&root, &files, &duplication_config);

    assert!(
        report.clone_groups.is_empty(),
        "skip_local should filter same-directory clones"
    );
}

#[test]
fn duplicate_code_min_tokens_threshold_filters() {
    let root = fixture_path("duplicate-code");
    let config = create_config(root.clone());
    let files = fallow_core::discover::discover_files(&config);

    let duplication_config = fallow_config::DuplicationConfig {
        min_tokens: 10000,
        min_lines: 1,
        ..fallow_config::DuplicationConfig::default()
    };

    let report = fallow_engine::duplication::find_duplication(&root, &files, &duplication_config);

    assert!(
        report.clone_groups.is_empty(),
        "Very high min_tokens should find no clones"
    );
}

#[test]
fn ignore_imports_removes_import_only_clones() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).expect("create src");

    let imports = "import { A } from './a';\n\
                    import { B } from './b';\n\
                    import { C } from './c';\n\
                    import { D } from './d';\n\
                    import { E } from './e';\n\
                    import { F } from './f';\n\
                    import { G } from './g';\n\
                    import { H } from './h';\n";

    let file1 = format!("{imports}\nexport function foo() {{ return A + B + C; }}\n");
    let file2 = format!("{imports}\nexport function bar() {{ return D * E * F; }}\n");

    std::fs::write(src.join("file1.ts"), &file1).expect("write file1");
    std::fs::write(src.join("file2.ts"), &file2).expect("write file2");
    std::fs::write(dir.path().join("package.json"), r#"{"name": "test"}"#)
        .expect("write package.json");

    let files = vec![
        DiscoveredFile {
            id: FileId(0),
            path: src.join("file1.ts"),
            size_bytes: file1.len() as u64,
        },
        DiscoveredFile {
            id: FileId(1),
            path: src.join("file2.ts"),
            size_bytes: file2.len() as u64,
        },
    ];

    // ignore_imports now defaults to true, so counting import blocks requires
    // an explicit opt-out (the `--no-ignore-imports` / `ignoreImports: false`
    // path).
    let config_with_imports = fallow_config::DuplicationConfig {
        min_tokens: 10,
        min_lines: 3,
        ignore_imports: false,
        ..Default::default()
    };
    let report_with =
        fallow_engine::duplication::find_duplication(dir.path(), &files, &config_with_imports);
    assert!(
        !report_with.clone_groups.is_empty(),
        "With ignore_imports=false, identical import blocks should be detected as clones"
    );

    let config_ignore = fallow_config::DuplicationConfig {
        min_tokens: 10,
        min_lines: 3,
        ignore_imports: true,
        ..Default::default()
    };
    let report_without =
        fallow_engine::duplication::find_duplication(dir.path(), &files, &config_ignore);
    assert!(
        report_without.clone_groups.is_empty(),
        "With ignore_imports=true, import-only clones should be eliminated, but found {} groups",
        report_without.clone_groups.len()
    );
}

#[test]
fn ignore_imports_removes_module_wiring_clones() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let src = dir.path().join("src");
    for rel in ["a", "b", "c", "d"] {
        std::fs::create_dir_all(src.join(rel)).expect("create source dir");
    }

    let re_exports = "export { alpha } from './alpha';\n\
                      export { beta } from './beta';\n\
                      export * as gamma from './gamma';\n\
                      export * from './delta';\n";
    let requires = "const alpha = require('./alpha');\n\
                    const { beta } = require('./beta');\n\
                    var gamma = require('./gamma');\n\
                    let delta = require('./delta');\n";

    let files = [
        ("src/a/index.ts", re_exports),
        ("src/b/index.ts", re_exports),
        ("src/c/index.js", requires),
        ("src/d/index.js", requires),
    ];
    for (rel, source) in files {
        std::fs::write(dir.path().join(rel), source).expect("write fixture file");
    }
    std::fs::write(dir.path().join("package.json"), r#"{"name": "test"}"#)
        .expect("write package.json");

    let discovered: Vec<_> = files
        .into_iter()
        .enumerate()
        .map(|(idx, (rel, source))| DiscoveredFile {
            id: FileId(idx as u32),
            path: dir.path().join(rel),
            size_bytes: source.len() as u64,
        })
        .collect();

    let config_with_wiring = fallow_config::DuplicationConfig {
        min_tokens: 5,
        min_lines: 3,
        ignore_imports: false,
        ..Default::default()
    };
    let report_with =
        fallow_engine::duplication::find_duplication(dir.path(), &discovered, &config_with_wiring);
    assert!(
        report_with.clone_groups.len() >= 2,
        "With ignore_imports=false, re-export and require wiring blocks should be detected as clones"
    );

    let config_ignore = fallow_config::DuplicationConfig {
        min_tokens: 5,
        min_lines: 3,
        ignore_imports: true,
        ..Default::default()
    };
    let report_without =
        fallow_engine::duplication::find_duplication(dir.path(), &discovered, &config_ignore);
    assert!(
        report_without.clone_groups.is_empty(),
        "With ignore_imports=true, module-wiring clones should be eliminated, but found {} groups",
        report_without.clone_groups.len()
    );
}

fn default_ignore_fixture_files(root: &std::path::Path) -> Vec<DiscoveredFile> {
    ["src/foo.ts", "lib/foo.js", ".next/static/chunks/foo.js"]
        .into_iter()
        .enumerate()
        .map(|(idx, rel)| {
            let path = root.join(rel);
            let size_bytes = std::fs::metadata(&path)
                .expect("fixture file should exist")
                .len();
            DiscoveredFile {
                id: FileId(idx as u32),
                path,
                size_bytes,
            }
        })
        .collect()
}

fn cloned_relative_files(
    root: &std::path::Path,
    report: &fallow_engine::duplication::DuplicationReport,
) -> FxHashSet<String> {
    report
        .clone_groups
        .iter()
        .flat_map(|group| group.instances.iter())
        .map(|instance| {
            instance
                .file
                .strip_prefix(root)
                .expect("clone path should be under fixture root")
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect()
}

#[test]
fn duplicate_default_ignores_skip_framework_cache_but_not_lib() {
    let root = fixture_path("duplication_default_ignores");
    let files = default_ignore_fixture_files(&root);
    let duplication_config = fallow_config::DuplicationConfig {
        min_tokens: 10,
        min_lines: 3,
        cross_language: true,
        ..Default::default()
    };

    let analysis = fallow_engine::duplication::find_duplication_with_defaults(
        &root,
        &files,
        &duplication_config,
        None,
    );
    let (report, skips) = (analysis.report, analysis.default_ignore_skips);
    let cloned_files = cloned_relative_files(&root, &report);

    assert!(cloned_files.contains("src/foo.ts"));
    assert!(
        cloned_files.contains("lib/foo.js"),
        "lib is authored-looking and must not be a default ignore"
    );
    assert!(
        !cloned_files.contains(".next/static/chunks/foo.js"),
        ".next should be skipped by built-in duplication ignores"
    );
    assert_eq!(skips.total, 1);
    assert_eq!(skips.by_pattern[0].pattern, "**/.next/**");
    assert_eq!(skips.by_pattern[0].count, 1);
}

#[test]
fn duplicate_ignore_defaults_false_replaces_defaults_with_user_ignore() {
    let root = fixture_path("duplication_default_ignores");
    let files = default_ignore_fixture_files(&root);
    let duplication_config = fallow_config::DuplicationConfig {
        min_tokens: 10,
        min_lines: 3,
        cross_language: true,
        ignore_defaults: false,
        ignore: vec!["**/lib/**".to_string()],
        ..Default::default()
    };

    let analysis = fallow_engine::duplication::find_duplication_with_defaults(
        &root,
        &files,
        &duplication_config,
        None,
    );
    let (report, skips) = (analysis.report, analysis.default_ignore_skips);
    let cloned_files = cloned_relative_files(&root, &report);

    assert!(cloned_files.contains("src/foo.ts"));
    assert!(
        !cloned_files.contains("lib/foo.js"),
        "user ignore should remove lib when defaults are disabled"
    );
    assert!(
        cloned_files.contains(".next/static/chunks/foo.js"),
        ".next should be analyzed when ignoreDefaults is false"
    );
    assert_eq!(skips.total, 0);
}

/// CSS program Phase 4: a near-miss / value-drifted CSS clone (two rule blocks
/// with the same recipe but `0`/`0px` and `#fff`/`#ffffff` drift) now forms a
/// clone group, where the pre-change character-naive tokenizer produced different
/// token streams and reported nothing. Proves the CSS-aware canonicalization
/// reaches the SA-IS engine end to end.
#[test]
fn fuzzy_css_clones_surface_via_value_canonicalization() {
    let root = fixture_path("css-fuzzy-clones");
    let config = create_config(root.clone());
    let files = fallow_core::discover::discover_files(&config);

    let duplication_config = fallow_config::DuplicationConfig {
        min_tokens: 20,
        min_lines: 3,
        ..fallow_config::DuplicationConfig::default()
    };

    let report = fallow_engine::duplication::find_duplication(&root, &files, &duplication_config);

    let cloned_files: FxHashSet<String> = report
        .clone_groups
        .iter()
        .flat_map(|g| g.instances.iter())
        .map(|inst| inst.file.file_name().unwrap().to_string_lossy().to_string())
        .collect();

    assert!(
        cloned_files.contains("card.css") && cloned_files.contains("panel.css"),
        "value-drifted CSS recipe should form a cross-file clone group: {cloned_files:?}"
    );
}

/// Line ranges (start, end) of the first instance of each clone group whose
/// instances are exactly `src/A.vue`, `src/B.vue` and `src/C.vue`.
fn vue_sfc_section_ranges(
    root: &std::path::Path,
    report: &fallow_engine::duplication::DuplicationReport,
) -> Vec<(usize, usize)> {
    let mut ranges: Vec<(usize, usize)> = report
        .clone_groups
        .iter()
        .filter(|group| {
            let mut files: Vec<String> = group
                .instances
                .iter()
                .map(|instance| {
                    instance
                        .file
                        .strip_prefix(root)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/")
                })
                .collect();
            files.sort();
            files == ["src/A.vue", "src/B.vue", "src/C.vue"]
        })
        .map(|group| (group.instances[0].start_line, group.instances[0].end_line))
        .collect();
    ranges.sort_unstable();
    ranges
}

/// Three byte-identical Vue SFCs. A clone never crosses a section border, so
/// each section (template, script and style) must form its own clone group
/// when the identical text runs through all sections (issue #4251).
#[test]
fn identical_vue_sfcs_report_every_section() {
    let root = fixture_path("duplication-vue-sfc-sections");
    let config = create_config(root.clone());
    let files = fallow_core::discover::discover_files(&config);

    let report = fallow_engine::duplication::find_duplication(
        &root,
        &files,
        &fallow_config::DuplicationConfig::default(),
    );
    let ranges = vue_sfc_section_ranges(&root, &report);

    // `src/A.vue`: `<template>` 1-34, `<script>` 36-88, `<style>` 90-158.
    let covers = |first: usize, last: usize| {
        ranges
            .iter()
            .any(|&(start, end)| start <= first && end >= last)
    };
    assert!(covers(2, 33), "template body is not reported: {ranges:?}");
    assert!(covers(37, 87), "script body is not reported: {ranges:?}");
    assert!(covers(91, 157), "style body is not reported: {ranges:?}");
    assert!(
        ranges
            .iter()
            .all(|&(start, end)| end < 35 || (start > 35 && end < 89) || start > 89),
        "a clone group crosses a section border: {ranges:?}"
    );
}
