pub mod absent_component_listeners;
pub mod absent_component_slots;
pub mod absent_props;
mod component_health;
pub mod constant_parameters;
pub mod low_signal_tests;
pub mod missing_unique_constraints;
pub mod namespace_escapes;
mod quality;
pub mod security;
mod structural;
pub mod test_only_exports;
mod transactions;
mod unused;
pub mod unused_argument_keys;
pub mod unused_return_keys;

use rustc_hash::FxHashMap;
use std::path::Path;

use ls_types::{CodeDescription, Diagnostic, Position, Range, Uri};

use crate::editor::{
    EditorAnalysisResults as AnalysisResults, EditorDuplicationReport as DuplicationReport,
};
use fallow_types::finding_meta::finding_meta_by_code;

use crate::position::PositionMapper;

fn severity_or_warning(
    severity: Option<fallow_types::output_dead_code::EffectiveSeverity>,
) -> ls_types::DiagnosticSeverity {
    match severity {
        Some(fallow_types::output_dead_code::EffectiveSeverity::Error) => {
            ls_types::DiagnosticSeverity::ERROR
        }
        _ => ls_types::DiagnosticSeverity::WARNING,
    }
}

/// Build a `CodeDescription` with the rule page URL of the given rule.
pub fn doc_link_for_code(code: &str) -> Option<CodeDescription> {
    let code = finding_meta_by_code(code)?.code;
    doc_link_for_rule(&format!("fallow/{code}"))
}

/// Build a `CodeDescription` with the rule page URL of a registry rule id,
/// such as `fallow/code-duplication` or `fallow/sql-injection`.
fn doc_link_for_rule(rule_id: &str) -> Option<CodeDescription> {
    let url = fallow_output::explain::rule_docs_url(fallow_output::explain::rule_by_id(rule_id)?);
    url.parse::<Uri>().ok().map(|href| CodeDescription { href })
}

/// Key of the dead-code finding id inside `Diagnostic.data`.
const FINDING_ID_KEY: &str = "findingId";

/// The `Diagnostic.data` object for a dead-code finding: `{ "findingId": id }`.
///
/// Returns `None` when the finding has no id, so an unstamped finding keeps
/// `data` absent.
fn finding_data(finding_id: Option<&str>) -> Option<serde_json::Value> {
    with_finding_id(None, finding_id)
}

/// Merge `findingId` into an existing `Diagnostic.data` value.
///
/// An object gets the key added next to its other keys. A non-object value is
/// kept as it is, because a key cannot go into it without a change to its shape.
fn with_finding_id(
    data: Option<serde_json::Value>,
    finding_id: Option<&str>,
) -> Option<serde_json::Value> {
    let Some(id) = finding_id else {
        return data;
    };
    match data {
        None => Some(serde_json::json!({ FINDING_ID_KEY: id })),
        Some(serde_json::Value::Object(mut obj)) => {
            obj.insert(FINDING_ID_KEY.to_string(), id.into());
            Some(serde_json::Value::Object(obj))
        }
        Some(other) => Some(other),
    }
}

/// File and package.json diagnostics cover the full first line.
pub const FIRST_LINE_RANGE: Range = Range {
    start: Position {
        line: 0,
        character: 0,
    },
    end: Position {
        line: 0,
        character: u32::MAX,
    },
};

/// Build all LSP diagnostics from analysis results and duplication report, keyed by file URI.
#[derive(Clone, Copy)]
pub struct DiagnosticInput<'a> {
    pub results: &'a AnalysisResults,
    pub duplication: &'a DuplicationReport,
    pub root: &'a Path,
}

impl<'a> DiagnosticInput<'a> {
    #[must_use]
    pub const fn new(
        results: &'a AnalysisResults,
        duplication: &'a DuplicationReport,
        root: &'a Path,
    ) -> Self {
        Self {
            results,
            duplication,
            root,
        }
    }
}

/// Build all LSP diagnostics from a typed editor analysis input, keyed by file URI.
pub fn build_diagnostics(input: DiagnosticInput<'_>) -> FxHashMap<Uri, Vec<Diagnostic>> {
    let DiagnosticInput {
        results,
        duplication,
        root,
    } = input;
    let mut map: FxHashMap<Uri, Vec<Diagnostic>> = FxHashMap::default();
    let mut mapper = PositionMapper::default();
    let package_json_uri = Uri::from_file_path(root.join("package.json"));

    unused::push_export_diagnostics(&mut map, results, &mut mapper);
    unused::push_file_diagnostics(&mut map, results);
    unused::push_import_diagnostics(&mut map, results, &mut mapper);
    unused::push_dep_diagnostics(&mut map, results, package_json_uri.as_ref(), root);
    unused::push_member_diagnostics(&mut map, results, &mut mapper);
    namespace_escapes::push_namespace_escape_diagnostics(&mut map, results, root, &mut mapper);
    test_only_exports::push_test_only_export_diagnostics(&mut map, results, &mut mapper);
    test_only_exports::push_test_only_file_diagnostics(&mut map, results);
    test_only_exports::push_unconsumed_workspace_export_diagnostics(&mut map, results, &mut mapper);
    test_only_exports::push_unused_package_import_diagnostics(&mut map, results, &mut mapper);
    test_only_exports::push_missing_package_target_diagnostics(&mut map, results, &mut mapper);
    low_signal_tests::push_low_signal_test_diagnostics(&mut map, results, &mut mapper);
    transactions::push_write_outside_transaction_diagnostics(&mut map, results, &mut mapper);
    missing_unique_constraints::push_missing_unique_constraint_diagnostics(
        &mut map,
        results,
        &mut mapper,
    );
    absent_props::push_absent_prop_diagnostics(&mut map, results, &mut mapper);
    constant_parameters::push_constant_parameter_diagnostics(&mut map, results, &mut mapper);
    unused_return_keys::push_unused_return_key_diagnostics(&mut map, results, &mut mapper);
    unused_argument_keys::push_unused_argument_key_diagnostics(&mut map, results, &mut mapper);
    absent_component_slots::push_absent_component_slot_diagnostics(&mut map, results, &mut mapper);
    absent_component_listeners::push_absent_component_listener_diagnostics(
        &mut map,
        results,
        &mut mapper,
    );
    quality::push_duplicate_export_diagnostics(&mut map, results, &mut mapper);
    quality::push_duplicate_export_alias_diagnostics(&mut map, results, &mut mapper);
    quality::push_duplication_diagnostics(&mut map, duplication, &mut mapper);
    structural::push_circular_dep_diagnostics(&mut map, results, &mut mapper);
    structural::push_re_export_cycle_diagnostics(&mut map, results, &mut mapper);
    structural::push_package_cycle_diagnostics(&mut map, results, &mut mapper);
    structural::push_boundary_violation_diagnostics(&mut map, results, &mut mapper);
    structural::push_policy_violation_diagnostics(&mut map, results, &mut mapper);
    structural::push_invalid_client_export_diagnostics(&mut map, results, &mut mapper);
    structural::push_mixed_client_server_barrel_diagnostics(&mut map, results, &mut mapper);
    structural::push_misplaced_directive_diagnostics(&mut map, results, &mut mapper);
    structural::push_unprovided_inject_diagnostics(&mut map, results, &mut mapper);
    structural::push_route_collision_diagnostics(&mut map, results);
    structural::push_dynamic_segment_name_conflict_diagnostics(&mut map, results);
    quality::push_stale_suppression_diagnostics(&mut map, results, &mut mapper);
    security::push_security_diagnostics(&mut map, results, &mut mapper);
    component_health::push_component_health_diagnostics(&mut map, results, &mut mapper);

    map
}

