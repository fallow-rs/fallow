use rustc_hash::{FxHashMap, FxHashSet};
use std::path::PathBuf;

use fallow_config::{
    BoundaryCallsConfig, BoundaryConfig, BoundaryCoverageConfig, BoundaryZone, FallowConfig,
    ForbiddenCallRule, ForbiddenCallee, OutputFormat, ResolvedConfig, RulesConfig, Severity,
};
use fallow_types::extract::{CalleeUse, ImportInfo, ImportedName, ModuleInfo};

use crate::discover::{DiscoveredFile, EntryPoint, EntryPointSource, FileId};
use crate::graph::ModuleGraph;
use crate::resolve::ResolvedModule;
use crate::suppress::{Suppression, SuppressionContext};

use super::find_boundary_call_violations;

fn make_config(root: PathBuf, forbidden: Vec<ForbiddenCallRule>) -> ResolvedConfig {
    FallowConfig {
        rules: RulesConfig {
            boundary_violation: Severity::Error,
            ..RulesConfig::default()
        },
        boundaries: BoundaryConfig {
            coverage: BoundaryCoverageConfig::default(),
            calls: BoundaryCallsConfig { forbidden },
            preset: None,
            preset_public_files: false,
            zones: vec![
                BoundaryZone {
                    name: "domain".to_string(),
                    patterns: vec!["src/domain/**".to_string()],
                    auto_discover: vec![],
                    root: None,
                    public_files: vec![],
                },
                BoundaryZone {
                    name: "ui".to_string(),
                    patterns: vec!["src/ui/**".to_string()],
                    auto_discover: vec![],
                    root: None,
                    public_files: vec![],
                },
            ],
            rules: vec![],
        },
        ..Default::default()
    }
    .resolve(root, OutputFormat::Human, 1, true, true, None)
}

fn forbid(from: &str, callee: &str) -> ForbiddenCallRule {
    ForbiddenCallRule {
        from: from.to_string(),
        callee: ForbiddenCallee::Single(callee.to_string()),
    }
}

fn build_graph(root: &std::path::Path, file_names: &[&str]) -> ModuleGraph {
    let files: Vec<DiscoveredFile> = file_names
        .iter()
        .enumerate()
        .map(|(i, name)| DiscoveredFile {
            id: FileId(u32::try_from(i).expect("test file count fits u32")),
            path: root.join(name),
            size_bytes: 100,
        })
        .collect();

    // Every file is an entry point so reachability never hides a test file.
    let entry_points: Vec<EntryPoint> = files
        .iter()
        .map(|f| EntryPoint {
            path: f.path.clone(),
            source: EntryPointSource::ManualEntry,
        })
        .collect();

    let resolved: Vec<ResolvedModule> = files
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

    ModuleGraph::build(&resolved, &entry_points, &files)
}

fn module(file_id: u32, callee_uses: Vec<CalleeUse>, imports: Vec<ImportInfo>) -> ModuleInfo {
    ModuleInfo {
        imports,
        callee_uses,
        ..ModuleInfo::empty(FileId(file_id))
    }
}

fn callee(path: &str, span_start: u32) -> CalleeUse {
    CalleeUse {
        callee_path: path.to_string(),
        span_starts: vec![span_start],
        is_new: false,
        root_local: false,
    }
}

fn new_callee(path: &str, span_start: u32) -> CalleeUse {
    CalleeUse {
        is_new: true,
        ..callee(path, span_start)
    }
}

fn import(source: &str, imported: ImportedName, local: &str, is_type_only: bool) -> ImportInfo {
    ImportInfo {
        source: source.to_string(),
        imported_name: imported,
        local_name: local.to_string(),
        is_type_only,
        is_type_only_star: false,
        from_style: false,
        span: oxc_span::Span::new(0, 10),
        source_span: oxc_span::Span::new(0, 10),
        statement_span: oxc_span::Span::default(),
    }
}

#[test]
fn zoned_file_with_matching_written_path_fires_with_line_col() {
    let root = PathBuf::from("/tmp/boundary-calls-test");
    let config = make_config(root.clone(), vec![forbid("domain", "console.*")]);
    let graph = build_graph(&root, &["src/domain/rules.ts", "src/ui/App.tsx"]);
    let modules = vec![module(0, vec![callee("console.log", 25)], Vec::new())];
    let suppressions = SuppressionContext::empty();
    let offsets: Vec<u32> = vec![0, 10, 20, 30];
    let mut line_offsets = FxHashMap::default();
    line_offsets.insert(FileId(0), offsets.as_slice());

    let violations =
        find_boundary_call_violations(&graph, &modules, &config, &suppressions, &line_offsets);

    assert_eq!(violations.len(), 1);
    let v = &violations[0];
    assert!(v.path.ends_with("src/domain/rules.ts"));
    assert_eq!(v.line, 3);
    assert_eq!(v.col, 5);
    assert_eq!(v.zone, "domain");
    assert_eq!(v.callee, "console.log");
    assert_eq!(v.pattern, "console.*");
}

