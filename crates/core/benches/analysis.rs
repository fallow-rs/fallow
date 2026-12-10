#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]
#![allow(
    clippy::significant_drop_tightening,
    reason = "the external Criterion macro owns the benchmark lifecycle"
)]
#![expect(
    deprecated,
    reason = "Core-internal policy: benchmark exercises the workspace path-dep fallow_core::analyze surface"
)]

use std::path::PathBuf;

use criterion::{BatchSize, BenchmarkId, Criterion, criterion_group, criterion_main};
use rustc_hash::FxHashSet;
use tempfile::TempDir;

mod helpers;

struct ParseFileInput {
    _temp_dir: TempDir,
    file: fallow_core::discover::DiscoveredFile,
}

struct ConfigInput {
    _temp_dir: TempDir,
    config: fallow_config::ResolvedConfig,
}

fn create_parse_file_input() -> ParseFileInput {
    let temp_dir = tempfile::Builder::new()
        .prefix("fallow-bench-parse-")
        .tempdir()
        .unwrap();

    let test_file = temp_dir.path().join("bench.ts");
    std::fs::write(
        &test_file,
        r"
import { useState, useEffect, useCallback, useMemo } from 'react';
import type { FC, ReactNode, MouseEvent } from 'react';
import * as lodash from 'lodash';
import axios from 'axios';

export interface Props {
    name: string;
    age: number;
    children?: ReactNode;
}

export type Status = 'active' | 'inactive' | 'pending';

export enum Color {
    Red = 'red',
    Green = 'green',
    Blue = 'blue',
}

export class UserService {
    private baseUrl: string;

    constructor(baseUrl: string) {
        this.baseUrl = baseUrl;
    }

    async getUser(id: number) {
        return axios.get(`${this.baseUrl}/users/${id}`);
    }

    async listUsers() {
        return axios.get(`${this.baseUrl}/users`);
    }
}

export const useUser = (id: number) => {
    const [user, setUser] = useState(null);
    const [loading, setLoading] = useState(true);

    useEffect(() => {
        const service = new UserService('/api');
        service.getUser(id).then(res => {
            setUser(res.data);
            setLoading(false);
        });
    }, [id]);

    return { user, loading };
};

export const formatName = (first: string, last: string): string => {
    return `${first} ${last}`;
};

export const capitalize = (s: string): string => {
    return s.charAt(0).toUpperCase() + s.slice(1);
};

export default function App({ name, age }: Props) {
    const { user, loading } = useUser(1);
    const fullName = useMemo(() => formatName(name, 'Doe'), [name]);

    const handleClick = useCallback((e: MouseEvent) => {
        console.log(e);
    }, []);

    if (loading) return null;

    return null;
}
",
    )
    .unwrap();

    let file = fallow_core::discover::DiscoveredFile {
        id: fallow_core::discover::FileId(0),
        path: test_file.clone(),
        size_bytes: std::fs::metadata(&test_file).unwrap().len(),
    };

    ParseFileInput {
        _temp_dir: temp_dir,
        file,
    }
}

fn parse_single_file(c: &mut Criterion) {
    c.bench_function("parse_single_file", |bencher| {
        bencher.iter_batched_ref(
            create_parse_file_input,
            |input| fallow_core::extract::parse_single_file(&input.file),
            BatchSize::LargeInput,
        );
    });
}

fn create_full_pipeline_input() -> ConfigInput {
    let temp_dir = tempfile::Builder::new()
        .prefix("fallow-bench-project-")
        .tempdir()
        .unwrap();
    let root = temp_dir.path().to_path_buf();
    std::fs::create_dir_all(root.join("src")).unwrap();

    std::fs::write(
        root.join("package.json"),
        r#"{"name": "bench-project", "main": "src/index.ts", "dependencies": {"react": "^18"}}"#,
    )
    .unwrap();

    for i in 0..10 {
        let content = format!(
            r"
export const value{i} = {i};
export function fn{i}() {{ return {i}; }}
export type Type{i} = {{ value: number }};
"
        );
        std::fs::write(root.join(format!("src/module{i}.ts")), content).unwrap();
    }

    let imports: Vec<String> = (0..5)
        .map(|i| format!("import {{ value{i} }} from './module{i}';"))
        .collect();
    let uses: Vec<String> = (0..5).map(|i| format!("console.log(value{i});")).collect();
    std::fs::write(
        root.join("src/index.ts"),
        format!("{}\n{}\n", imports.join("\n"), uses.join("\n")),
    )
    .unwrap();

    let config = helpers::create_test_config(root);

    ConfigInput {
        _temp_dir: temp_dir,
        config,
    }
}

fn full_pipeline_10_files(c: &mut Criterion) {
    c.bench_function("full_pipeline_10_files", |bencher| {
        bencher.iter_batched_ref(
            create_full_pipeline_input,
            |input| fallow_core::analyze(&input.config),
            BatchSize::LargeInput,
        );
    });
}

/// Packages of the plugin workspace fixture.
const PLUGIN_WORKSPACE_PACKAGE_COUNT: usize = 60;

fn full_pipeline_plugin_workspace_60_packages(c: &mut Criterion) {
    c.bench_function("full_pipeline_plugin_workspace_60_packages", |bencher| {
        bencher.iter_batched_ref(
            || {
                let (temp_dir, config) =
                    helpers::create_plugin_workspace_project(PLUGIN_WORKSPACE_PACKAGE_COUNT);
                ConfigInput {
                    _temp_dir: temp_dir,
                    config,
                }
            },
            |input| fallow_core::analyze(&input.config),
            BatchSize::LargeInput,
        );
    });
}

fn create_synthetic_config_input(name: &str, file_count: usize) -> ConfigInput {
    let (temp_dir, config) = helpers::create_synthetic_project(name, file_count);
    ConfigInput {
        _temp_dir: temp_dir,
        config,
    }
}

fn full_pipeline_100_files(c: &mut Criterion) {
    c.bench_function("full_pipeline_100_files", |bencher| {
        bencher.iter_batched_ref(
            || create_synthetic_config_input("100", 100),
            |input| fallow_core::analyze(&input.config),
            BatchSize::LargeInput,
        );
    });
}

fn full_pipeline_1000_files(c: &mut Criterion) {
    c.bench_function("full_pipeline_1000_files", |bencher| {
        bencher.iter_batched_ref(
            || create_synthetic_config_input("1000", 1000),
            |input| fallow_core::analyze(&input.config),
            BatchSize::LargeInput,
        );
    });
}

/// Modules and bindings of the multi-binding import fixture.
const MULTI_BINDING_MODULES: usize = 100;
const MULTI_BINDING_BINDINGS: usize = 6;

/// A project whose entry imports several bindings from each module in one
/// statement. The extractor keeps one import entry for each binding, so the
/// resolve step sees `MULTI_BINDING_MODULES * MULTI_BINDING_BINDINGS`
/// specifier requests for `MULTI_BINDING_MODULES` distinct specifiers.
fn create_multi_binding_input() -> ConfigInput {
    use std::fmt::Write as _;
    let temp_dir = tempfile::Builder::new()
        .prefix("fallow-bench-multi-binding-")
        .tempdir()
        .unwrap();
    let root = temp_dir.path().to_path_buf();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name": "bench-project", "main": "src/index.ts"}"#,
    )
    .unwrap();

    let mut imports = Vec::with_capacity(MULTI_BINDING_MODULES);
    let mut uses = Vec::with_capacity(MULTI_BINDING_MODULES);
    for i in 0..MULTI_BINDING_MODULES {
        let names: Vec<String> = (0..MULTI_BINDING_BINDINGS)
            .map(|b| format!("value{i}_{b}"))
            .collect();
        let mut exports = String::new();
        for (b, name) in names.iter().enumerate() {
            let _ = writeln!(exports, "export const {name} = {b};");
        }
        std::fs::write(root.join(format!("src/module{i}.ts")), exports).unwrap();
        imports.push(format!(
            "import {{ {} }} from './module{i}';",
            names.join(", ")
        ));
        uses.push(format!("console.log({});", names.join(", ")));
    }
    std::fs::write(
        root.join("src/index.ts"),
        format!("{}\n{}\n", imports.join("\n"), uses.join("\n")),
    )
    .unwrap();

    ConfigInput {
        _temp_dir: temp_dir,
        config: helpers::create_test_config(root),
    }
}