#[cfg(test)]
fn build_diagnostics_for_test(
    results: &AnalysisResults,
    duplication: &DuplicationReport,
    root: &Path,
) -> FxHashMap<Uri, Vec<Diagnostic>> {
    build_diagnostics(DiagnosticInput::new(results, duplication, root))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    use crate::editor::editor_results::{
        AnalysisResults, SecuritySeverity, UnresolvedImport, UnresolvedImportFinding, UnusedExport,
        UnusedExportFinding, UnusedFile, UnusedFileFinding,
    };
    use fallow_types::duplication::{DuplicationReport, DuplicationStats};

    #[test]
    fn finding_id_merges_into_an_existing_data_object() {
        let data = serde_json::json!({ "circularDependency": { "cycleId": "cycle:1" } });
        let merged = with_finding_id(Some(data), Some("dc1:circular-dependency:0123456789abcdef"))
            .expect("data present");
        assert_eq!(merged["circularDependency"]["cycleId"], "cycle:1");
        assert_eq!(
            merged["findingId"],
            "dc1:circular-dependency:0123456789abcdef"
        );
    }

    #[test]
    fn finding_id_leaves_data_alone_without_an_id() {
        assert_eq!(finding_data(None), None);
        let data = serde_json::json!({ "security": {} });
        assert_eq!(with_finding_id(Some(data.clone()), None), Some(data));
        let scalar = serde_json::Value::String("token".to_string());
        assert_eq!(
            with_finding_id(
                Some(scalar.clone()),
                Some("dc1:unused-file:0123456789abcdef")
            ),
            Some(scalar),
        );
    }

    fn test_root() -> PathBuf {
        if cfg!(windows) {
            PathBuf::from("C:\\project")
        } else {
            PathBuf::from("/project")
        }
    }

    fn empty_duplication() -> DuplicationReport {
        DuplicationReport {
            clone_groups: vec![],
            near_clone_groups: Vec::new(),
            test_harness_profile: None,
            clone_families: vec![],
            mirrored_directories: vec![],
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats: DuplicationStats {
                total_files: 0,
                files_with_clones: 0,
                total_lines: 0,
                duplicated_lines: 0,
                total_tokens: 0,
                duplicated_tokens: 0,
                clone_groups: 0,
                clone_families: 0,
                clone_instances: 0,
                duplication_percentage: 0.0,
                clone_groups_below_min_occurrences: 0,
                clone_groups_below_test_minimum: 0,
                clone_groups_ignored: 0,
                near_candidates_skipped: 0,
            },
        }
    }

    #[test]
    fn unused_export_diagnostic_uses_utf16_columns() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path();
        let path = root.join("src/non_ascii.ts");
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        let source = "const emoji = \"🎉\"; export const helper = 1;\n";
        std::fs::write(&path, source).expect("write fixture");
        let byte_col = source.find("helper").expect("helper") as u32;
        let utf16_col = source[..byte_col as usize].encode_utf16().count() as u32;

        let mut results = AnalysisResults::default();
        results
            .unused_exports
            .push(UnusedExportFinding::with_actions(UnusedExport {
                path: path.clone(),
                export_name: "helper".to_string(),
                is_type_only: false,
                line: 1,
                col: byte_col,
                span_start: byte_col,
                is_re_export: false,
                deprecated: false,
                deprecated_reason: None,
            }));

        let diags = build_diagnostics_for_test(&results, &empty_duplication(), root);
        let uri = Uri::from_file_path(&path).expect("uri");
        let diag = diags
            .get(&uri)
            .expect("diagnostic file")
            .first()
            .expect("diagnostic");
        assert_eq!(diag.range.start.character, utf16_col);
        assert_eq!(
            diag.range.end.character,
            utf16_col + "helper".encode_utf16().count() as u32
        );
    }

    #[test]
    fn empty_results_produce_no_diagnostics() {
        let results = AnalysisResults::default();
        let duplication = empty_duplication();
        let root = test_root();

        let diags = build_diagnostics_for_test(&results, &duplication, &root);
        assert!(diags.is_empty());
    }

    #[test]
    fn multiple_findings_same_file_aggregate() {
        let root = test_root();
        let mut results = AnalysisResults::default();
        let path = root.join("src/mod.ts");
        results
            .unused_exports
            .push(UnusedExportFinding::with_actions(UnusedExport {
                path: path.clone(),
                export_name: "foo".to_string(),
                is_type_only: false,
                line: 1,
                col: 0,
                span_start: 0,
                is_re_export: false,
                deprecated: false,
                deprecated_reason: None,
            }));
        results
            .unused_exports
            .push(UnusedExportFinding::with_actions(UnusedExport {
                path: path.clone(),
                export_name: "bar".to_string(),
                is_type_only: false,
                line: 5,
                col: 0,
                span_start: 50,
                is_re_export: false,
                deprecated: false,
                deprecated_reason: None,
            }));
        results
            .unresolved_imports
            .push(UnresolvedImportFinding::with_actions(UnresolvedImport {
                path: path.clone(),
                specifier: "./gone".to_string(),
                line: 10,
                col: 0,
                specifier_col: 0,
            }));

        let duplication = empty_duplication();
        let diags = build_diagnostics_for_test(&results, &duplication, &root);

        let uri = Uri::from_file_path(&path).unwrap();
        let file_diags = &diags[&uri];
        assert_eq!(file_diags.len(), 3);
    }

    #[test]
    fn all_diagnostics_have_fallow_source() {
        let root = test_root();
        let mut results = AnalysisResults::default();
        results
            .unused_files
            .push(UnusedFileFinding::with_actions(UnusedFile {
                path: root.join("src/a.ts"),
            }));
        results
            .unused_exports
            .push(UnusedExportFinding::with_actions(UnusedExport {
                path: root.join("src/b.ts"),
                export_name: "x".to_string(),
                is_type_only: false,
                line: 1,
                col: 0,
                span_start: 0,
                is_re_export: false,
                deprecated: false,
                deprecated_reason: None,
            }));
        results
            .unresolved_imports
            .push(UnresolvedImportFinding::with_actions(UnresolvedImport {
                path: root.join("src/c.ts"),
                specifier: "./nope".to_string(),
                line: 1,
                col: 0,
                specifier_col: 0,
            }));

        let duplication = empty_duplication();
        let diags = build_diagnostics_for_test(&results, &duplication, &root);

        for file_diags in diags.values() {
            for d in file_diags {
                assert_eq!(d.source, Some("fallow".to_string()));
            }
        }
    }

    #[test]
    fn build_diagnostics_wires_security_block() {
        let root = test_root();
        let path = root.join("src/render.ts");
        let mut results = AnalysisResults::default();
        results
            .security_findings
            .push(crate::editor::editor_results::SecurityFinding {
                finding_id: String::new(),
                stable_finding_id: None,
                stable_group_id: None,
                stable_id_input: None,
                candidate: crate::editor::editor_results::SecurityCandidate::default(),
                taint_flow: None,
                attack_surface: None,
                kind: crate::editor::editor_results::SecurityFindingKind::TaintedSink,
                category: Some("dangerous-html".to_string()),
                cwe: Some(79),
                path: path.clone(),
                line: 4,
                col: 2,
                evidence: "sink".to_string(),
                source_backed: false,
                source_read: None,
                severity: SecuritySeverity::Low,
                trace: vec![],
                actions: vec![],
                dead_code: None,
                reachability: None,
                runtime: None,
            });

        let duplication = empty_duplication();
        let diags = build_diagnostics_for_test(&results, &duplication, &root);
        let uri = Uri::from_file_path(&path).unwrap();
        let file_diags = diags.get(&uri).expect("security diagnostic present");
        assert!(file_diags.iter().any(|d| matches!(
            &d.code,
            Some(ls_types::NumberOrString::String(c)) if c == "dangerous-html"
        )));
    }

    #[test]
    fn lsp_doc_links_name_the_rule_page() {
        for meta in fallow_types::finding_meta::diagnostic_finding_metas() {
            if meta.docs_anchor().is_none() {
                continue;
            }
            let link = doc_link_for_code(meta.code)
                .unwrap_or_else(|| panic!("missing LSP doc link for {}", meta.code));
            assert_eq!(
                link.href.as_str(),
                format!("https://fallow.tools/docs/rules/{}/", meta.code),
                "LSP doc link for {} must name its rule page",
                meta.code
            );
        }
    }
}