#[test]
fn new_form_reports_new_prefix_and_keeps_the_pattern_text() {
    let root = PathBuf::from("/tmp/boundary-calls-test");
    let config = make_config(root.clone(), vec![forbid("domain", "Date")]);
    let graph = build_graph(&root, &["src/domain/rules.ts", "src/ui/App.tsx"]);
    let modules = vec![module(
        0,
        vec![new_callee("Date", 0), callee("Date", 10)],
        Vec::new(),
    )];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_boundary_call_violations(&graph, &modules, &config, &suppressions, &line_offsets);

    let found: Vec<(&str, &str)> = violations
        .iter()
        .map(|v| (v.callee.as_str(), v.pattern.as_str()))
        .collect();
    assert_eq!(found, vec![("new Date", "Date"), ("Date", "Date")]);
}

#[test]
fn unzoned_file_is_quiet() {
    let root = PathBuf::from("/tmp/boundary-calls-test");
    let config = make_config(root.clone(), vec![forbid("domain", "console.*")]);
    let graph = build_graph(&root, &["src/other/util.ts"]);
    let modules = vec![module(0, vec![callee("console.log", 0)], Vec::new())];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_boundary_call_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    assert!(violations.is_empty());
}

#[test]
fn zone_without_matching_rule_is_quiet() {
    let root = PathBuf::from("/tmp/boundary-calls-test");
    let config = make_config(root.clone(), vec![forbid("domain", "console.*")]);
    let graph = build_graph(&root, &["src/ui/App.tsx"]);
    let modules = vec![module(0, vec![callee("console.log", 0)], Vec::new())];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_boundary_call_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    assert!(violations.is_empty());
}

#[test]
fn exact_pattern_does_not_substring_match() {
    let root = PathBuf::from("/tmp/boundary-calls-test");
    let config = make_config(root.clone(), vec![forbid("domain", "fetch")]);
    let graph = build_graph(&root, &["src/domain/api.ts"]);
    let modules = vec![module(
        0,
        vec![
            callee("myfetch", 0),
            callee("fetcher", 5),
            callee("fetch", 10),
        ],
        Vec::new(),
    )];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_boundary_call_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0].callee, "fetch");
}

#[test]
fn leading_wildcard_suffix_matches() {
    let root = PathBuf::from("/tmp/boundary-calls-test");
    let config = make_config(root.clone(), vec![forbid("domain", "*.innerHTML")]);
    let graph = build_graph(&root, &["src/domain/render.ts"]);
    let modules = vec![module(
        0,
        vec![callee("el.innerHTML", 0), callee("innerHTML", 5)],
        Vec::new(),
    )];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_boundary_call_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0].callee, "el.innerHTML");
}

#[test]
fn leading_wildcard_matches_this_rooted_and_injected_chains() {
    let root = PathBuf::from("/tmp/boundary-calls-test");
    let config = make_config(root.clone(), vec![forbid("domain", "*.booking.update")]);
    let graph = build_graph(&root, &["src/domain/service.ts"]);
    let modules = vec![module(
        0,
        vec![
            callee("this.prismaClient.booking.update", 0),
            callee("this.dbWrite.prisma.booking.update", 5),
            callee("deps.prismaClient.booking.update", 10),
            callee("this.prismaClient.user.update", 15),
        ],
        Vec::new(),
    )];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_boundary_call_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    let callees: Vec<_> = violations.iter().map(|v| v.callee.as_str()).collect();
    assert_eq!(
        callees,
        [
            "this.prismaClient.booking.update",
            "this.dbWrite.prisma.booking.update",
            "deps.prismaClient.booking.update",
        ]
    );
}

#[test]
fn canonical_match_for_named_import_with_node_prefix() {
    let root = PathBuf::from("/tmp/boundary-calls-test");
    let config = make_config(root.clone(), vec![forbid("domain", "child_process.*")]);
    let graph = build_graph(&root, &["src/domain/runner.ts"]);
    let modules = vec![module(
        0,
        vec![callee("execSync", 0)],
        vec![import(
            "node:child_process",
            ImportedName::Named("execSync".to_string()),
            "execSync",
            false,
        )],
    )];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_boundary_call_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0].callee, "execSync");
    assert_eq!(violations[0].pattern, "child_process.*");
}

