#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]
#![allow(
    clippy::significant_drop_tightening,
    reason = "the external Criterion macro owns the benchmark lifecycle"
)]

use std::fmt::Write as _;
use std::path::PathBuf;

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use fallow_config::{BoundaryConfig, FallowConfig, OutputFormat};
use tempfile::TempDir;

#[path = "../../benchmarks/benches/support/threads.rs"]
mod threads;

struct DuplicationInput {
    _temp_dir: TempDir,
    root: PathBuf,
    files: Vec<fallow_engine::discover::DiscoveredFile>,
    config: fallow_config::DuplicationConfig,
}

fn make_config(root: PathBuf) -> fallow_config::ResolvedConfig {
    FallowConfig {
        shared_state_allowlist: Vec::new(),
        type_aware: fallow_config::TypeAwareConfig::default(),
        schema: None,
        minimum_version: None,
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
        rules: fallow_config::RulesConfig::default(),
        boundaries: BoundaryConfig::default(),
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
    .resolve(
        root,
        OutputFormat::Human,
        threads::bench_threads(),
        true,
        true,
        None,
    )
}

/// Generate a synthetic project with duplicated code blocks for dupe detection benchmarks.
/// ~40% of files contain shared code blocks (each ~30 lines), rest is unique.
/// # Panics
///
/// Panics if temporary directory creation or file writes fail.
fn create_dupe_project(name: &str, file_count: usize) -> (TempDir, fallow_config::ResolvedConfig) {
    let temp_dir = tempfile::Builder::new()
        .prefix(&format!("fallow-bench-duplication-{name}-"))
        .tempdir()
        .unwrap();
    let root = temp_dir.path().to_path_buf();
    std::fs::create_dir_all(root.join("src")).unwrap();

    std::fs::write(
        root.join("package.json"),
        r#"{"name": "bench-duplication", "main": "src/index.ts"}"#,
    )
    .unwrap();

    let dupe_groups = file_count / 25;
    let blocks: Vec<String> = (0..dupe_groups)
        .map(|g| {
            let mut block = String::new();
            writeln!(
                &mut block,
                "export const processData_{g} = (input: string): Record<string, unknown> => {{"
            )
            .unwrap();
            block.push_str("  const result: Record<string, unknown> = {};\n");
            block.push_str("  const timestamp = Date.now();\n");
            writeln!(&mut block, "  const id = `item_${{timestamp}}_{g}`;").unwrap();
            block.push_str("  if (!input) {\n");
            writeln!(
                &mut block,
                "    throw new Error('Input is required for group {g}');"
            )
            .unwrap();
            block.push_str("  }\n");
            block.push_str("  result.id = id;\n");
            block.push_str("  result.status = 'active';\n");
            block.push_str("  result.createdAt = new Date(timestamp).toISOString();\n");
            block.push_str("  result.updatedAt = new Date(timestamp).toISOString();\n");
            for line in 0..18 {
                writeln!(
                    &mut block,
                    "  result.field_{line} = String(input).slice(0, {});",
                    10 + line * 3
                )
                .unwrap();
            }
            block.push_str("  return result;\n};\n");
            block
        })
        .collect();

    let dupe_file_count = file_count * 2 / 5;
    for i in 0..file_count {
        let mut content = String::new();
        writeln!(
            &mut content,
            "export const unique_{i} = (v: string): string => `${{v}}_{i}`;\n"
        )
        .unwrap();
        if i < dupe_file_count && !blocks.is_empty() {
            let group = i % blocks.len();
            content.push_str(&blocks[group]);
            content.push('\n');
        }
        writeln!(&mut content, "export const helper_{i} = {i};").unwrap();
        std::fs::write(root.join(format!("src/module{i}.ts")), content).unwrap();
    }

    std::fs::write(root.join("src/index.ts"), "export const main = true;\n").unwrap();

    let config = make_config(root);
    (temp_dir, config)
}

fn create_duplication_input(name: &str, file_count: usize) -> DuplicationInput {
    let (temp_dir, resolved_config) = create_dupe_project(name, file_count);
    let files = fallow_core::discover::discover_files(&resolved_config);
    DuplicationInput {
        _temp_dir: temp_dir,
        root: resolved_config.root,
        files,
        config: fallow_config::DuplicationConfig::default(),
    }
}

fn bench_duplication_pipeline(c: &mut Criterion) {
    let mut group = c.benchmark_group("duplication_pipeline");

    group.bench_function("duplication_full_pipeline_1000_files", |bencher| {
        bencher.iter_batched_ref(
            || create_duplication_input("1000", 1000),
            |input| {
                fallow_engine::duplication::find_duplication(
                    &input.root,
                    &input.files,
                    &input.config,
                )
            },
            BatchSize::LargeInput,
        );
    });

    group.bench_function("duplication_full_pipeline_5000_files", |bencher| {
        bencher.iter_batched_ref(
            || create_duplication_input("5000", 5000),
            |input| {
                fallow_engine::duplication::find_duplication(
                    &input.root,
                    &input.files,
                    &input.config,
                )
            },
            BatchSize::LargeInput,
        );
    });

    group.finish();
}

criterion_group!(benches, bench_duplication_pipeline);
criterion_main!(benches);