/// LSP severity drift gate.
///
/// Two guards work together so that adding a new dead-code `Rule` (a new
/// `AnalysisResults` field that produces a diagnostic) forces the author to
/// declare its editor severity, AND so that an existing rule emitting the wrong
/// level is caught:
///
/// 1. [`severity_gate_classifies_every_result_field`] exhaustively destructures
///    `AnalysisResults` with NO `..` rest pattern (the same compile-time pin as
///    the `merge_test_source_with_all_fields` fixture in `tests.rs`, which names
///    every field with no `..Default::default()`, issue #444). Adding a new
///    field is a COMPILE error here until the author drops it into one of the
///    two buckets: a diagnostic-emitting dead-code field (which must gain a row
///    in [`severity_gate_emits_expected_severity_per_kind`]) or a
///    destructured-and-ignored non-diagnostic field (metadata / counts /
///    advisory). `AnalysisResults` is NOT `#[non_exhaustive]` (defined in
///    `fallow_types::results`, re-exported via `crate::editor::editor_results`), so the
///    exhaustive destructure compiles cross-crate -- the preferred mechanism.
///
/// 2. [`severity_gate_emits_expected_severity_per_kind`] builds a synthetic
///    one-finding `AnalysisResults` per dead-code kind and asserts
///    `build_diagnostics` emits the EXACT severity the explicit per-kind table
///    declares. Check the warning defaults for imports, dependency
///    settings and Next.js routes against the core rules.
#[cfg(test)]
mod severity_gate {
    use std::path::PathBuf;

    use crate::editor::editor_results::AnalysisResults;
    use fallow_config::{RulesConfig, Severity};
    use fallow_types::duplication::{DuplicationReport, DuplicationStats};
    use ls_types::Diagnostic;

    use crate::diagnostics::build_diagnostics_for_test;

    fn test_root() -> PathBuf {
        if cfg!(windows) {
            PathBuf::from("C:\\project")
        } else {
            PathBuf::from("/project")
        }
    }

    fn empty_duplication() -> DuplicationReport {
        DuplicationReport {
            clone_groups: vec![],
            near_clone_groups: Vec::new(),
            test_harness_profile: None,
            clone_families: vec![],
            mirrored_directories: vec![],
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats: DuplicationStats {
                total_files: 0,
                files_with_clones: 0,
                total_lines: 0,
                duplicated_lines: 0,
                total_tokens: 0,
                duplicated_tokens: 0,
                clone_groups: 0,
                clone_families: 0,
                clone_instances: 0,
                duplication_percentage: 0.0,
                clone_groups_below_min_occurrences: 0,
                clone_groups_below_test_minimum: 0,
                clone_groups_ignored: 0,
                near_candidates_skipped: 0,
            },
        }
    }
    /// COMPILE-TIME drift gate: exhaustively destructure `AnalysisResults` with
    /// NO `..` so a NEW field is a compile error here, forcing the author to
    /// classify it. Each binding is sorted into one of two buckets:
    ///
    /// - DEAD-CODE DIAGNOSTIC fields: listed in the first block. A new
    ///   diagnostic-emitting field added here MUST also gain a row in
    ///   [`expected_severity_table`] (the runtime severity assertion), or the
    ///   drift gate is incomplete. (The compiler does not know which bucket a
    ///   field belongs in; the explicit two-block split plus this doc-comment is
    ///   the hand-off.)
    /// - NON-DIAGNOSTIC fields: destructured-and-ignored below with a reason
    ///   (metadata for Code Lens / entry points, suppression bookkeeping,
    ///   advisory feature flags, or security candidates handled by `security.rs`
    ///   with a FIXED `INFORMATION` severity that is not rule-mapped).
    #[test]
    fn severity_gate_classifies_every_result_field() {
        classify_every_result_field(&AnalysisResults::default());
    }

    fn classify_every_result_field(
        AnalysisResults {
            shared_state: _,
            // ---- dead-code diagnostic fields (each has a row in the table) ----
            unused_files: _,
            unused_exports: _,
            unused_types: _,
            private_type_leaks: _,
            unused_dependencies: _,
            unused_dev_dependencies: _,
            unused_optional_dependencies: _,
            unused_enum_members: _,
            unused_class_members: _,
            unused_store_members: _,
            unused_namespace_members: _,
            unused_protected_class_members: _,
            unused_frozen_object_members: _,
            namespace_escapes: _,
            test_only_exports: _,
            test_only_files: _,
            unconsumed_workspace_exports: _,
            unused_package_imports: _,
            missing_package_targets: _,
            low_signal_tests: _,
            missing_unique_constraints: _,
            unresolved_imports: _,
            unlisted_dependencies: _,
            unlisted_binaries: _,
            duplicate_exports: _,
            duplicate_export_aliases: _,
            type_only_dependencies: _,
            test_only_dependencies: _,
            dev_dependencies_in_production: _,
            circular_dependencies: _,
            re_export_cycles: _,
            package_cycles: _,
            boundary_violations: _,
            boundary_coverage_violations: _,
            boundary_call_violations: _,
            policy_violations: _,
            stale_suppressions: _,
            unused_catalog_entries: _,
            empty_catalog_groups: _,
            unresolved_catalog_references: _,
            unused_dependency_overrides: _,
            misconfigured_dependency_overrides: _,
            invalid_client_exports: _,
            mixed_client_server_barrels: _,
            misplaced_directives: _,
            unprovided_injects: _,
            writes_outside_transaction: _,
            unrendered_components: _,
            unused_component_props: _,
            absent_component_props: _,
            constant_parameters: _,
            unused_return_keys: _,
            unused_argument_keys: _,
            absent_component_slots: _,
            absent_component_listeners: _,
            unused_component_emits: _,
            unused_component_inputs: _,
            unused_component_outputs: _,
            unused_svelte_events: _,
            unused_effect_layers: _,
            unused_tagged_errors: _,
            unproduced_catch_tags: _,
            unused_server_actions: _,
            unused_load_data_keys: _,
            prop_drilling_chains: _,
            thin_wrappers: _,
            duplicate_prop_shapes: _,
            route_collisions: _,
            dynamic_segment_name_conflicts: _,
            // ---- non-diagnostic fields (destructured-and-ignored) ----
            // Security candidates are surfaced by `security.rs` at a FIXED
            // `INFORMATION` severity (the LSP `[I]` advisory glyph), not mapped
            // from rule severity, so they are intentionally outside the
            // dead-code severity table.
            security_findings: _,
            suppressed_security_findings: _,
            security_unresolved_edge_files: _,
            security_unresolved_callee_sites: _,
            security_unresolved_callee_diagnostics: _,
            // Suppression bookkeeping: counts, not diagnostics.
            // Cascade bookkeeping: the hidden findings get no diagnostic.
            cascade_hidden: _,
            misplaced_dependencies_hidden: _,
            cascade: _,
            suppression_count: _,
            unused_component_props_exempted: _,
            active_suppressions: _,
            // Advisory metadata: feature flags are not a rule; export
            // usages drive Code Lens; entry points are informational.
            feature_flags: _,
            export_usages: _,
            signature_backed_types: _,
            analysis_dependency_credits: _,
            unresolved_import_facts: _,
            unread_sources: _,
            entry_point_summary: _,
            // Whole-project descriptive render fan-in metric (component-graph
            // analogue of module fan-in); surfaced via health vital signs, not a
            // per-finding LSP diagnostic.
            render_fan_in: _,
            // Per-component React render/prop/hook intelligence; surfaced as
            // ambient code-lens + hover context, not a per-finding diagnostic.
            react_component_intel: _,
            // Project-wide abstain flag for the `unused-load-data-key` detector;
            // an observability bool, not a per-finding diagnostic.
            unused_load_data_keys_global_abstain: _,
            generated_files: _,
            semantic_reachable_files: _,
            semantic_test_side_files: _,
            semantic_framework_contracts: _,
            constant_parameter_candidates: _,
            suppressed_semantic_groups: _,
            has_flow_parse_degradation: _,
            // No editor surface in v1: TypeScript already strikes deprecated
            // names through in the editor. The finding is for cleanup sweeps
            // and JSON consumers.
            deprecated_exports_in_use: _,
        }: &AnalysisResults,
    ) {
    }