#[test]
fn canonical_match_for_aliased_named_import_bare_specifier() {
    let root = PathBuf::from("/tmp/boundary-calls-test");
    let config = make_config(root.clone(), vec![forbid("domain", "child_process.exec")]);
    let graph = build_graph(&root, &["src/domain/runner.ts"]);
    let modules = vec![module(
        0,
        vec![callee("run", 0)],
        vec![import(
            "child_process",
            ImportedName::Named("exec".to_string()),
            "run",
            false,
        )],
    )];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_boundary_call_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0].callee, "run");
}

#[test]
fn canonical_match_for_namespace_import() {
    let root = PathBuf::from("/tmp/boundary-calls-test");
    let config = make_config(root.clone(), vec![forbid("domain", "child_process.*")]);
    let graph = build_graph(&root, &["src/domain/runner.ts"]);
    let modules = vec![module(
        0,
        vec![callee("cp.exec", 0)],
        vec![import(
            "node:child_process",
            ImportedName::Namespace,
            "cp",
            false,
        )],
    )];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_boundary_call_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0].callee, "cp.exec");
}

#[test]
fn relative_import_source_is_not_canonicalized() {
    let root = PathBuf::from("/tmp/boundary-calls-test");
    let config = make_config(root.clone(), vec![forbid("domain", "child_process.*")]);
    let graph = build_graph(&root, &["src/domain/runner.ts"]);
    // A local helper module that happens to bind the same local name; zone-to-
    // zone calls are the import rules' job, so no canonicalization happens.
    let modules = vec![module(
        0,
        vec![callee("execSync", 0)],
        vec![import(
            "./child_process",
            ImportedName::Named("execSync".to_string()),
            "execSync",
            false,
        )],
    )];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_boundary_call_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    assert!(violations.is_empty());
}

#[test]
fn type_only_import_is_not_canonicalized() {
    let root = PathBuf::from("/tmp/boundary-calls-test");
    let config = make_config(root.clone(), vec![forbid("domain", "child_process.*")]);
    let graph = build_graph(&root, &["src/domain/runner.ts"]);
    let modules = vec![module(
        0,
        vec![callee("execSync", 0)],
        vec![import(
            "node:child_process",
            ImportedName::Named("execSync".to_string()),
            "execSync",
            true,
        )],
    )];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_boundary_call_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    assert!(violations.is_empty());
}

#[test]
fn file_level_suppression_is_consumed() {
    let root = PathBuf::from("/tmp/boundary-calls-test");
    let config = make_config(root.clone(), vec![forbid("domain", "console.*")]);
    let graph = build_graph(&root, &["src/domain/rules.ts"]);
    let mut m = module(0, vec![callee("console.log", 0)], Vec::new());
    m.suppressions.push(Suppression::issue(
        0,
        1,
        crate::suppress::IssueKind::BoundaryViolation,
    ));
    let modules = vec![m];
    let suppressions = SuppressionContext::new(&modules);
    let line_offsets = FxHashMap::default();

    let violations =
        find_boundary_call_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    assert!(violations.is_empty());
}

#[test]
fn line_level_suppression_is_consumed() {
    let root = PathBuf::from("/tmp/boundary-calls-test");
    let config = make_config(root.clone(), vec![forbid("domain", "console.*")]);
    let graph = build_graph(&root, &["src/domain/rules.ts"]);
    // Offsets put span 25 on line 3; the suppression targets line 3.
    let mut m = module(0, vec![callee("console.log", 25)], Vec::new());
    m.suppressions.push(Suppression::issue(
        3,
        2,
        crate::suppress::IssueKind::BoundaryViolation,
    ));
    let modules = vec![m];
    let suppressions = SuppressionContext::new(&modules);
    let offsets: Vec<u32> = vec![0, 10, 20, 30];
    let mut line_offsets = FxHashMap::default();
    line_offsets.insert(FileId(0), offsets.as_slice());

    let violations =
        find_boundary_call_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    assert!(violations.is_empty());
}

#[test]
fn no_calls_config_returns_empty() {
    let root = PathBuf::from("/tmp/boundary-calls-test");
    let config = make_config(root.clone(), vec![]);
    let graph = build_graph(&root, &["src/domain/rules.ts"]);
    let modules = vec![module(0, vec![callee("console.log", 0)], Vec::new())];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_boundary_call_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    assert!(violations.is_empty());
}