fn full_pipeline_multi_binding_imports(c: &mut Criterion) {
    c.bench_function("full_pipeline_multi_binding_imports", |bencher| {
        bencher.iter_batched_ref(
            create_multi_binding_input,
            |input| fallow_core::analyze(&input.config),
            BatchSize::LargeInput,
        );
    });
}

struct ReExportInput {
    files: Vec<fallow_core::discover::DiscoveredFile>,
    resolved_modules: Vec<fallow_core::resolve::ResolvedModule>,
    entry_points: Vec<fallow_core::discover::EntryPoint>,
}

fn create_named_re_export_stub_input(re_export_count: u32) -> ReExportInput {
    use fallow_core::discover::{DiscoveredFile, FileId};
    use fallow_core::extract::ReExportInfo;
    use fallow_core::resolve::{ResolveResult, ResolvedReExport};

    let path = PathBuf::from("/project/src/barrel.ts");
    let mut module = empty_resolved_module(FileId(0), path.clone());
    module.re_exports = (0..re_export_count)
        .map(|idx| ResolvedReExport {
            info: ReExportInfo {
                source: "./unresolved-source".to_string(),
                imported_name: format!("value{idx}"),
                exported_name: format!("value{idx}"),
                is_type_only: false,
                span: oxc_span::Span::default(),
                statement_span: oxc_span::Span::new(0, 0),
                source_span: oxc_span::Span::new(0, 0),
                visibility: fallow_core::extract::VisibilityTag::None,
                expected_unused_reason: None,
            },
            target: ResolveResult::Unresolvable("./unresolved-source".to_string()),
        })
        .collect();

    ReExportInput {
        files: vec![DiscoveredFile {
            id: FileId(0),
            path,
            size_bytes: 100,
        }],
        resolved_modules: vec![module],
        entry_points: Vec::new(),
    }
}

fn named_re_export_stub_build_5000(c: &mut Criterion) {
    c.bench_function("named_re_export_stub_build_5000", |bencher| {
        bencher.iter_batched_ref(
            || create_named_re_export_stub_input(5_000),
            |input| {
                std::hint::black_box(fallow_core::graph::ModuleGraph::build(
                    &input.resolved_modules,
                    &input.entry_points,
                    &input.files,
                ));
            },
            BatchSize::LargeInput,
        );
    });
}

fn named_re_export_stub_build_9(c: &mut Criterion) {
    c.bench_function("named_re_export_stub_build_9", |bencher| {
        bencher.iter_batched_ref(
            || create_named_re_export_stub_input(9),
            |input| {
                std::hint::black_box(fallow_core::graph::ModuleGraph::build(
                    &input.resolved_modules,
                    &input.entry_points,
                    &input.files,
                ));
            },
            BatchSize::LargeInput,
        );
    });
}

struct WorkspaceBucketInput {
    roots: Vec<PathBuf>,
    files: Vec<PathBuf>,
}

fn create_workspace_bucket_input(
    workspace_count: usize,
    files_per_workspace: usize,
    unmatched_files: usize,
) -> WorkspaceBucketInput {
    let roots: Vec<_> = (0..workspace_count)
        .map(|idx| PathBuf::from(format!("/repo/packages/workspace-{idx}")))
        .collect();
    let mut files = Vec::with_capacity(workspace_count * files_per_workspace + unmatched_files);
    for (idx, root) in roots.iter().enumerate() {
        for file_idx in 0..files_per_workspace {
            files.push(root.join(format!("src/feature-{idx}/file-{file_idx}.ts")));
        }
    }
    for file_idx in 0..unmatched_files {
        files.push(PathBuf::from(format!("/repo/tools/file-{file_idx}.ts")));
    }
    WorkspaceBucketInput { roots, files }
}

fn workspace_file_bucketing(c: &mut Criterion) {
    let mut group = c.benchmark_group("workspace_file_bucketing");
    for (name, workspace_count, files_per_workspace, unmatched_files) in [
        ("small", 8, 16, 0),
        ("flat", 256, 100, 0),
        ("unmatched", 256, 0, 10_000),
    ] {
        let input =
            create_workspace_bucket_input(workspace_count, files_per_workspace, unmatched_files);
        group.bench_with_input(
            BenchmarkId::new(name, input.files.len()),
            &input,
            |b, input| {
                b.iter(|| {
                    std::hint::black_box(fallow_core::benchmark_bucket_files_by_workspace(
                        &input.roots,
                        &input.files,
                    ));
                });
            },
        );
    }
    group.finish();
}

const NAMESPACE_TARGET_COUNT: u32 = 192;
const NAMESPACE_CONSUMERS_PER_TARGET: u32 = 6;
const NAMESPACE_EXPORTS_PER_TARGET: u32 = 8;