    /// Build a one-finding `AnalysisResults` for a single dead-code kind, stamp
    /// its `finding_id` like the engine does, run `build_diagnostics`, and
    /// return the lone emitted diagnostic with the stamped id of the finding.
    /// Panics if the kind produced anything other than exactly one diagnostic
    /// or one stamped id (a wiring change that splits or drops the kind should
    /// fail loudly, not silently pass).
    fn emitted_diagnostic(
        build: impl FnOnce(&PathBuf, &mut AnalysisResults),
    ) -> (Diagnostic, String) {
        let root = test_root();
        let mut results = AnalysisResults::default();
        build(&root, &mut results);
        fallow_types::identity::stamp_dead_code_finding_ids(&mut results, &root);
        let stamped = stamped_finding_ids(&serde_json::to_value(&results).expect("serialize"));
        assert_eq!(
            stamped.len(),
            1,
            "each gate fixture must stamp exactly one id"
        );
        let diags = build_diagnostics_for_test(&results, &empty_duplication(), &root);
        let mut all: Vec<_> = diags.into_values().flatten().collect();
        assert_eq!(
            all.len(),
            1,
            "each gate fixture must emit exactly one diagnostic",
        );
        (all.remove(0), stamped[0].clone())
    }

    /// Every `finding_id` string in a serialized results tree.
    fn stamped_finding_ids(value: &serde_json::Value) -> Vec<String> {
        match value {
            serde_json::Value::Object(obj) => obj
                .iter()
                .flat_map(|(key, child)| match (key.as_str(), child) {
                    ("finding_id", serde_json::Value::String(id)) => vec![id.clone()],
                    _ => stamped_finding_ids(child),
                })
                .collect(),
            serde_json::Value::Array(items) => items.iter().flat_map(stamped_finding_ids).collect(),
            _ => Vec::new(),
        }
    }