#[test]
fn multiple_patterns_per_rule_all_apply() {
    let root = PathBuf::from("/tmp/boundary-calls-test");
    let config = make_config(
        root.clone(),
        vec![ForbiddenCallRule {
            from: "domain".to_string(),
            callee: ForbiddenCallee::Many(vec![
                "console.*".to_string(),
                "process.exit".to_string(),
            ]),
        }],
    );
    let graph = build_graph(&root, &["src/domain/rules.ts"]);
    let modules = vec![module(
        0,
        vec![callee("console.warn", 0), callee("process.exit", 5)],
        Vec::new(),
    )];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_boundary_call_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    assert_eq!(violations.len(), 2);
}

#[test]
fn rebound_callee_is_a_documented_false_negative() {
    // `import * as cp from "child_process"; const run = cp.exec; run()` only
    // captures the written callee `run`. The local binding is not an import,
    // so canonicalization finds no provenance and the call stays quiet. This
    // pins the documented direct-callee-only posture: laundered, injected,
    // and re-bound callees are out of scope by design.
    let root = PathBuf::from("/tmp/boundary-calls-test");
    let config = make_config(root.clone(), vec![forbid("domain", "child_process.*")]);
    let graph = build_graph(&root, &["src/domain/rules.ts"]);
    let modules = vec![module(
        0,
        vec![callee("run", 0)],
        vec![import(
            "child_process",
            ImportedName::Namespace,
            "cp",
            false,
        )],
    )];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_boundary_call_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    assert!(
        violations.is_empty(),
        "a re-bound callee has no import provenance and must not match: {violations:?}"
    );
}

#[test]
fn distinct_written_paths_for_same_canonical_callee_both_report() {
    // Extraction dedupes on the WRITTEN path, before canonicalization. Two
    // different written forms of the same canonical callee (`cp.exec` via the
    // namespace import and `execSync` via the named import) are distinct
    // callee uses and must each produce a finding.
    let root = PathBuf::from("/tmp/boundary-calls-test");
    let config = make_config(root.clone(), vec![forbid("domain", "child_process.*")]);
    let graph = build_graph(&root, &["src/domain/rules.ts"]);
    let modules = vec![module(
        0,
        vec![callee("cp.exec", 0), callee("execSync", 5)],
        vec![
            import("child_process", ImportedName::Namespace, "cp", false),
            import(
                "node:child_process",
                ImportedName::Named("execSync".to_string()),
                "execSync",
                false,
            ),
        ],
    )];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_boundary_call_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    assert_eq!(
        violations.len(),
        2,
        "dedup is per written path, not per canonical path: {violations:?}"
    );
    let callees: Vec<&str> = violations.iter().map(|v| v.callee.as_str()).collect();
    assert!(callees.contains(&"cp.exec"));
    assert!(callees.contains(&"execSync"));
}

#[test]
fn globalthis_prefixed_callee_matches_unprefixed_and_explicit_patterns() {
    let root = PathBuf::from("/tmp/boundary-calls-test");
    let config = make_config(
        root.clone(),
        vec![
            forbid("domain", "Math.random"),
            forbid("domain", "my-math.*"),
            forbid("ui", "globalThis.*"),
        ],
    );
    let graph = build_graph(
        &root,
        &[
            "src/domain/sim.ts",
            "src/ui/App.tsx",
            "src/domain/shadow.ts",
        ],
    );
    let modules = vec![
        module(
            0,
            vec![
                callee("globalThis.Math.random", 0),
                callee("window.Math.random", 5),
                callee("globalThis.Math.floor", 10),
            ],
            vec![import(
                "my-math",
                ImportedName::Named("Math".to_string()),
                "Math",
                false,
            )],
        ),
        module(
            1,
            vec![callee("globalThis.fetch", 0), callee("fetch", 5)],
            Vec::new(),
        ),
        module(
            2,
            vec![callee("globalThis.Math.random", 0)],
            vec![import(
                "./clock",
                ImportedName::Namespace,
                "globalThis",
                false,
            )],
        ),
    ];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_boundary_call_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    let found: Vec<(&str, &str, &str)> = violations
        .iter()
        .map(|v| (v.zone.as_str(), v.callee.as_str(), v.pattern.as_str()))
        .collect();
    assert_eq!(
        found,
        vec![
            ("domain", "globalThis.Math.random", "Math.random"),
            ("ui", "globalThis.fetch", "globalThis.*"),
        ]
    );
}