fn empty_resolved_module(
    file_id: fallow_core::discover::FileId,
    path: PathBuf,
) -> fallow_core::resolve::ResolvedModule {
    fallow_core::resolve::ResolvedModule {
        file_id,
        path,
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
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "benchmark fixture setup is intentionally kept together"
)]
fn create_namespace_re_export_input() -> ReExportInput {
    use fallow_core::discover::{DiscoveredFile, FileId};
    use fallow_core::extract::{
        ExportInfo, ExportName, ImportInfo, ImportedName, MemberAccess, ReExportInfo, VisibilityTag,
    };
    use fallow_core::resolve::{ResolveResult, ResolvedImport, ResolvedReExport};

    let barrel_start = NAMESPACE_TARGET_COUNT;
    let outer_start = barrel_start + NAMESPACE_TARGET_COUNT;
    let consumer_start = outer_start + NAMESPACE_TARGET_COUNT;
    let total_files = consumer_start + NAMESPACE_TARGET_COUNT * NAMESPACE_CONSUMERS_PER_TARGET;
    let mut files = Vec::with_capacity(total_files as usize);
    let mut resolved_modules = Vec::with_capacity(total_files as usize);

    let mut push_file = |id: u32, path: PathBuf, module: fallow_core::resolve::ResolvedModule| {
        files.push(DiscoveredFile {
            id: FileId(id),
            path,
            size_bytes: 100,
        });
        resolved_modules.push(module);
    };

    for target in 0..NAMESPACE_TARGET_COUNT {
        let path = PathBuf::from(format!("/project/src/target-{target}.ts"));
        let mut module = empty_resolved_module(FileId(target), path.clone());
        module.exports = (0..NAMESPACE_EXPORTS_PER_TARGET)
            .map(|member| ExportInfo {
                name: ExportName::Named(format!("member{member}")),
                local_name: Some(format!("member{member}")),
                is_type_only: false,
                visibility: VisibilityTag::None,
                expected_unused_reason: None,
                span: oxc_span::Span::new(member * 10, member * 10 + 5),
                members: vec![],
                is_side_effect_used: false,
                super_class: None,
                deprecated: false,
                deprecated_reason: None,
            })
            .collect();
        push_file(target, path, module);
    }

    for target in 0..NAMESPACE_TARGET_COUNT {
        let id = barrel_start + target;
        let path = PathBuf::from(format!("/project/src/namespace-{target}.ts"));
        let mut module = empty_resolved_module(FileId(id), path.clone());
        module.re_exports.push(ResolvedReExport {
            info: ReExportInfo {
                source: format!("./target-{target}"),
                imported_name: "*".to_string(),
                exported_name: format!("Ns{target}"),
                is_type_only: false,
                span: oxc_span::Span::default(),
                statement_span: oxc_span::Span::new(0, 0),
                source_span: oxc_span::Span::new(0, 0),
                visibility: VisibilityTag::None,
                expected_unused_reason: None,
            },
            target: ResolveResult::InternalModule(FileId(target)),
        });
        push_file(id, path, module);
    }

    for target in 0..NAMESPACE_TARGET_COUNT {
        let id = outer_start + target;
        let path = PathBuf::from(format!("/project/src/outer-{target}.ts"));
        let mut module = empty_resolved_module(FileId(id), path.clone());
        module.re_exports.push(ResolvedReExport {
            info: ReExportInfo {
                source: format!("./namespace-{target}"),
                imported_name: format!("Ns{target}"),
                exported_name: format!("PublicNs{target}"),
                is_type_only: false,
                span: oxc_span::Span::default(),
                statement_span: oxc_span::Span::new(0, 0),
                source_span: oxc_span::Span::new(0, 0),
                visibility: VisibilityTag::None,
                expected_unused_reason: None,
            },
            target: ResolveResult::InternalModule(FileId(barrel_start + target)),
        });
        push_file(id, path, module);
    }

    for target in 0..NAMESPACE_TARGET_COUNT {
        for consumer in 0..NAMESPACE_CONSUMERS_PER_TARGET {
            let id = consumer_start + target * NAMESPACE_CONSUMERS_PER_TARGET + consumer;
            let path = PathBuf::from(format!("/project/src/consumer-{target}-{consumer}.ts"));
            let local_name = format!("namespace{target}");
            let mut module = empty_resolved_module(FileId(id), path.clone());
            module.resolved_imports.push(ResolvedImport {
                info: ImportInfo {
                    source: format!("./outer-{target}"),
                    imported_name: ImportedName::Named(format!("PublicNs{target}")),
                    local_name: local_name.clone(),
                    is_type_only: false,
                    is_type_only_star: false,
                    from_style: false,
                    span: oxc_span::Span::new(0, 10),
                    source_span: oxc_span::Span::default(),
                    statement_span: oxc_span::Span::default(),
                },
                target: ResolveResult::InternalModule(FileId(outer_start + target)),
            });
            if consumer == 0 {
                module.whole_object_uses = vec![local_name].into();
            } else {
                module.member_accesses = vec![MemberAccess {
                    object: local_name,
                    member: format!("member{}", consumer % NAMESPACE_EXPORTS_PER_TARGET),
                }]
                .into();
            }
            push_file(id, path, module);
        }
    }

    ReExportInput {
        files,
        resolved_modules,
        entry_points: vec![],
    }
}

fn namespace_re_export_propagation(c: &mut Criterion) {
    c.bench_function("namespace_re_export_propagation", |bencher| {
        bencher.iter_batched_ref(
            create_namespace_re_export_input,
            |input| {
                std::hint::black_box(fallow_core::graph::ModuleGraph::build(
                    &input.resolved_modules,
                    &input.entry_points,
                    &input.files,
                ))
            },
            BatchSize::LargeInput,
        );
    });
}

const EFFECTIVE_EXPORT_WIDTH: u32 = 256;
const EFFECTIVE_EXPORT_DEPTH: u32 = 16;
const EFFECTIVE_EXPORT_FAN_IN: u32 = 16;

fn effective_export_info(name: &str, slot: u32) -> fallow_core::extract::ExportInfo {
    use fallow_core::extract::{ExportName, VisibilityTag};

    fallow_core::extract::ExportInfo {
        name: ExportName::Named(name.to_string()),
        local_name: Some(name.to_string()),
        is_type_only: false,
        visibility: VisibilityTag::None,
        expected_unused_reason: None,
        span: oxc_span::Span::new(slot * 10, slot * 10 + 5),
        members: vec![],
        is_side_effect_used: false,
        super_class: None,
        deprecated: false,
        deprecated_reason: None,
    }
}

fn star_re_export(source: fallow_core::discover::FileId) -> fallow_core::resolve::ResolvedReExport {
    use fallow_core::extract::ReExportInfo;
    use fallow_core::resolve::{ResolveResult, ResolvedReExport};

    ResolvedReExport {
        info: ReExportInfo {
            source: format!("./module-{}", source.0),
            imported_name: "*".to_string(),
            exported_name: "*".to_string(),
            is_type_only: false,
            span: oxc_span::Span::default(),
            statement_span: oxc_span::Span::default(),
            source_span: oxc_span::Span::default(),
            visibility: fallow_core::extract::VisibilityTag::None,
            expected_unused_reason: None,
        },
        target: ResolveResult::InternalModule(source),
    }
}

fn effective_export_files(count: u32) -> Vec<fallow_core::discover::DiscoveredFile> {
    use fallow_core::discover::{DiscoveredFile, FileId};

    (0..count)
        .map(|id| DiscoveredFile {
            id: FileId(id),
            path: PathBuf::from(format!("/project/src/module-{id}.ts")),
            size_bytes: 100,
        })
        .collect()
}

fn create_effective_export_star_chain_input() -> ReExportInput {
    use fallow_core::discover::FileId;

    let files = effective_export_files(EFFECTIVE_EXPORT_DEPTH + 1);
    let mut resolved_modules: Vec<_> = files
        .iter()
        .map(|file| empty_resolved_module(file.id, file.path.clone()))
        .collect();
    resolved_modules[0].exports = (0..EFFECTIVE_EXPORT_WIDTH)
        .map(|slot| effective_export_info(&format!("symbol{slot}"), slot))
        .collect();
    for barrel in 1..=EFFECTIVE_EXPORT_DEPTH {
        resolved_modules[barrel as usize]
            .re_exports
            .push(star_re_export(FileId(barrel - 1)));
    }

    ReExportInput {
        files,
        resolved_modules,
        entry_points: vec![],
    }
}

fn create_effective_export_ambiguous_fan_in_input() -> ReExportInput {
    use fallow_core::discover::FileId;

    let barrel = EFFECTIVE_EXPORT_FAN_IN;
    let files = effective_export_files(barrel + 1);
    let mut resolved_modules: Vec<_> = files
        .iter()
        .map(|file| empty_resolved_module(file.id, file.path.clone()))
        .collect();
    for source in 0..EFFECTIVE_EXPORT_FAN_IN {
        resolved_modules[source as usize].exports = (0..EFFECTIVE_EXPORT_WIDTH)
            .map(|slot| effective_export_info(&format!("symbol{slot}"), slot))
            .collect();
        resolved_modules[barrel as usize]
            .re_exports
            .push(star_re_export(FileId(source)));
    }

    ReExportInput {
        files,
        resolved_modules,
        entry_points: vec![],
    }
}

fn build_effective_export_graph(input: &ReExportInput) -> fallow_core::graph::ModuleGraph {
    fallow_core::graph::ModuleGraph::build(
        &input.resolved_modules,
        &input.entry_points,
        &input.files,
    )
}

fn effective_export_star_chain_build(c: &mut Criterion) {
    c.bench_function("effective_export_star_chain_build", |bencher| {
        bencher.iter_batched_ref(
            create_effective_export_star_chain_input,
            |input| std::hint::black_box(build_effective_export_graph(input)),
            BatchSize::LargeInput,
        );
    });
}

fn effective_export_ambiguous_star_fan_in_build(c: &mut Criterion) {
    c.bench_function("effective_export_ambiguous_star_fan_in_build", |bencher| {
        bencher.iter_batched_ref(
            create_effective_export_ambiguous_fan_in_input,
            |input| std::hint::black_box(build_effective_export_graph(input)),
            BatchSize::LargeInput,
        );
    });
}