    /// Severity drift gate: builds one synthetic finding per dead-code kind and
    /// asserts each emits its expected `DiagnosticSeverity` from the table below.
    /// The exhaustive `AnalysisResults` destructure forces a new result field to
    /// be classified here before it can compile.
    ///
    /// Editor hints for unused code and warnings for cycles keep the
    /// diagnostic level separate from the exit status of the CLI.
    #[expect(
        clippy::too_many_lines,
        reason = "intentionally builds one finding per dead-code kind so each emitted severity is asserted against the explicit table; see #444 sibling gate"
    )]
    #[test]
    fn severity_gate_emits_expected_severity_per_kind() {
        use ls_types::DiagnosticSeverity as S;

        // EXPLICIT per-kind severity table. The first element of each tuple is
        // the code token (for failure messages); the second is the EXPECTED
        // severity; the third builds a synthetic one-finding result. A
        // production-severity flip in `diagnostics/{unused,structural,quality}.rs`
        // fails the assertion below.
        #[expect(
            clippy::type_complexity,
            reason = "table of (code, expected severity, fixture builder) is clearer inline than a named struct here"
        )]
        let table: Vec<(&str, S, Box<dyn Fn(&PathBuf, &mut AnalysisResults)>)> = vec![
            (
                "unused-file",
                S::WARNING,
                Box::new(|root, r| {
                    r.unused_files.push(
                        crate::editor::editor_results::UnusedFileFinding::with_actions(
                            crate::editor::editor_results::UnusedFile {
                                path: root.join("a.ts"),
                            },
                        ),
                    );
                }),
            ),
            (
                "unused-export",
                S::HINT,
                Box::new(|root, r| {
                    r.unused_exports.push(
                        crate::editor::editor_results::UnusedExportFinding::with_actions(
                            crate::editor::editor_results::UnusedExport {
                                path: root.join("a.ts"),
                                export_name: "x".to_string(),
                                is_type_only: false,
                                line: 1,
                                col: 0,
                                span_start: 0,
                                is_re_export: false,
                                deprecated: false,
                                deprecated_reason: None,
                            },
                        ),
                    );
                }),
            ),
            (
                // HINT: type exports share the `push_export_diagnostics` loop
                // with `unused-export`, which emits HINT (an unobtrusive
                // "fade-out" squiggle for the deletable-symbol family), NOT the
                // ERROR the core `unused_types` default would suggest. The table
                // pins the CURRENT emitted value so a regression is caught.
                "unused-type",
                S::HINT,
                Box::new(|root, r| {
                    r.unused_types.push(
                        crate::editor::editor_results::UnusedTypeFinding::with_actions(
                            crate::editor::editor_results::UnusedExport {
                                path: root.join("a.ts"),
                                export_name: "T".to_string(),
                                is_type_only: true,
                                line: 1,
                                col: 0,
                                span_start: 0,
                                is_re_export: false,
                                deprecated: false,
                                deprecated_reason: None,
                            },
                        ),
                    );
                }),
            ),
            (
                "private-type-leak",
                S::WARNING,
                Box::new(|root, r| {
                    r.private_type_leaks.push(
                        crate::editor::editor_results::PrivateTypeLeakFinding::with_actions(
                            crate::editor::editor_results::PrivateTypeLeak {
                                path: root.join("a.ts"),
                                export_name: "pub_fn".to_string(),
                                type_name: "Secret".to_string(),
                                line: 1,
                                col: 0,
                                span_start: 0,
                                semantic: None,
                            },
                        ),
                    );
                }),
            ),
            (
                "unused-dependency",
                S::WARNING,
                Box::new(|root, r| {
                    r.unused_dependencies.push(
                        crate::editor::editor_results::UnusedDependencyFinding::with_actions(
                            crate::editor::editor_results::UnusedDependency {
                                package_name: "dep".to_string(),
                                location:
                                    crate::editor::editor_results::DependencyLocation::Dependencies,
                                path: root.join("package.json"),
                                line: 3,
                                used_in_workspaces: Vec::new(),
                                declared_and_imported_in: Vec::new(),
                            },
                        ),
                    );
                }),
            ),
            (
                "unused-dev-dependency",
                S::WARNING,
                Box::new(|root, r| {
                    r.unused_dev_dependencies.push(
                        crate::editor::editor_results::UnusedDevDependencyFinding::with_actions(
                            crate::editor::editor_results::UnusedDependency {
                                package_name: "dev-dep".to_string(),
                                location:
                                    crate::editor::editor_results::DependencyLocation::DevDependencies,
                                path: root.join("package.json"),
                                line: 4,
                                used_in_workspaces: Vec::new(),
                                declared_and_imported_in: Vec::new(),
                            },
                        ),
                    );
                }),
            ),
            (
                "unused-optional-dependency",
                S::WARNING,
                Box::new(|root, r| {
                    r.unused_optional_dependencies.push(
                        crate::editor::editor_results::UnusedOptionalDependencyFinding::with_actions(
                            crate::editor::editor_results::UnusedDependency {
                                package_name: "opt-dep".to_string(),
                                location:
                                    crate::editor::editor_results::DependencyLocation::OptionalDependencies,
                                path: root.join("package.json"),
                                line: 5,
                                used_in_workspaces: Vec::new(),
                                declared_and_imported_in: Vec::new(),
                            },
                        ),
                    );
                }),
            ),
            (
                "unused-enum-member",
                S::HINT,
                Box::new(|root, r| {
                    r.unused_enum_members.push(
                        crate::editor::editor_results::UnusedEnumMemberFinding::with_actions(
                            crate::editor::editor_results::UnusedMember {
                                path: root.join("a.ts"),
                                parent_name: "E".to_string(),
                                member_name: "A".to_string(),
                                kind: crate::editor::editor_extract::MemberKind::EnumMember,
                                line: 6,
                                col: 0,
                            },
                        ),
                    );
                }),
            ),
            (
                "unused-class-member",
                S::HINT,
                Box::new(|root, r| {
                    r.unused_class_members.push(
                        crate::editor::editor_results::UnusedClassMemberFinding::with_actions(
                            crate::editor::editor_results::UnusedMember {
                                path: root.join("a.ts"),
                                parent_name: "C".to_string(),
                                member_name: "m".to_string(),
                                kind: crate::editor::editor_extract::MemberKind::ClassMethod,
                                line: 7,
                                col: 0,
                            },
                        ),
                    );
                }),
            ),
            (
                "unused-protected-class-member",
                S::HINT,
                Box::new(|root, r| {
                    r.unused_protected_class_members.push(
                        crate::editor::editor_results::UnusedProtectedClassMemberFinding::with_actions(
                            crate::editor::editor_results::UnusedMember {
                                path: root.join("a.ts"),
                                parent_name: "P".to_string(),
                                member_name: "h".to_string(),
                                kind: crate::editor::editor_extract::MemberKind::ClassMethod,
                                line: 10,
                                col: 0,
                            },
                        ),
                    );
                }),
            ),
            (
                "unused-frozen-object-member",
                S::HINT,
                Box::new(|root, r| {
                    r.unused_frozen_object_members.push(
                        crate::editor::editor_results::UnusedFrozenObjectMemberFinding::with_actions(
                            crate::editor::editor_results::UnusedMember {
                                path: root.join("a.ts"),
                                parent_name: "palette".to_string(),
                                member_name: "divider".to_string(),
                                kind: crate::editor::editor_extract::MemberKind::FrozenObjectMember,
                                line: 10,
                                col: 0,
                            },
                        ),
                    );
                }),
            ),
            (
                "namespace-escape",
                S::WARNING,
                Box::new(|root, r| {
                    r.namespace_escapes.push(
                        crate::editor::editor_results::NamespaceEscapeFinding::with_actions(
                            crate::editor::editor_results::NamespaceEscape {
                                path: root.join("a.ts"),
                                line: 11,
                                col: 0,
                                local_name: "Ns".to_string(),
                                module: root.join("b.ts"),
                                hidden_exports: 2,
                                reason: crate::editor::editor_results::NamespaceEscapeReason::WholeObjectUse,
                            },
                        ),
                    );
                }),
            ),
            (
                "unused-namespace-member",
                S::HINT,
                Box::new(|root, r| {
                    r.unused_namespace_members.push(
                        crate::editor::editor_results::UnusedNamespaceMemberFinding::with_actions(
                            crate::editor::editor_results::UnusedMember {
                                path: root.join("a.ts"),
                                parent_name: "N".to_string(),
                                member_name: "a".to_string(),
                                kind: crate::editor::editor_extract::MemberKind::NamespaceMember,
                                line: 9,
                                col: 0,
                            },
                        ),
                    );
                }),
            ),
            (
                "unused-store-member",
                S::HINT,
                Box::new(|root, r| {
                    r.unused_store_members.push(
                        crate::editor::editor_results::UnusedStoreMemberFinding::with_actions(
                            crate::editor::editor_results::UnusedMember {
                                path: root.join("a.ts"),
                                parent_name: "S".to_string(),
                                member_name: "a".to_string(),
                                kind: crate::editor::editor_extract::MemberKind::StoreMember,
                                line: 8,
                                col: 0,
                            },
                        ),
                    );
                }),
            ),
            (
                "unresolved-import",
                S::WARNING,
                Box::new(|root, r| {
                    r.unresolved_imports.push(
                        crate::editor::editor_results::UnresolvedImportFinding::with_actions(
                            crate::editor::editor_results::UnresolvedImport {
                                path: root.join("a.ts"),
                                specifier: "./gone".to_string(),
                                line: 1,
                                col: 0,
                                specifier_col: 0,
                            },
                        ),
                    );
                }),
            ),
            (
                "unlisted-dependency",
                S::WARNING,
                Box::new(|_root, r| {
                    r.unlisted_dependencies.push(
                        crate::editor::editor_results::UnlistedDependencyFinding::with_actions(
                            crate::editor::editor_results::UnlistedDependency {
                                package_name: "unlisted".to_string(),
                                imported_from: vec![],
                            },
                        ),
                    );
                }),
            ),
            (
                "unlisted-binary",
                S::WARNING,
                Box::new(|root, r| {
                    r.unlisted_binaries.push(
                        fallow_types::output_dead_code::UnlistedBinaryFinding::with_actions(
                            fallow_types::results::UnlistedBinary {
                                binary_name: "tool".to_string(),
                                used_in: vec![fallow_types::results::BinaryUseSite {
                                    path: root.join("a.ts"),
                                    line: 1,
                                    col: 0,
                                    script_name: None,
                                }],
                            },
                        ),
                    );
                }),
            ),
            (
                "duplicate-export",
                S::WARNING,
                Box::new(|root, r| {
                    r.duplicate_exports.push(
                        crate::editor::editor_results::DuplicateExportFinding::with_actions(
                            crate::editor::editor_results::DuplicateExport {
                                export_name: "dup".to_string(),
                                locations: vec![crate::editor::editor_results::DuplicateLocation {
                                    path: root.join("a.ts"),
                                    line: 1,
                                    col: 0,
                                }],
                            },
                        ),
                    );
                }),
            ),
            (
                "duplicate-export-alias",
                S::WARNING,
                Box::new(|root, r| {
                    r.duplicate_export_aliases.push(
                        crate::editor::editor_results::DuplicateExportAliasFinding::with_actions(
                            crate::editor::editor_results::DuplicateExportAlias {
                                path: root.join("a.ts"),
                                local_name: "a".to_string(),
                                export_names: vec!["a".to_string(), "b".to_string()],
                                line: 1,
                                col: 0,
                                locations: vec![
                                    crate::editor::editor_results::DuplicateExportAliasLocation {
                                        export_name: "a".to_string(),
                                        line: 1,
                                        col: 0,
                                    },
                                ],
                            },
                        ),
                    );
                }),
            ),
            (
                "type-only-dependency",
                S::INFORMATION,
                Box::new(|root, r| {
                    r.type_only_dependencies.push(
                        crate::editor::editor_results::TypeOnlyDependencyFinding::with_actions(
                            crate::editor::editor_results::TypeOnlyDependency {
                                package_name: "type-only".to_string(),
                                path: root.join("package.json"),
                                line: 9,
                                declared_and_imported_in: Vec::new(),
                            },
                        ),
                    );
                }),
            ),
            (
                "test-only-dependency",
                S::INFORMATION,
                Box::new(|root, r| {
                    r.test_only_dependencies.push(
                        crate::editor::editor_results::TestOnlyDependencyFinding::with_actions(
                            crate::editor::editor_results::TestOnlyDependency {
                                package_name: "test-only".to_string(),
                                path: root.join("package.json"),
                                line: 10,
                            },
                        ),
                    );
                }),
            ),
            (
                "dev-dependency-in-production",
                S::INFORMATION,
                Box::new(|root, r| {
                    r.dev_dependencies_in_production.push(
                        crate::editor::editor_results::DevDependencyInProductionFinding::with_actions(
                            crate::editor::editor_results::DevDependencyInProduction {
                                package_name: "dev-in-prod".to_string(),
                                path: root.join("package.json"),
                                line: 11,
                            },
                        ),
                    );
                }),
            ),
            (
                "circular-dependency",
                S::WARNING,
                Box::new(|root, r| {
                    r.circular_dependencies.push(
                        crate::editor::editor_results::CircularDependencyFinding::with_actions(
                            crate::editor::editor_results::CircularDependency {
                                files: vec![root.join("a.ts"), root.join("b.ts")],
                                length: 2,
                                line: 1,
                                col: 0,
                                edges: Vec::new(),
                                is_cross_package: false,
                            },
                        ),
                    );
                }),
            ),
            (
                "package-cycle",
                S::WARNING,
                Box::new(|root, r| {
                    r.package_cycles.push(
                        crate::editor::editor_results::PackageCycleFinding::with_actions(
                            crate::editor::editor_results::PackageCycle {
                                packages: vec!["a".into(), "b".into()],
                                package_roots: Vec::new(),
                                length: 2,
                                // One hop keeps the fixture to one
                                // diagnostic; each hop emits its own.
                                edges: vec![crate::editor::editor_results::PackageCycleEdge {
                                    from_package: "a".into(),
                                    to_package: "b".into(),
                                    path: root.join("a/x.ts"),
                                    target_path: root.join("b/y.ts"),
                                    line: 1,
                                    col: 0,
                                    type_only: false,
                                }],
                                group_truncated: false,
                            },
                        ),
                    );
                }),
            ),
            (
                "re-export-cycle",
                S::WARNING,
                Box::new(|root, r| {
                    r.re_export_cycles.push(
                        crate::editor::editor_results::ReExportCycleFinding::with_actions(
                            crate::editor::editor_results::ReExportCycle {
                                files: vec![root.join("barrel.ts")],
                                kind: crate::editor::editor_results::ReExportCycleKind::SelfLoop,
                                line: 0,
                                col: 0,
                            },
                        ),
                    );
                }),
            ),
            (
                "boundary-violation",
                S::WARNING,
                Box::new(|root, r| {
                    r.boundary_violations.push(
                        crate::editor::editor_results::BoundaryViolationFinding::with_actions(
                            crate::editor::editor_results::BoundaryViolation {
                                from_path: root.join("a.ts"),
                                to_path: root.join("b.ts"),
                                from_zone: "ui".to_string(),
                                to_zone: "data".to_string(),
                                import_specifier: "../data/db".to_string(),
                                line: 1,
                                col: 0,
                                via_path: None,
                                reason:
                                    fallow_types::results::BoundaryViolationReason::DisallowedZone,
                                public_files: vec![],
                            },
                        ),
                    );
                }),
            ),
            (
                "boundary-coverage",
                S::WARNING,
                Box::new(|root, r| {
                    r.boundary_coverage_violations.push(
                        crate::editor::editor_results::BoundaryCoverageViolationFinding::with_actions(
                            crate::editor::editor_results::BoundaryCoverageViolation {
                                path: root.join("unzoned.ts"),
                                line: 1,
                                col: 0,
                            },
                        ),
                    );
                }),
            ),
            (
                "boundary-call-violation",
                S::WARNING,
                Box::new(|root, r| {
                    r.boundary_call_violations.push(
                        crate::editor::editor_results::BoundaryCallViolationFinding::with_actions(
                            crate::editor::editor_results::BoundaryCallViolation {
                                path: root.join("zoned.ts"),
                                line: 1,
                                col: 0,
                                zone: "domain".to_string(),
                                callee: "console.log".to_string(),
                                pattern: "console.*".to_string(),
                            },
                        ),
                    );
                }),
            ),
            (
                // policy-violation maps from the EFFECTIVE per-finding severity
                // (here `Warn`), so the emitted level mirrors the rule's own
                // severity rather than a fixed per-kind constant.
                "policy-violation",
                S::WARNING,
                Box::new(|root, r| {
                    r.policy_violations.push(
                        crate::editor::editor_results::PolicyViolationFinding::with_actions(
                            crate::editor::editor_results::PolicyViolation {
                                path: root.join("zoned.ts"),
                                line: 1,
                                col: 0,
                                pack: "team-policy".to_string(),
                                rule_id: "no-console".to_string(),
                                kind: crate::editor::editor_results::PolicyRuleKind::BannedCall,
                                matched: "console.log".to_string(),
                                severity:
                                    crate::editor::editor_results::PolicyViolationSeverity::Warn,
                                message: None,
                            },
                        ),
                    );
                }),
            ),
            (
                "stale-suppression",
                S::HINT,
                Box::new(|root, r| {
                    r.stale_suppressions
                        .push(crate::editor::editor_results::StaleSuppression {
                            finding_id: None,
                            path: root.join("a.ts"),
                            line: 1,
                            col: 0,
                            origin: crate::editor::editor_results::SuppressionOrigin::Comment {
                                finding_kind: None,
                                reason: None,
                                is_file_level: false,
                                is_range: false,
                                kind_known: true,
                            },
                            missing_reason: false,
                            next_line_kinds: Vec::new(),
                            next_line_blank: false,
                            evidence: None,
                            actions: crate::editor::editor_results::StaleSuppression::actions_for(
                                false,
                            ),
                            effective_severity: None,
                        });
                }),
            ),
            (
                "unused-catalog-entry",
                S::WARNING,
                Box::new(|root, r| {
                    r.unused_catalog_entries.push(
                        crate::editor::editor_results::UnusedCatalogEntryFinding::with_actions(
                            crate::editor::editor_results::UnusedCatalogEntry {
                                entry_name: "react".to_string(),
                                catalog_name: "default".to_string(),
                                path: root.join("pnpm-workspace.yaml"),
                                line: 1,
                                hardcoded_consumers: vec![],
                                delegated: false,
                            },
                        ),
                    );
                }),
            ),
            (
                "empty-catalog-group",
                S::WARNING,
                Box::new(|root, r| {
                    r.empty_catalog_groups.push(
                        crate::editor::editor_results::EmptyCatalogGroupFinding::with_actions(
                            crate::editor::editor_results::EmptyCatalogGroup {
                                catalog_name: "ui".to_string(),
                                path: root.join("pnpm-workspace.yaml"),
                                line: 1,
                                delegated: false,
                            },
                        ),
                    );
                }),
            ),
            (
                "unresolved-catalog-reference",
                S::WARNING,
                Box::new(|root, r| {
                    r.unresolved_catalog_references.push(
                        crate::editor::editor_results::UnresolvedCatalogReferenceFinding::with_actions(
                            crate::editor::editor_results::UnresolvedCatalogReference {
                                entry_name: "vue".to_string(),
                                catalog_name: "default".to_string(),
                                path: root.join("package.json"),
                                line: 1,
                                available_in_catalogs: vec![],
                            },
                        ),
                    );
                }),
            ),
            (
                "unused-dependency-override",
                S::WARNING,
                Box::new(|root, r| {
                    r.unused_dependency_overrides.push(
                        crate::editor::editor_results::UnusedDependencyOverrideFinding::with_actions(
                            crate::editor::editor_results::UnusedDependencyOverride {
                                raw_key: "react".to_string(),
                                target_package: "react".to_string(),
                                parent_package: None,
                                version_constraint: None,
                                version_range: "18".to_string(),
                                source:
                                    crate::editor::editor_results::DependencyOverrideSource::PnpmWorkspaceYaml,
                                path: root.join("pnpm-workspace.yaml"),
                                line: 1,
                                hint: None,
                            },
                        ),
                    );
                }),
            ),
            (
                "misconfigured-dependency-override",
                S::WARNING,
                Box::new(|root, r| {
                    r.misconfigured_dependency_overrides.push(
                        crate::editor::editor_results::MisconfiguredDependencyOverrideFinding::with_actions(
                            crate::editor::editor_results::MisconfiguredDependencyOverride {
                                raw_key: "bad>".to_string(),
                                target_package: None,
                                raw_value: String::new(),
                                reason:
                                    crate::editor::editor_results::DependencyOverrideMisconfigReason::EmptyValue,
                                source:
                                    crate::editor::editor_results::DependencyOverrideSource::PnpmPackageJson,
                                path: root.join("package.json"),
                                line: 1,
                            },
                        ),
                    );
                }),
            ),
            (
                "invalid-client-export",
                S::WARNING,
                Box::new(|root, r| {
                    r.invalid_client_exports.push(
                        crate::editor::editor_results::InvalidClientExportFinding::with_actions(
                            crate::editor::editor_results::InvalidClientExport {
                                path: root.join("app/page.tsx"),
                                export_name: "metadata".to_string(),
                                directive: "use client".to_string(),
                                line: 1,
                                col: 0,
                            },
                        ),
                    );
                }),
            ),
            (
                "mixed-client-server-barrel",
                S::WARNING,
                Box::new(|root, r| {
                    r.mixed_client_server_barrels.push(
                        crate::editor::editor_results::MixedClientServerBarrelFinding::with_actions(
                            crate::editor::editor_results::MixedClientServerBarrel {
                                path: root.join("app/index.ts"),
                                client_origin: "./Button".to_string(),
                                server_origin: "./fetchUser".to_string(),
                                line: 1,
                                col: 0,
                            },
                        ),
                    );
                }),
            ),
            (
                "misplaced-directive",
                S::WARNING,
                Box::new(|root, r| {
                    r.misplaced_directives.push(
                        crate::editor::editor_results::MisplacedDirectiveFinding::with_actions(
                            crate::editor::editor_results::MisplacedDirective {
                                path: root.join("app/widget.tsx"),
                                directive: "use client".to_string(),
                                line: 1,
                                col: 0,
                            },
                        ),
                    );
                }),
            ),
            (
                "unprovided-inject",
                S::WARNING,
                Box::new(|root, r| {
                    r.unprovided_injects.push(
                        crate::editor::editor_results::UnprovidedInjectFinding::with_actions(
                            crate::editor::editor_results::UnprovidedInject {
                                path: root.join("Comp.vue"),
                                key_name: "ApiKey".to_string(),
                                framework: "vue".to_string(),
                                line: 1,
                                col: 0,
                            },
                        ),
                    );
                }),
            ),
            (
                "write-outside-transaction",
                S::WARNING,
                Box::new(|root, r| {
                    r.writes_outside_transaction.push(
                        crate::editor::editor_results::WriteOutsideTransactionFinding::with_actions(
                            crate::editor::editor_results::WriteOutsideTransaction {
                                path: root.join("orders.ts"),
                                callee: "prisma.payment.create".to_string(),
                                outer_client: "prisma".to_string(),
                                transaction_client: Some("tx".to_string()),
                                transaction_line: 1,
                                line: 2,
                                col: 0,
                            },
                        ),
                    );
                }),
            ),
            (
                "unrendered-component",
                S::HINT,
                Box::new(|root, r| {
                    r.unrendered_components.push(
                        crate::editor::editor_results::UnrenderedComponentFinding::with_actions(
                            crate::editor::editor_results::UnrenderedComponent {
                                path: root.join("Widget.vue"),
                                component_name: "Widget".to_string(),
                                framework: "vue".to_string(),
                                reachable_via: None,
                                line: 1,
                                col: 0,
                            },
                        ),
                    );
                }),
            ),
            (
                "unused-component-prop",
                S::HINT,
                Box::new(|root, r| {
                    r.unused_component_props.push(
                        crate::editor::editor_results::UnusedComponentPropFinding::with_actions(
                            crate::editor::editor_results::UnusedComponentProp {
                                path: root.join("Widget.vue"),
                                component_name: "Widget".to_string(),
                                prop_name: "size".to_string(),
                                line: 1,
                                col: 0,
                            },
                        ),
                    );
                }),
            ),
            (
                "absent-component-prop",
                S::WARNING,
                Box::new(|root, r| {
                    r.absent_component_props.push(
                        crate::diagnostics::absent_props::tests::candidate(root.join("Card.tsx")),
                    );
                }),
            ),
            (
                "unused-return-key",
                S::WARNING,
                Box::new(|root, r| {
                    r.unused_return_keys.push(
                        crate::editor::editor_results::UnusedReturnKeyFinding::with_actions(
                            crate::editor::editor_results::UnusedReturnKey {
                                path: root.join("main.ts"),
                                function_name: "getStats".to_string(),
                                key_name: "sorted".to_string(),
                                line: 1,
                                col: 0,
                            },
                        ),
                    );
                }),
            ),
            (
                "unused-argument-key",
                S::WARNING,
                Box::new(|root, r| {
                    r.unused_argument_keys.push(
                        crate::editor::editor_results::UnusedArgumentKeyFinding::with_actions(
                            crate::editor::editor_results::UnusedArgumentKey {
                                path: root.join("main.ts"),
                                function_name: "describe".to_string(),
                                parameter_name: Some("input".to_string()),
                                parameter_index: 0,
                                key_name: "source".to_string(),
                                line: 1,
                                col: 0,
                                call_site_count: 2,
                                argument_field_count: 2,
                                argument_fields: vec![],
                            },
                        ),
                    );
                }),
            ),
            (
                "absent-component-listener",
                S::WARNING,
                Box::new(|root, r| {
                    r.absent_component_listeners.push(
                        fallow_types::results::AbsentComponentListenerFinding::with_actions(
                            fallow_types::results::AbsentComponentListener::new(
                                root.join("Notice.vue"),
                                "Notice".to_string(),
                                "reset".to_string(),
                                (1, 0),
                                Vec::new(),
                            ),
                        ),
                    );
                }),
            ),
            (
                "absent-component-slot",
                S::WARNING,
                Box::new(|root, r| {
                    r.absent_component_slots.push(
                        fallow_types::results::AbsentComponentSlotFinding::with_actions(
                            fallow_types::results::AbsentComponentSlot::new(
                                root.join("Notice.vue"),
                                "Notice".to_string(),
                                "footer".to_string(),
                                vec![fallow_types::results::ComponentSlotOutletSite {
                                    line: 1,
                                    col: 0,
                                    has_fallback: true,
                                }],
                                Vec::new(),
                            ),
                        ),
                    );
                }),
            ),
            (
                "constant-parameter",
                S::WARNING,
                Box::new(|root, r| {
                    r.constant_parameters.push(
                        crate::diagnostics::constant_parameters::tests::candidate(
                            root.join("format.ts"),
                        ),
                    );
                }),
            ),
            (
                "unused-component-emit",
                S::HINT,
                Box::new(|root, r| {
                    r.unused_component_emits.push(
                        crate::editor::editor_results::UnusedComponentEmitFinding::with_actions(
                            crate::editor::editor_results::UnusedComponentEmit {
                                path: root.join("Widget.vue"),
                                component_name: "Widget".to_string(),
                                emit_name: "change".to_string(),
                                line: 1,
                                col: 0,
                            },
                        ),
                    );
                }),
            ),
            (
                "unused-component-input",
                S::HINT,
                Box::new(|root, r| {
                    r.unused_component_inputs.push(
                        crate::editor::editor_results::UnusedComponentInputFinding::with_actions(
                            crate::editor::editor_results::UnusedComponentInput {
                                path: root.join("widget.component.ts"),
                                component_name: "WidgetComponent".to_string(),
                                input_name: "size".to_string(),
                                line: 1,
                                col: 0,
                            },
                        ),
                    );
                }),
            ),
            (
                "unused-component-output",
                S::HINT,
                Box::new(|root, r| {
                    r.unused_component_outputs.push(
                        crate::editor::editor_results::UnusedComponentOutputFinding::with_actions(
                            crate::editor::editor_results::UnusedComponentOutput {
                                path: root.join("widget.component.ts"),
                                component_name: "WidgetComponent".to_string(),
                                output_name: "change".to_string(),
                                line: 1,
                                col: 0,
                            },
                        ),
                    );
                }),
            ),
            (
                "unused-svelte-event",
                S::HINT,
                Box::new(|root, r| {
                    r.unused_svelte_events.push(
                        crate::editor::editor_results::UnusedSvelteEventFinding::with_actions(
                            crate::editor::editor_results::UnusedSvelteEvent {
                                path: root.join("Child.svelte"),
                                component_name: "Child".to_string(),
                                event_name: "dead".to_string(),
                                line: 1,
                                col: 0,
                            },
                        ),
                    );
                }),
            ),
            (
                "unused-effect-layer",
                S::HINT,
                Box::new(|root, r| {
                    r.unused_effect_layers.push(
                        crate::editor::editor_results::UnusedEffectLayerFinding::with_actions(
                            crate::editor::editor_results::UnusedEffectLayer {
                                path: root.join("services.ts"),
                                name: "CacheLive".to_string(),
                                kind: crate::editor::editor_results::EffectLayerKind::TopLevel,
                                line: 1,
                                col: 0,
                                dead_consumers: vec!["OrphanLive".to_string()],
                            },
                        ),
                    );
                }),
            ),
            (
                "unused-tagged-error",
                S::HINT,
                Box::new(|root, r| {
                    r.unused_tagged_errors.push(
                        crate::editor::editor_results::UnusedTaggedErrorFinding::with_actions(
                            crate::editor::editor_results::UnusedTaggedError {
                                path: root.join("errors.ts"),
                                name: "Expired".to_string(),
                                tag: "Expired".to_string(),
                                line: 1,
                                col: 0,
                                catch_sites: Vec::new(),
                            },
                        ),
                    );
                }),
            ),
            (
                "unproduced-catch-tag",
                S::HINT,
                Box::new(|root, r| {
                    r.unproduced_catch_tags.push(
                        crate::editor::editor_results::UnproducedCatchTagFinding::with_actions(
                            crate::editor::editor_results::UnproducedCatchTag {
                                path: root.join("main.ts"),
                                tag: "Expired".to_string(),
                                line: 1,
                                col: 0,
                                candidate_classes: vec!["Expired".to_string()],
                            },
                        ),
                    );
                }),
            ),
            (
                "unused-server-action",
                S::HINT,
                Box::new(|root, r| {
                    r.unused_server_actions.push(
                        crate::editor::editor_results::UnusedServerActionFinding::with_actions(
                            crate::editor::editor_results::UnusedServerAction {
                                path: root.join("app/actions.ts"),
                                action_name: "createUser".to_string(),
                                line: 1,
                                col: 0,
                            },
                        ),
                    );
                }),
            ),
            (
                "unused-load-data-key",
                S::HINT,
                Box::new(|root, r| {
                    r.unused_load_data_keys.push(
                        crate::editor::editor_results::UnusedLoadDataKeyFinding::with_actions(
                            crate::editor::editor_results::UnusedLoadDataKey {
                                path: root.join("src/routes/blog/+page.server.ts"),
                                key_name: "posts".to_string(),
                                line: 1,
                                col: 0,
                                route_dir: None,
                            },
                        ),
                    );
                }),
            ),
            (
                "route-collision",
                S::WARNING,
                Box::new(|root, r| {
                    r.route_collisions.push(
                        crate::editor::editor_results::RouteCollisionFinding::with_actions(
                            crate::editor::editor_results::RouteCollision {
                                path: root.join("app/(a)/about/page.tsx"),
                                url: "/about".to_string(),
                                conflicting_paths: vec![root.join("app/(b)/about/page.tsx")],
                                line: 1,
                                col: 0,
                            },
                        ),
                    );
                }),
            ),
            (
                // HINT: an opt-in component health signal suggests a
                // refactor and is never a correctness error.
                "prop-drilling",
                S::HINT,
                Box::new(|root, r| {
                    r.prop_drilling_chains.push(
                        crate::editor::editor_results::PropDrillingChainFinding::with_actions(
                            crate::editor::editor_results::PropDrillingChain {
                                prop: "user".to_string(),
                                depth: 3,
                                hops: vec![
                                    crate::editor::editor_results::PropDrillHop {
                                        file: root.join("App.tsx"),
                                        line: 1,
                                        component: "App".to_string(),
                                    },
                                    crate::editor::editor_results::PropDrillHop {
                                        file: root.join("Page.tsx"),
                                        line: 1,
                                        component: "Page".to_string(),
                                    },
                                    crate::editor::editor_results::PropDrillHop {
                                        file: root.join("Avatar.tsx"),
                                        line: 1,
                                        component: "Avatar".to_string(),
                                    },
                                ],
                            },
                        ),
                    );
                }),
            ),
            (
                "thin-wrapper",
                S::HINT,
                Box::new(|root, r| {
                    r.thin_wrappers.push(
                        crate::editor::editor_results::ThinWrapperFinding::with_actions(
                            crate::editor::editor_results::ThinWrapper {
                                file: root.join("Wrapper.tsx"),
                                line: 1,
                                component: "Wrapper".to_string(),
                                child_component: "Button".to_string(),
                            },
                        ),
                    );
                }),
            ),
            (
                "duplicate-prop-shape",
                S::HINT,
                Box::new(|root, r| {
                    r.duplicate_prop_shapes.push(
                        crate::editor::editor_results::DuplicatePropShapeFinding::with_actions(
                            crate::editor::editor_results::DuplicatePropShape {
                                file: root.join("Card.tsx"),
                                line: 1,
                                component: "Card".to_string(),
                                shape: vec!["body".to_string(), "title".to_string()],
                                group_size: 3,
                                sharing_components: Vec::new(),
                            },
                        ),
                    );
                }),
            ),
            (
                "dynamic-segment-name-conflict",
                S::WARNING,
                Box::new(|root, r| {
                    r.dynamic_segment_name_conflicts.push(
                        crate::editor::editor_results::DynamicSegmentNameConflictFinding::with_actions(
                            crate::editor::editor_results::DynamicSegmentNameConflict {
                                path: root.join("app/blog/[id]/page.tsx"),
                                position: "/blog".to_string(),
                                conflicting_segments: vec![
                                    "[id]".to_string(),
                                    "[slug]".to_string(),
                                ],
                                conflicting_paths: vec![root.join("app/blog/[slug]/page.tsx")],
                                line: 1,
                                col: 0,
                            },
                        ),
                    );
                }),
            ),
        ];

        for (code, expected, build) in table {
            let (diagnostic, stamped) = emitted_diagnostic(build);
            assert_eq!(
                diagnostic.severity,
                Some(expected),
                "LSP severity for `{code}` diverged from the gate table",
            );
            let finding_id = diagnostic
                .data
                .as_ref()
                .and_then(|data| data.get("findingId"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or_else(|| panic!("`{code}` diagnostic has no data.findingId"));
            assert_eq!(
                finding_id, stamped,
                "`{code}` diagnostic must carry the stamped finding_id",
            );
        }
    }

    #[test]
    fn warning_diagnostics_match_core_defaults() {
        let rules = RulesConfig::default();
        assert_eq!(rules.route_collision, Severity::Warn);
        assert_eq!(rules.dynamic_segment_name_conflict, Severity::Warn);
        assert_eq!(rules.unresolved_imports, Severity::Warn);
        assert_eq!(rules.unresolved_catalog_references, Severity::Warn);
        assert_eq!(rules.misconfigured_dependency_overrides, Severity::Warn);
    }
}