fn effective_export_resolution_queries(c: &mut Criterion) {
    use fallow_core::graph::ExportNamespace;

    let input = create_effective_export_star_chain_input();
    let graph = build_effective_export_graph(&input);
    let barrel = fallow_core::discover::FileId(EFFECTIVE_EXPORT_DEPTH);
    let names: Vec<_> = (0..EFFECTIVE_EXPORT_WIDTH)
        .map(|slot| format!("symbol{slot}"))
        .collect();
    c.bench_function("effective_export_resolution_queries", |bencher| {
        bencher.iter(|| {
            for name in &names {
                std::hint::black_box(graph.resolve_export(barrel, name, ExportNamespace::Value));
                std::hint::black_box(graph.resolve_export(barrel, name, ExportNamespace::Type));
            }
            std::hint::black_box(graph.resolve_export(barrel, "missing", ExportNamespace::Value));
            std::hint::black_box(graph.resolve_export(barrel, "default", ExportNamespace::Value));
        });
    });
}

fn effective_export_cache_round_trip(c: &mut Criterion) {
    let input = create_effective_export_star_chain_input();
    let graph = build_effective_export_graph(&input);
    c.bench_function("effective_export_cache_round_trip", |bencher| {
        bencher.iter(|| {
            let encoded = postcard::to_allocvec(&graph).expect("encode benchmark graph");
            std::hint::black_box(encoded.len());
            let decoded: fallow_core::graph::ModuleGraph =
                postcard::from_bytes(&encoded).expect("decode benchmark graph");
            std::hint::black_box(decoded);
        });
    });
}

#[expect(
    clippy::too_many_lines,
    reason = "benchmark fixture setup is intentionally kept together"
)]
fn create_namespace_object_alias_input() -> ReExportInput {
    use fallow_core::discover::{DiscoveredFile, FileId};
    use fallow_core::extract::{
        ExportInfo, ExportName, ImportInfo, ImportedName, MemberAccess, ReExportInfo, VisibilityTag,
    };
    use fallow_core::resolve::{ResolveResult, ResolvedImport, ResolvedReExport};
    use fallow_types::extract::NamespaceObjectAlias;

    let alias_start = NAMESPACE_TARGET_COUNT;
    let outer_start = alias_start + NAMESPACE_TARGET_COUNT;
    let consumer_start = outer_start + NAMESPACE_TARGET_COUNT;
    let total_files = consumer_start + NAMESPACE_TARGET_COUNT * NAMESPACE_CONSUMERS_PER_TARGET;
    let mut files = Vec::with_capacity(total_files as usize);
    let mut resolved_modules = Vec::with_capacity(total_files as usize);

    let mut push_file = |id: u32, path: PathBuf, module: fallow_core::resolve::ResolvedModule| {
        files.push(DiscoveredFile {
            id: FileId(id),
            path,
            size_bytes: 100,
        });
        resolved_modules.push(module);
    };

    for target in 0..NAMESPACE_TARGET_COUNT {
        let path = PathBuf::from(format!("/project/src/alias-target-{target}.ts"));
        let mut module = empty_resolved_module(FileId(target), path.clone());
        module.exports = (0..NAMESPACE_EXPORTS_PER_TARGET)
            .map(|member| ExportInfo {
                name: ExportName::Named(format!("member{member}")),
                local_name: Some(format!("member{member}")),
                is_type_only: false,
                visibility: VisibilityTag::None,
                expected_unused_reason: None,
                span: oxc_span::Span::new(member * 10, member * 10 + 5),
                members: vec![],
                is_side_effect_used: false,
                super_class: None,
                deprecated: false,
                deprecated_reason: None,
            })
            .collect();
        push_file(target, path, module);
    }

    for target in 0..NAMESPACE_TARGET_COUNT {
        let id = alias_start + target;
        let path = PathBuf::from(format!("/project/src/alias-{target}.ts"));
        let namespace_local = format!("namespace{target}");
        let mut module = empty_resolved_module(FileId(id), path.clone());
        module.resolved_imports.push(ResolvedImport {
            info: ImportInfo {
                source: format!("./alias-target-{target}"),
                imported_name: ImportedName::Namespace,
                local_name: namespace_local.clone(),
                is_type_only: false,
                is_type_only_star: false,
                from_style: false,
                span: oxc_span::Span::new(0, 10),
                source_span: oxc_span::Span::default(),
                statement_span: oxc_span::Span::default(),
            },
            target: ResolveResult::InternalModule(FileId(target)),
        });
        module.namespace_object_aliases.push(NamespaceObjectAlias {
            via_export_name: format!("Api{target}"),
            suffix: "namespace".to_string(),
            namespace_local,
        });
        push_file(id, path, module);
    }

    for target in 0..NAMESPACE_TARGET_COUNT {
        let id = outer_start + target;
        let path = PathBuf::from(format!("/project/src/alias-outer-{target}.ts"));
        let mut module = empty_resolved_module(FileId(id), path.clone());
        module.re_exports.push(ResolvedReExport {
            info: ReExportInfo {
                source: format!("./alias-{target}"),
                imported_name: format!("Api{target}"),
                exported_name: format!("PublicApi{target}"),
                is_type_only: false,
                span: oxc_span::Span::default(),
                statement_span: oxc_span::Span::new(0, 0),
                source_span: oxc_span::Span::new(0, 0),
                visibility: VisibilityTag::None,
                expected_unused_reason: None,
            },
            target: ResolveResult::InternalModule(FileId(alias_start + target)),
        });
        push_file(id, path, module);
    }

    for target in 0..NAMESPACE_TARGET_COUNT {
        for consumer in 0..NAMESPACE_CONSUMERS_PER_TARGET {
            let id = consumer_start + target * NAMESPACE_CONSUMERS_PER_TARGET + consumer;
            let path = PathBuf::from(format!(
                "/project/src/alias-consumer-{target}-{consumer}.ts"
            ));
            let local_name = format!("api{target}");
            let mut module = empty_resolved_module(FileId(id), path.clone());
            module.resolved_imports.push(ResolvedImport {
                info: ImportInfo {
                    source: format!("./alias-outer-{target}"),
                    imported_name: ImportedName::Named(format!("PublicApi{target}")),
                    local_name: local_name.clone(),
                    is_type_only: false,
                    is_type_only_star: false,
                    from_style: false,
                    span: oxc_span::Span::new(0, 10),
                    source_span: oxc_span::Span::default(),
                    statement_span: oxc_span::Span::default(),
                },
                target: ResolveResult::InternalModule(FileId(outer_start + target)),
            });
            module.member_accesses = vec![MemberAccess {
                object: format!("{local_name}.namespace"),
                member: format!("member{}", consumer % NAMESPACE_EXPORTS_PER_TARGET),
            }]
            .into();
            push_file(id, path, module);
        }
    }

    ReExportInput {
        files,
        resolved_modules,
        entry_points: vec![],
    }
}

fn namespace_object_alias_propagation(c: &mut Criterion) {
    c.bench_function("namespace_object_alias_propagation", |bencher| {
        bencher.iter_batched_ref(
            create_namespace_object_alias_input,
            |input| {
                std::hint::black_box(fallow_core::graph::ModuleGraph::build(
                    &input.resolved_modules,
                    &input.entry_points,
                    &input.files,
                ))
            },
            BatchSize::LargeInput,
        );
    });
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "bench file/span counts are trivially small"
)]
#[expect(
    clippy::too_many_lines,
    reason = "benchmark with extensive fixture setup"
)]
fn create_re_export_input() -> ReExportInput {
    use fallow_core::discover::{DiscoveredFile, EntryPoint, EntryPointSource, FileId};
    use fallow_core::extract::{
        ExportInfo, ExportName, ImportInfo, ImportedName, ReExportInfo, VisibilityTag,
    };
    use fallow_core::resolve::{ResolveResult, ResolvedImport, ResolvedModule, ResolvedReExport};

    let source_count = 20;
    let barrel_count = 10;
    let exports_per_source = 10;
    let total_files = 1 + barrel_count + source_count; // entry + barrels + sources

    let mut files: Vec<DiscoveredFile> = Vec::with_capacity(total_files);
    let mut resolved_modules: Vec<ResolvedModule> = Vec::with_capacity(total_files);

    let barrel_start: u32 = 1;
    let source_start: u32 = barrel_start + barrel_count as u32;

    files.push(DiscoveredFile {
        id: FileId(0),
        path: PathBuf::from("/project/src/entry.ts"),
        size_bytes: 100,
    });

    let entry_imports: Vec<ResolvedImport> = (0..barrel_count)
        .flat_map(|b| {
            let barrel_id = FileId(barrel_start + b as u32);
            (0..3).map(move |e| ResolvedImport {
                info: ImportInfo {
                    source: format!("./barrel{b}"),
                    imported_name: ImportedName::Named(format!("value{e}")),
                    local_name: format!("barrel{b}_value{e}"),
                    is_type_only: false,
                    is_type_only_star: false,
                    from_style: false,
                    span: oxc_span::Span::new(0, 10),
                    source_span: oxc_span::Span::default(),
                    statement_span: oxc_span::Span::default(),
                },
                target: ResolveResult::InternalModule(barrel_id),
            })
        })
        .collect();

    resolved_modules.push(ResolvedModule {
        file_id: FileId(0),
        path: PathBuf::from("/project/src/entry.ts"),
        exports: vec![].into(),
        re_exports: vec![],
        resolved_imports: entry_imports,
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
    });

    for b in 0..barrel_count {
        let barrel_id = FileId(barrel_start + b as u32);
        files.push(DiscoveredFile {
            id: barrel_id,
            path: PathBuf::from(format!("/project/src/barrel{b}.ts")),
            size_bytes: 50,
        });

        let mut re_exports: Vec<ResolvedReExport> = Vec::new();

        if b < barrel_count / 2 {
            let chained_barrel = barrel_count / 2 + (b % (barrel_count / 2));
            let chained_id = FileId(barrel_start + chained_barrel as u32);
            for e in 0..exports_per_source {
                re_exports.push(ResolvedReExport {
                    info: ReExportInfo {
                        source: format!("./barrel{chained_barrel}"),
                        imported_name: format!("value{e}"),
                        exported_name: format!("value{e}"),
                        is_type_only: false,
                        span: oxc_span::Span::default(),
                        statement_span: oxc_span::Span::new(0, 0),
                        source_span: oxc_span::Span::new(0, 0),
                        visibility: VisibilityTag::None,
                        expected_unused_reason: None,
                    },
                    target: ResolveResult::InternalModule(chained_id),
                });
            }
        } else {
            let src_a = (b * 2) % source_count;
            let src_b = (b * 2 + 1) % source_count;
            let src_a_id = FileId(source_start + src_a as u32);
            let src_b_id = FileId(source_start + src_b as u32);

            for e in 0..exports_per_source {
                re_exports.push(ResolvedReExport {
                    info: ReExportInfo {
                        source: format!("./source{src_a}"),
                        imported_name: format!("value{e}"),
                        exported_name: format!("value{e}"),
                        is_type_only: false,
                        span: oxc_span::Span::default(),
                        statement_span: oxc_span::Span::new(0, 0),
                        source_span: oxc_span::Span::new(0, 0),
                        visibility: VisibilityTag::None,
                        expected_unused_reason: None,
                    },
                    target: ResolveResult::InternalModule(src_a_id),
                });
                re_exports.push(ResolvedReExport {
                    info: ReExportInfo {
                        source: format!("./source{src_b}"),
                        imported_name: format!("fn{e}"),
                        exported_name: format!("fn{e}"),
                        is_type_only: false,
                        span: oxc_span::Span::default(),
                        statement_span: oxc_span::Span::new(0, 0),
                        source_span: oxc_span::Span::new(0, 0),
                        visibility: VisibilityTag::None,
                        expected_unused_reason: None,
                    },
                    target: ResolveResult::InternalModule(src_b_id),
                });
            }
        }

        resolved_modules.push(ResolvedModule {
            file_id: barrel_id,
            path: PathBuf::from(format!("/project/src/barrel{b}.ts")),
            exports: vec![].into(),
            re_exports,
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
        });
    }

    for s in 0..source_count {
        let source_id = FileId(source_start + s as u32);
        files.push(DiscoveredFile {
            id: source_id,
            path: PathBuf::from(format!("/project/src/source{s}.ts")),
            size_bytes: 200,
        });

        let exports: Vec<ExportInfo> = (0..exports_per_source)
            .flat_map(|e| {
                vec![
                    ExportInfo {
                        name: ExportName::Named(format!("value{e}")),
                        local_name: Some(format!("value{e}")),
                        is_type_only: false,
                        visibility: VisibilityTag::None,
                        expected_unused_reason: None,
                        span: oxc_span::Span::new(0, 20),
                        members: vec![],
                        is_side_effect_used: false,
                        super_class: None,
                        deprecated: false,
                        deprecated_reason: None,
                    },
                    ExportInfo {
                        name: ExportName::Named(format!("fn{e}")),
                        local_name: Some(format!("fn{e}")),
                        is_type_only: false,
                        visibility: VisibilityTag::None,
                        expected_unused_reason: None,
                        span: oxc_span::Span::new(25, 45),
                        members: vec![],
                        is_side_effect_used: false,
                        super_class: None,
                        deprecated: false,
                        deprecated_reason: None,
                    },
                ]
            })
            .collect();

        resolved_modules.push(ResolvedModule {
            file_id: source_id,
            path: PathBuf::from(format!("/project/src/source{s}.ts")),
            exports: exports.into(),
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
        });
    }

    let entry_points = vec![EntryPoint {
        path: PathBuf::from("/project/src/entry.ts"),
        source: EntryPointSource::PackageJsonMain,
    }];

    ReExportInput {
        files,
        resolved_modules,
        entry_points,
    }
}

fn resolve_re_export_chains(c: &mut Criterion) {
    c.bench_function("resolve_re_export_chains", |bencher| {
        bencher.iter_batched_ref(
            create_re_export_input,
            |input| {
                std::hint::black_box(fallow_core::graph::ModuleGraph::build(
                    &input.resolved_modules,
                    &input.entry_points,
                    &input.files,
                ))
            },
            BatchSize::LargeInput,
        );
    });
}

fn create_reverse_re_export_chain_input(chain_length: u32) -> ReExportInput {
    use fallow_core::discover::{DiscoveredFile, EntryPoint, EntryPointSource, FileId};
    use fallow_core::extract::{
        ExportInfo, ExportName, ImportInfo, ImportedName, ReExportInfo, VisibilityTag,
    };
    use fallow_core::resolve::{ResolveResult, ResolvedImport, ResolvedReExport};

    let mut files = Vec::with_capacity(chain_length as usize + 2);
    let mut resolved_modules = Vec::with_capacity(chain_length as usize + 2);

    let leaf_path = PathBuf::from("/project/src/leaf.ts");
    files.push(DiscoveredFile {
        id: FileId(0),
        path: leaf_path.clone(),
        size_bytes: 50,
    });
    let mut leaf = empty_resolved_module(FileId(0), leaf_path);
    leaf.exports = vec![ExportInfo {
        name: ExportName::Named("value".to_string()),
        local_name: Some("value".to_string()),
        is_type_only: false,
        visibility: VisibilityTag::None,
        expected_unused_reason: None,
        span: oxc_span::Span::default(),
        members: Vec::new(),
        is_side_effect_used: false,
        super_class: None,
        deprecated: false,
        deprecated_reason: None,
    }]
    .into();
    resolved_modules.push(leaf);

    for idx in 1..=chain_length {
        let path = PathBuf::from(format!("/project/src/barrel-{idx}.ts"));
        files.push(DiscoveredFile {
            id: FileId(idx),
            path: path.clone(),
            size_bytes: 50,
        });
        let mut barrel = empty_resolved_module(FileId(idx), path);
        barrel.re_exports.push(ResolvedReExport {
            info: ReExportInfo {
                source: format!("./barrel-{}", idx - 1),
                imported_name: "value".to_string(),
                exported_name: "value".to_string(),
                is_type_only: false,
                span: oxc_span::Span::default(),
                statement_span: oxc_span::Span::new(0, 0),
                source_span: oxc_span::Span::new(0, 0),
                visibility: VisibilityTag::None,
                expected_unused_reason: None,
            },
            target: ResolveResult::InternalModule(FileId(idx - 1)),
        });
        resolved_modules.push(barrel);
    }

    let consumer_id = FileId(chain_length + 1);
    let consumer_path = PathBuf::from("/project/src/consumer.ts");
    files.push(DiscoveredFile {
        id: consumer_id,
        path: consumer_path.clone(),
        size_bytes: 50,
    });
    let mut consumer = empty_resolved_module(consumer_id, consumer_path.clone());
    consumer.resolved_imports.push(ResolvedImport {
        info: ImportInfo {
            source: format!("./barrel-{chain_length}"),
            imported_name: ImportedName::Named("value".to_string()),
            local_name: "value".to_string(),
            is_type_only: false,
            is_type_only_star: false,
            from_style: false,
            span: oxc_span::Span::default(),
            source_span: oxc_span::Span::default(),
            statement_span: oxc_span::Span::default(),
        },
        target: ResolveResult::InternalModule(FileId(chain_length)),
    });
    resolved_modules.push(consumer);

    ReExportInput {
        files,
        resolved_modules,
        entry_points: vec![EntryPoint {
            path: consumer_path,
            source: EntryPointSource::PackageJsonMain,
        }],
    }
}

fn reverse_re_export_chain(c: &mut Criterion) {
    let mut group = c.benchmark_group("reverse_re_export_chain");
    for chain_length in [64_u32, 256] {
        group.bench_with_input(
            BenchmarkId::from_parameter(chain_length),
            &chain_length,
            |b, &chain_length| {
                b.iter_batched_ref(
                    || create_reverse_re_export_chain_input(chain_length),
                    |input| {
                        std::hint::black_box(fallow_core::graph::ModuleGraph::build(
                            &input.resolved_modules,
                            &input.entry_points,
                            &input.files,
                        ));
                    },
                    BatchSize::LargeInput,
                );
            },
        );
    }
    group.finish();
}

const STAR_MONOREPO_MODULES_PER_PACKAGE: u32 = 8;
const STAR_MONOREPO_EXPORTS_PER_MODULE: u32 = 8;

/// A monorepo where each package barrel `export *`s its modules, a root
/// barrel `export *`s every package barrel, and one entry imports a name
/// from each package through the root barrel. The work must grow linearly
/// with the package count; a superlinear ratio between sizes is the
/// barrel-heavy regression this guards.
fn create_star_barrel_monorepo_input(packages: u32) -> ReExportInput {
    use fallow_core::discover::{DiscoveredFile, EntryPoint, EntryPointSource, FileId};
    use fallow_core::extract::{ImportInfo, ImportedName};
    use fallow_core::resolve::{ResolveResult, ResolvedImport};

    let mut files = Vec::new();
    let mut resolved_modules = Vec::new();
    let mut push_module = |path: String| {
        let id = FileId(u32::try_from(files.len()).expect("fixture file count fits in u32"));
        let path = PathBuf::from(path);
        files.push(DiscoveredFile {
            id,
            path: path.clone(),
            size_bytes: 100,
        });
        resolved_modules.push(empty_resolved_module(id, path));
        id
    };

    let entry = push_module("/project/src/main.ts".to_string());
    let root_barrel = push_module("/project/packages/index.ts".to_string());
    let mut package_barrels = Vec::new();
    let mut package_modules = Vec::new();
    for package in 0..packages {
        let barrel = push_module(format!("/project/packages/p{package}/src/index.ts"));
        package_barrels.push(barrel);
        for module in 0..STAR_MONOREPO_MODULES_PER_PACKAGE {
            let id = push_module(format!("/project/packages/p{package}/src/m{module}.ts"));
            package_modules.push((package, module, barrel, id));
        }
    }

    for &(package, module, barrel, id) in &package_modules {
        resolved_modules[id.0 as usize].exports = (0..STAR_MONOREPO_EXPORTS_PER_MODULE)
            .map(|slot| effective_export_info(&format!("p{package}m{module}e{slot}"), slot))
            .collect();
        resolved_modules[barrel.0 as usize]
            .re_exports
            .push(star_re_export(id));
    }
    for &barrel in &package_barrels {
        resolved_modules[root_barrel.0 as usize]
            .re_exports
            .push(star_re_export(barrel));
    }
    resolved_modules[entry.0 as usize].resolved_imports = (0..packages)
        .map(|package| ResolvedImport {
            info: ImportInfo {
                source: "@project/packages".to_string(),
                imported_name: ImportedName::Named(format!("p{package}m0e0")),
                local_name: format!("p{package}m0e0"),
                is_type_only: false,
                is_type_only_star: false,
                from_style: false,
                span: oxc_span::Span::default(),
                source_span: oxc_span::Span::default(),
                statement_span: oxc_span::Span::default(),
            },
            target: ResolveResult::InternalModule(root_barrel),
        })
        .collect();

    ReExportInput {
        entry_points: vec![EntryPoint {
            path: files[entry.0 as usize].path.clone(),
            source: EntryPointSource::PackageJsonMain,
        }],
        files,
        resolved_modules,
    }
}

fn star_barrel_monorepo(c: &mut Criterion) {
    let mut group = c.benchmark_group("star_barrel_monorepo");
    for packages in [8_u32, 32, 128] {
        group.bench_with_input(
            BenchmarkId::from_parameter(packages),
            &packages,
            |b, &packages| {
                b.iter_batched_ref(
                    || create_star_barrel_monorepo_input(packages),
                    |input| std::hint::black_box(build_effective_export_graph(input)),
                    BatchSize::LargeInput,
                );
            },
        );
    }
    group.finish();
}

#[expect(
    clippy::too_many_lines,
    reason = "benchmark with extensive fixture setup"
)]
fn create_cache_round_trip_input() -> fallow_core::extract::ModuleInfo {
    use fallow_core::discover::FileId;
    use fallow_core::extract::{
        DynamicImportInfo, ExportInfo, ExportName, ImportInfo, ImportedName, MemberAccess,
        MemberInfo, MemberKind, ModuleInfo, ReExportInfo, RequireCallInfo, VisibilityTag,
    };

    ModuleInfo {
        exports: vec![
            ExportInfo {
                name: ExportName::Named("UserService".to_string()),
                local_name: Some("UserService".to_string()),
                is_type_only: false,
                visibility: VisibilityTag::None,
                expected_unused_reason: None,
                span: oxc_span::Span::new(100, 500),
                members: vec![
                    MemberInfo {
                        name: "getUser".to_string(),
                        kind: MemberKind::ClassMethod,
                        span: oxc_span::Span::new(200, 300),
                        has_decorator: false,
                        decorator_names: Vec::new(),
                        is_instance_returning_static: false,
                        is_self_returning: false,
                        override_base: None,
                        is_protected: false,
                        is_static: false,
                        pairs_with_symbol_dispose: false,
                    },
                    MemberInfo {
                        name: "listUsers".to_string(),
                        kind: MemberKind::ClassMethod,
                        span: oxc_span::Span::new(310, 400),
                        has_decorator: false,
                        decorator_names: Vec::new(),
                        is_instance_returning_static: false,
                        is_self_returning: false,
                        override_base: None,
                        is_protected: false,
                        is_static: false,
                        pairs_with_symbol_dispose: false,
                    },
                    MemberInfo {
                        name: "baseUrl".to_string(),
                        kind: MemberKind::ClassProperty,
                        span: oxc_span::Span::new(120, 150),
                        has_decorator: false,
                        decorator_names: Vec::new(),
                        is_instance_returning_static: false,
                        is_self_returning: false,
                        override_base: None,
                        is_protected: false,
                        is_static: false,
                        pairs_with_symbol_dispose: false,
                    },
                ],
                is_side_effect_used: false,
                super_class: None,
                deprecated: false,
                deprecated_reason: None,
            },
            ExportInfo {
                name: ExportName::Named("Status".to_string()),
                local_name: Some("Status".to_string()),
                is_type_only: false,
                visibility: VisibilityTag::None,
                expected_unused_reason: None,
                span: oxc_span::Span::new(550, 700),
                members: vec![
                    MemberInfo {
                        name: "Active".to_string(),
                        kind: MemberKind::EnumMember,
                        span: oxc_span::Span::new(570, 590),
                        has_decorator: false,
                        decorator_names: Vec::new(),
                        is_instance_returning_static: false,
                        is_self_returning: false,
                        override_base: None,
                        is_protected: false,
                        is_static: false,
                        pairs_with_symbol_dispose: false,
                    },
                    MemberInfo {
                        name: "Inactive".to_string(),
                        kind: MemberKind::EnumMember,
                        span: oxc_span::Span::new(595, 620),
                        has_decorator: false,
                        decorator_names: Vec::new(),
                        is_instance_returning_static: false,
                        is_self_returning: false,
                        override_base: None,
                        is_protected: false,
                        is_static: false,
                        pairs_with_symbol_dispose: false,
                    },
                    MemberInfo {
                        name: "Pending".to_string(),
                        kind: MemberKind::EnumMember,
                        span: oxc_span::Span::new(625, 650),
                        has_decorator: false,
                        decorator_names: Vec::new(),
                        is_instance_returning_static: false,
                        is_self_returning: false,
                        override_base: None,
                        is_protected: false,
                        is_static: false,
                        pairs_with_symbol_dispose: false,
                    },
                ],
                is_side_effect_used: false,
                super_class: None,
                deprecated: false,
                deprecated_reason: None,
            },
            ExportInfo {
                name: ExportName::Default,
                local_name: None,
                is_type_only: false,
                visibility: VisibilityTag::None,
                expected_unused_reason: None,
                span: oxc_span::Span::new(800, 1200),
                members: vec![],
                is_side_effect_used: false,
                super_class: None,
                deprecated: false,
                deprecated_reason: None,
            },
            ExportInfo {
                name: ExportName::Named("Props".to_string()),
                local_name: Some("Props".to_string()),
                is_type_only: true,
                visibility: VisibilityTag::None,
                expected_unused_reason: None,
                span: oxc_span::Span::new(10, 80),
                members: vec![],
                is_side_effect_used: false,
                super_class: None,
                deprecated: false,
                deprecated_reason: None,
            },
            ExportInfo {
                name: ExportName::Named("formatName".to_string()),
                local_name: Some("formatName".to_string()),
                is_type_only: false,
                visibility: VisibilityTag::None,
                expected_unused_reason: None,
                span: oxc_span::Span::new(720, 780),
                members: vec![],
                is_side_effect_used: false,
                super_class: None,
                deprecated: false,
                deprecated_reason: None,
            },
        ]
        .into(),
        imports: vec![
            ImportInfo {
                source: "react".to_string(),
                imported_name: ImportedName::Named("useState".to_string()),
                local_name: "useState".to_string(),
                is_type_only: false,
                is_type_only_star: false,
                from_style: false,
                span: oxc_span::Span::new(0, 50),
                source_span: oxc_span::Span::default(),
                statement_span: oxc_span::Span::default(),
            },
            ImportInfo {
                source: "react".to_string(),
                imported_name: ImportedName::Named("useEffect".to_string()),
                local_name: "useEffect".to_string(),
                is_type_only: false,
                is_type_only_star: false,
                from_style: false,
                span: oxc_span::Span::new(0, 50),
                source_span: oxc_span::Span::default(),
                statement_span: oxc_span::Span::default(),
            },
            ImportInfo {
                source: "react".to_string(),
                imported_name: ImportedName::Default,
                local_name: "React".to_string(),
                is_type_only: false,
                is_type_only_star: false,
                from_style: false,
                span: oxc_span::Span::new(55, 80),
                source_span: oxc_span::Span::default(),
                statement_span: oxc_span::Span::default(),
            },
            ImportInfo {
                source: "lodash".to_string(),
                imported_name: ImportedName::Namespace,
                local_name: "lodash".to_string(),
                is_type_only: false,
                is_type_only_star: false,
                from_style: false,
                span: oxc_span::Span::new(85, 110),
                source_span: oxc_span::Span::default(),
                statement_span: oxc_span::Span::default(),
            },
            ImportInfo {
                source: "./styles.css".to_string(),
                imported_name: ImportedName::SideEffect,
                local_name: String::new(),
                is_type_only: false,
                is_type_only_star: false,
                from_style: false,
                span: oxc_span::Span::new(115, 140),
                source_span: oxc_span::Span::default(),
                statement_span: oxc_span::Span::default(),
            },
            ImportInfo {
                source: "./types".to_string(),
                imported_name: ImportedName::Named("Config".to_string()),
                local_name: "Config".to_string(),
                is_type_only: true,
                is_type_only_star: false,
                from_style: false,
                span: oxc_span::Span::new(145, 180),
                source_span: oxc_span::Span::default(),
                statement_span: oxc_span::Span::default(),
            },
        ],
        re_exports: vec![
            ReExportInfo {
                source: "./utils".to_string(),
                imported_name: "capitalize".to_string(),
                exported_name: "capitalize".to_string(),
                is_type_only: false,
                span: oxc_span::Span::default(),
                statement_span: oxc_span::Span::new(0, 0),
                source_span: oxc_span::Span::new(0, 0),
                visibility: VisibilityTag::None,
                expected_unused_reason: None,
            },
            ReExportInfo {
                source: "./helpers".to_string(),
                imported_name: "*".to_string(),
                exported_name: "*".to_string(),
                is_type_only: false,
                span: oxc_span::Span::default(),
                statement_span: oxc_span::Span::new(0, 0),
                source_span: oxc_span::Span::new(0, 0),
                visibility: VisibilityTag::None,
                expected_unused_reason: None,
            },
        ],
        dynamic_imports: vec![DynamicImportInfo {
            source: "./lazy-component".to_string(),
            span: oxc_span::Span::new(900, 940),
            destructured_names: vec![],
            destructured_locals: Vec::new(),
            local_name: None,
            is_speculative: false,
            value_escapes: false,
        }],
        require_calls: vec![RequireCallInfo {
            source: "fs".to_string(),
            span: oxc_span::Span::new(950, 970),
            destructured_names: vec![],
            destructured_locals: Vec::new(),
            local_name: None,
            source_span: oxc_span::Span::default(),
            is_type_only: false,
        }],
        package_path_references: Box::default(),
        type_package_references: Box::default(),
        bin_path_references: Box::default(),
        package_resolve_sites: Box::default(),
        package_resolve_specifiers: Box::default(),
        member_accesses: vec![
            MemberAccess {
                object: "Status".to_string(),
                member: "Active".to_string(),
            },
            MemberAccess {
                object: "lodash".to_string(),
                member: "merge".to_string(),
            },
            MemberAccess {
                object: "console".to_string(),
                member: "log".to_string(),
            },
        ]
        .into(),
        content_hash: 0xDEAD_BEEF_CAFE_1234,
        line_offsets: vec![0],
        ..ModuleInfo::empty(FileId(0))
    }
}

fn cache_round_trip(c: &mut Criterion) {
    use fallow_core::cache::{cached_to_module, module_to_cached};
    use fallow_core::discover::FileId;
    use fallow_types::source_fingerprint::SourceFingerprint;

    c.bench_function("cache_round_trip", |bencher| {
        bencher.iter_batched_ref(
            create_cache_round_trip_input,
            |module| {
                let cached = module_to_cached(
                    module,
                    SourceFingerprint::new(0, 0),
                    fallow_core::extract::ParseNeeds {
                        complexity: false,
                        call_facts: false,
                        flags: true,
                        component_contracts: true,
                        security: true,
                    },
                );
                std::hint::black_box(cached_to_module(&cached, FileId(0)))
            },
            BatchSize::LargeInput,
        );
    });
}

/// Workspaces of the plugin-rule monorepo fixture.
const PLUGIN_RULE_WORKSPACES: usize = 96;
/// Modules of each workspace in the plugin-rule monorepo fixture.
const PLUGIN_RULE_MODULES: usize = 16;

/// A monorepo whose workspaces each depend on Next.js. Each workspace gets its
/// own copy of the Next.js `used_exports` rules, with the workspace path as
/// prefix. The used-export lookup of a module must not grow with the number
/// of workspaces (issue #5196).
fn create_plugin_rule_monorepo_input() -> ConfigInput {
    use std::fmt::Write as _;
    let temp_dir = tempfile::Builder::new()
        .prefix("fallow-bench-plugin-rules-")
        .tempdir()
        .unwrap();
    let root = temp_dir.path().to_path_buf();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"bench-root","private":true,"workspaces":["packages/*"]}"#,
    )
    .unwrap();
    for workspace in 0..PLUGIN_RULE_WORKSPACES {
        let dir = root.join(format!("packages/pkg{workspace:02}"));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("package.json"),
            format!(
                r#"{{"name":"@bench/pkg{workspace:02}","main":"src/index.ts","devDependencies":{{"next":"^15.0.0"}}}}"#
            ),
        )
        .unwrap();
        let mut index = String::new();
        for module in 0..PLUGIN_RULE_MODULES {
            std::fs::write(
                dir.join(format!("src/m{module}.ts")),
                format!(
                    "export const a{module} = {module};\nexport function b{module}() {{ return {module}; }}\n"
                ),
            )
            .unwrap();
            writeln!(index, "import './m{module}';").unwrap();
        }
        std::fs::write(dir.join("src/index.ts"), index).unwrap();
    }
    let config = helpers::create_test_config(root);
    ConfigInput {
        _temp_dir: temp_dir,
        config,
    }
}

fn full_pipeline_workspace_plugin_rules(c: &mut Criterion) {
    c.bench_function("full_pipeline_workspace_plugin_rules", |bencher| {
        bencher.iter_batched_ref(
            create_plugin_rule_monorepo_input,
            |input| fallow_core::analyze(&input.config),
            BatchSize::LargeInput,
        );
    });
}

const BANNED_EFFECT_FILES: usize = 200;
const BANNED_EFFECT_CALLEES_PER_FILE: usize = 40;

/// A call-dense project with one `banned-effect` rule and no `files` scope,
/// so the effect lookup runs for every call site of every module.
fn create_unscoped_banned_effect_input() -> ConfigInput {
    use std::fmt::Write as _;
    let temp_dir = tempfile::Builder::new()
        .prefix("fallow-bench-banned-effect-")
        .tempdir()
        .unwrap();
    let root = temp_dir.path().to_path_buf();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"bench-banned-effect","main":"src/index.ts","dependencies":{"axios":"^1","lodash":"^4"}}"#,
    )
    .unwrap();
    let mut index = String::new();
    for file in 0..BANNED_EFFECT_FILES {
        let mut source = String::from(
            "import axios from \"axios\";\nimport { get as pick } from \"lodash\";\nimport { readFile } from \"node:fs/promises\";\n",
        );
        writeln!(source, "export class Store{file} {{").unwrap();
        writeln!(source, "  run(input: any): void {{").unwrap();
        for call in 0..BANNED_EFFECT_CALLEES_PER_FILE {
            let line = match call % 5 {
                0 => format!("    this.editor.update{call}(input);"),
                1 => format!("    input.items{call}.map((item: any) => item.id);"),
                2 => format!("    pick(input, \"key{call}\");"),
                3 => format!("    window.state{call}.listeners.push(input);"),
                _ => format!("    console.debug(\"call-{call}\", input.value{call});"),
            };
            writeln!(source, "{line}").unwrap();
        }
        writeln!(source, "    fetch(\"/api/{file}\");").unwrap();
        writeln!(source, "    axios.get(\"/api/{file}\");").unwrap();
        writeln!(source, "    readFile(\"/tmp/{file}\");").unwrap();
        writeln!(source, "  }}\n}}").unwrap();
        std::fs::write(root.join(format!("src/store{file}.ts")), source).unwrap();
        writeln!(index, "export {{ Store{file} }} from './store{file}';").unwrap();
    }
    std::fs::write(root.join("src/index.ts"), index).unwrap();

    let mut config = helpers::create_test_config(root);
    config.rule_packs = vec![fallow_config::RulePackDef {
        schema: None,
        version: 1,
        name: "bench".to_string(),
        description: None,
        rules: vec![fallow_config::RulePackRule {
            id: "no-network".to_string(),
            kind: fallow_config::RulePackRuleKind::BannedEffect,
            callees: Vec::new(),
            specifiers: Vec::new(),
            allow_names: Vec::new(),
            effects: vec![fallow_config::EffectKind::Network],
            exports: Vec::new(),
            factories: Vec::new(),
            allowed_files: Vec::new(),
            unique_kinds: None,
            strict_provenance: false,
            no_exported_provers: None,
            no_proof_forging: None,
            proof_types: Vec::new(),
            proof_kinds: Vec::new(),
            ignore_type_only: false,
            files: Vec::new(),
            exclude: Vec::new(),
            zones: Vec::new(),
            message: None,
            severity: None,
        }],
    }];
    ConfigInput {
        _temp_dir: temp_dir,
        config,
    }
}

fn full_pipeline_unscoped_banned_effect(c: &mut Criterion) {
    let input = create_unscoped_banned_effect_input();
    let warmup = fallow_core::analyze(&input.config).unwrap();
    assert_eq!(
        warmup.policy_violations.len(),
        BANNED_EFFECT_FILES * 2,
        "each module reports its `fetch` and `axios.get` calls"
    );
    c.bench_function("full_pipeline_unscoped_banned_effect", |bencher| {
        bencher.iter_batched_ref(
            create_unscoped_banned_effect_input,
            |input| fallow_core::analyze(&input.config),
            BatchSize::LargeInput,
        );
    });
}

criterion_group!(
    benches,
    full_pipeline_plugin_workspace_60_packages,
    full_pipeline_unscoped_banned_effect,
    star_barrel_monorepo,
    full_pipeline_workspace_plugin_rules,
    parse_single_file,
    full_pipeline_10_files,
    full_pipeline_100_files,
    full_pipeline_1000_files,
    full_pipeline_multi_binding_imports,
    named_re_export_stub_build_5000,
    named_re_export_stub_build_9,
    workspace_file_bucketing,
    resolve_re_export_chains,
    reverse_re_export_chain,
    namespace_re_export_propagation,
    effective_export_star_chain_build,
    effective_export_ambiguous_star_fan_in_build,
    effective_export_resolution_queries,
    effective_export_cache_round_trip,
    namespace_object_alias_propagation,
    cache_round_trip
);
criterion_main!(benches);
