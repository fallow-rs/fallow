//! Row-by-row streaming serializers for v4 wire JSON reports.
//!
//! Avoids materializing whole-report `serde_json::Value` DOM trees or cloning
//! `AnalysisResults`, `DuplicationReport`, and `HealthReport` while delegating
//! every finding projection rule (`location`, `rule`, `severity`, `finding_id`)
//! to `crate::wire` and every exit-code rule to
//! `crate::exit_code::apply_ci_gates_and_exit_code`.

use std::io::Write;

use fallow_types::duplication::DuplicationReport;
use fallow_types::envelope::{ElapsedMs, Meta, ToolVersion};
use fallow_types::finding_meta::result_finding_metas;
use fallow_types::output_dead_code::PropDrillingChainFinding;
use fallow_types::results::AnalysisResults;
use fallow_types::workspace::WorkspaceDiagnosticKind;
use rustc_hash::FxHashSet;
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::check::{HarmonizedComments, check_envelope, compute_harmonized_comments};
use crate::combined_output::CombinedJsonOutputInput;
use crate::duplication_output::{CloneMetadata, DuplicationReportPayload};
use crate::exit_code::apply_ci_gates_and_exit_code;
use crate::json_output::CheckJsonOutputInput;
use crate::json_paths::{RootPrefix, strip_root_prefix_str};
use crate::json_paths_stream::relative;
use crate::json_writer::{JsonOut, write_compact};
use crate::lean_pass::{TypeTally, remove_shared_text, shared_action_text, tally_action};
use crate::wire::{
    Counts, REPORT_PROTOCOL_VERSION, SharedReports, complexity_rule_code, styling_rule_code,
};
use crate::{
    ARCHITECTURE_RESULT_KEYS, BaselineStaleness, CheckEnvelope, CheckOutputInput, HealthReport,
    check_meta, duplication_meta, health_meta, retain_reported_rules,
};

// ---------------------------------------------------------------------------
// Streaming JSON object/array writers
// ---------------------------------------------------------------------------

struct ObjWriter<'a, 'w> {
    writer: &'a mut JsonOut<'w>,
    first: bool,
}

impl<'a, 'w> ObjWriter<'a, 'w> {
    fn open(writer: &'a mut JsonOut<'w>) -> Result<Self, serde_json::Error> {
        writer.write_all(b"{").map_err(serde_json::Error::io)?;
        Ok(Self {
            writer,
            first: true,
        })
    }

    fn key(&mut self, name: &str) -> Result<(), serde_json::Error> {
        if !self.first {
            self.writer.write_all(b",").map_err(serde_json::Error::io)?;
        }
        self.first = false;
        write_compact(self.writer, name)?;
        self.writer.write_all(b":").map_err(serde_json::Error::io)
    }

    fn field<V: Serialize + ?Sized>(
        &mut self,
        name: &str,
        value: &V,
    ) -> Result<(), serde_json::Error> {
        self.key(name)?;
        write_compact(self.writer, value)
    }

    fn close(self) -> Result<(), serde_json::Error> {
        self.writer.write_all(b"}").map_err(serde_json::Error::io)
    }
}

struct ArrWriter<'a, 'w> {
    writer: &'a mut JsonOut<'w>,
    first: bool,
    scratch: Option<crate::wire_capture::RowScratch>,
}

impl<'a, 'w> ArrWriter<'a, 'w> {
    fn open(writer: &'a mut JsonOut<'w>) -> Result<Self, serde_json::Error> {
        writer.write_all(b"[").map_err(serde_json::Error::io)?;
        Ok(Self {
            writer,
            first: true,
            scratch: None,
        })
    }

    fn separate(&mut self) -> Result<(), serde_json::Error> {
        if !self.first {
            self.writer.write_all(b",").map_err(serde_json::Error::io)?;
        }
        self.first = false;
        Ok(())
    }

    fn item<V: Serialize + ?Sized>(&mut self, value: &V) -> Result<(), serde_json::Error> {
        self.separate()?;
        write_compact(self.writer, value)
    }

    fn before_row(
        &mut self,
    ) -> Result<(&mut JsonOut<'w>, &mut crate::wire_capture::RowScratch), serde_json::Error> {
        self.separate()?;
        let scratch = self
            .scratch
            .get_or_insert_with(crate::wire_capture::RowScratch::new);
        Ok((self.writer, scratch))
    }

    fn close(self) -> Result<(), serde_json::Error> {
        self.writer.write_all(b"]").map_err(serde_json::Error::io)
    }
}

// ---------------------------------------------------------------------------
// Single-row projection helpers
// ---------------------------------------------------------------------------

fn patch_actions_value(
    actions: &mut Value,
    harmonized_comment: Option<&str>,
    config_fixable_dup: bool,
    lean_shared: Option<&Map<String, Value>>,
) {
    let Some(items) = actions.as_array_mut() else {
        return;
    };
    for action in items {
        if let Some(comment) = harmonized_comment
            && action.get("type").and_then(Value::as_str) == Some("suppress-line")
        {
            action["comment"] = Value::String(comment.to_owned());
        }
        if config_fixable_dup && action.get("type").and_then(Value::as_str) == Some("add-to-config")
        {
            action["auto_fixable"] = Value::Bool(true);
        }
        if let Some(shared) = lean_shared
            && !shared.is_empty()
            && let Some(map) = action.as_object_mut()
        {
            remove_shared_text(map, shared);
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "single-row projection threads kind, rule key, prefix, and optional overlays directly"
)]
fn emit_projected_item<T: Serialize>(
    arr: &mut ArrWriter<'_, '_>,
    kind: &str,
    key: &str,
    default_rule: &str,
    item: &T,
    prefix: &RootPrefix<'_>,
    harmonized_comment: Option<&str>,
    config_fixable_dup: bool,
    lean_shared: Option<&Map<String, Value>>,
) -> Result<(), serde_json::Error> {
    let (writer, scratch) = arr.before_row()?;
    crate::wire_capture::write_compact_wire_row(
        writer,
        scratch,
        kind,
        key,
        default_rule,
        &relative(item, prefix),
        harmonized_comment,
        config_fixable_dup,
        lean_shared,
        patch_actions_value,
    )
}

// ---------------------------------------------------------------------------
// Pre-counts for summary.by_rule (placed before findings in wire JSON)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum CheckSlice {
    All,
    DeadCodeOnly,
    ArchitectureOnly,
}

impl CheckSlice {
    fn includes(self, key: &str) -> bool {
        let is_arch = ARCHITECTURE_RESULT_KEYS.contains(&key);
        match self {
            Self::All => true,
            Self::DeadCodeOnly => !is_arch,
            Self::ArchitectureOnly => is_arch,
        }
    }
}

macro_rules! for_each_check_family_key {
    ($meta:expr, $results:expr, $on_slice:ident) => {{
        let meta = $meta;
        match meta.result_key {
            "unused_files" => $on_slice!(meta, &$results.unused_files),
            "unused_exports" => $on_slice!(meta, &$results.unused_exports),
            "unused_types" => $on_slice!(meta, &$results.unused_types),
            "private_type_leaks" => $on_slice!(meta, &$results.private_type_leaks),
            "deprecated_exports_in_use" => {
                $on_slice!(meta, &$results.deprecated_exports_in_use)
            }
            "unused_dependencies" => $on_slice!(meta, &$results.unused_dependencies),
            "unused_dev_dependencies" => $on_slice!(meta, &$results.unused_dev_dependencies),
            "unused_optional_dependencies" => {
                $on_slice!(meta, &$results.unused_optional_dependencies)
            }
            "unused_enum_members" => $on_slice!(meta, &$results.unused_enum_members),
            "unused_class_members" => $on_slice!(meta, &$results.unused_class_members),
            "unused_protected_class_members" => {
                $on_slice!(meta, &$results.unused_protected_class_members)
            }
            "unused_frozen_object_members" => {
                $on_slice!(meta, &$results.unused_frozen_object_members)
            }
            "namespace_escapes" => $on_slice!(meta, &$results.namespace_escapes),
            "unused_namespace_members" => {
                $on_slice!(meta, &$results.unused_namespace_members)
            }
            "unused_store_members" => $on_slice!(meta, &$results.unused_store_members),
            "unprovided_injects" => $on_slice!(meta, &$results.unprovided_injects),
            "writes_outside_transaction" => {
                $on_slice!(meta, &$results.writes_outside_transaction)
            }
            "unrendered_components" => $on_slice!(meta, &$results.unrendered_components),
            "unused_component_props" => $on_slice!(meta, &$results.unused_component_props),
            "absent_component_props" => $on_slice!(meta, &$results.absent_component_props),
            "constant_parameters" => $on_slice!(meta, &$results.constant_parameters),
            "unused_return_keys" => $on_slice!(meta, &$results.unused_return_keys),
            "unused_argument_keys" => $on_slice!(meta, &$results.unused_argument_keys),
            "absent_component_slots" => $on_slice!(meta, &$results.absent_component_slots),
            "absent_component_listeners" => $on_slice!(meta, &$results.absent_component_listeners),
            "unused_component_emits" => $on_slice!(meta, &$results.unused_component_emits),
            "unused_component_inputs" => $on_slice!(meta, &$results.unused_component_inputs),
            "unused_component_outputs" => {
                $on_slice!(meta, &$results.unused_component_outputs)
            }
            "unused_svelte_events" => $on_slice!(meta, &$results.unused_svelte_events),
            "unused_effect_layers" => $on_slice!(meta, &$results.unused_effect_layers),
            "unused_tagged_errors" => $on_slice!(meta, &$results.unused_tagged_errors),
            "unproduced_catch_tags" => $on_slice!(meta, &$results.unproduced_catch_tags),
            "unused_server_actions" => $on_slice!(meta, &$results.unused_server_actions),
            "unused_load_data_keys" => $on_slice!(meta, &$results.unused_load_data_keys),
            "unresolved_imports" => $on_slice!(meta, &$results.unresolved_imports),
            "unlisted_dependencies" => $on_slice!(meta, &$results.unlisted_dependencies),
            "unlisted_binaries" => $on_slice!(meta, &$results.unlisted_binaries),
            "duplicate_exports" => $on_slice!(meta, &$results.duplicate_exports),
            "duplicate_export_aliases" => {
                $on_slice!(meta, &$results.duplicate_export_aliases)
            }
            "type_only_dependencies" => $on_slice!(meta, &$results.type_only_dependencies),
            "test_only_dependencies" => $on_slice!(meta, &$results.test_only_dependencies),
            "dev_dependencies_in_production" => {
                $on_slice!(meta, &$results.dev_dependencies_in_production)
            }
            "test_only_exports" => $on_slice!(meta, &$results.test_only_exports),
            "test_only_files" => $on_slice!(meta, &$results.test_only_files),
            "unconsumed_workspace_exports" => {
                $on_slice!(meta, &$results.unconsumed_workspace_exports)
            }
            "unused_package_imports" => $on_slice!(meta, &$results.unused_package_imports),
            "missing_package_targets" => $on_slice!(meta, &$results.missing_package_targets),
            "low_signal_tests" => $on_slice!(meta, &$results.low_signal_tests),
            "missing_unique_constraints" => $on_slice!(meta, &$results.missing_unique_constraints),
            "circular_dependencies" => $on_slice!(meta, &$results.circular_dependencies),
            "re_export_cycles" => $on_slice!(meta, &$results.re_export_cycles),
            "package_cycles" => $on_slice!(meta, &$results.package_cycles),
            "boundary_violations" => $on_slice!(meta, &$results.boundary_violations),
            "boundary_coverage_violations" => {
                $on_slice!(meta, &$results.boundary_coverage_violations)
            }
            "boundary_call_violations" => {
                $on_slice!(meta, &$results.boundary_call_violations)
            }
            "policy_violations" => $on_slice!(meta, &$results.policy_violations),
            "stale_suppressions" => $on_slice!(meta, &$results.stale_suppressions),
            "unused_catalog_entries" => $on_slice!(meta, &$results.unused_catalog_entries),
            "empty_catalog_groups" => $on_slice!(meta, &$results.empty_catalog_groups),
            "unresolved_catalog_references" => {
                $on_slice!(meta, &$results.unresolved_catalog_references)
            }
            "unused_dependency_overrides" => {
                $on_slice!(meta, &$results.unused_dependency_overrides)
            }
            "misconfigured_dependency_overrides" => {
                $on_slice!(meta, &$results.misconfigured_dependency_overrides)
            }
            "invalid_client_exports" => $on_slice!(meta, &$results.invalid_client_exports),
            "mixed_client_server_barrels" => {
                $on_slice!(meta, &$results.mixed_client_server_barrels)
            }
            "misplaced_directives" => $on_slice!(meta, &$results.misplaced_directives),
            "route_collisions" => $on_slice!(meta, &$results.route_collisions),
            "dynamic_segment_name_conflicts" => {
                $on_slice!(meta, &$results.dynamic_segment_name_conflicts)
            }
            "prop_drilling_chains" => $on_slice!(meta, &$results.prop_drilling_chains),
            "thin_wrappers" => $on_slice!(meta, &$results.thin_wrappers),
            "duplicate_prop_shapes" => $on_slice!(meta, &$results.duplicate_prop_shapes),
            other => unreachable!("unhandled result finding key: {other}"),
        }
    }};
}

macro_rules! for_each_check_family {
    ($results:expr, $slice:expr, $on_slice:ident) => {{
        for meta in result_finding_metas() {
            if !$slice.includes(meta.result_key) {
                continue;
            }
            for_each_check_family_key!(meta, $results, $on_slice);
        }
    }};
}

fn count_check_rules(results: &AnalysisResults, slice: CheckSlice) -> Counts {
    let mut counts = Counts::new();
    macro_rules! count_slice {
        ($meta:expr, $items:expr) => {{
            let len = $items.len();
            if len > 0 {
                if $meta.result_key == "stale_suppressions" {
                    let missing = results
                        .stale_suppressions
                        .iter()
                        .filter(|s| s.missing_reason)
                        .count();
                    let stale = len - missing;
                    if stale > 0 {
                        *counts.entry($meta.code.to_owned()).or_default() += stale;
                    }
                    if missing > 0 {
                        *counts
                            .entry("missing-suppression-reason".to_owned())
                            .or_default() += missing;
                    }
                } else {
                    *counts.entry($meta.code.to_owned()).or_default() += len;
                }
            }
        }};
    }
    for_each_check_family!(results, slice, count_slice);
    counts
}

fn count_duplication_rules(report: &DuplicationReport) -> Counts {
    let mut counts = Counts::new();
    if !report.clone_groups.is_empty() {
        counts.insert("code-duplication".to_owned(), report.clone_groups.len());
    }
    if !report.range_marker_problems.is_empty() {
        counts.insert(
            "invalid-suppression-marker".to_owned(),
            report.range_marker_problems.len(),
        );
    }
    if !report.stale_suppressions.is_empty() {
        let missing = report
            .stale_suppressions
            .iter()
            .filter(|s| s.missing_reason)
            .count();
        let stale = report.stale_suppressions.len() - missing;
        if stale > 0 {
            counts.insert("stale-suppression".to_owned(), stale);
        }
        if missing > 0 {
            counts.insert("missing-suppression-reason".to_owned(), missing);
        }
    }
    counts
}

fn count_duplication_payload_rules<M: CloneMetadata>(
    payload: &DuplicationReportPayload<M>,
) -> Counts {
    let mut counts = Counts::new();
    if !payload.clone_groups.is_empty() {
        counts.insert("code-duplication".to_owned(), payload.clone_groups.len());
    }
    if !payload.range_marker_problems.is_empty() {
        counts.insert(
            "invalid-suppression-marker".to_owned(),
            payload.range_marker_problems.len(),
        );
    }
    if !payload.stale_suppressions.is_empty() {
        let missing = payload
            .stale_suppressions
            .iter()
            .filter(|s| s.missing_reason)
            .count();
        let stale = payload.stale_suppressions.len() - missing;
        if stale > 0 {
            counts.insert("stale-suppression".to_owned(), stale);
        }
        if missing > 0 {
            counts.insert("missing-suppression-reason".to_owned(), missing);
        }
    }
    counts
}

/// The prop-drilling chains of `health` that `dead_code` does not report, with
/// their index in the health report. Both sections read the same analysis, and
/// `dead_code` owns the gate.
fn health_only_prop_drilling<'a>(
    report: &'a HealthReport,
    dead_code: Option<&AnalysisResults>,
) -> Vec<(usize, &'a PropDrillingChainFinding)> {
    let shared: FxHashSet<&str> = dead_code
        .into_iter()
        .flat_map(|results| &results.prop_drilling_chains)
        .filter_map(|finding| finding.finding_id.as_deref())
        .collect();
    report
        .prop_drilling_chains
        .iter()
        .enumerate()
        .filter(|(_, finding)| {
            finding
                .finding_id
                .as_deref()
                .is_none_or(|id| !shared.contains(id))
        })
        .collect()
}

fn count_health_rules(report: &HealthReport, prop_drilling: usize) -> Counts {
    let mut counts = Counts::new();
    for row in &report.findings {
        let exceeded = serde_json::to_value(row.violation.exceeded)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned));
        let rule = exceeded
            .as_deref()
            .and_then(complexity_rule_code)
            .unwrap_or("complexity");
        *counts.entry(rule.to_owned()).or_default() += 1;
    }
    if !report.threshold_findings.is_empty() {
        *counts
            .entry("invalid-threshold-override".to_owned())
            .or_default() += report.threshold_findings.len();
    }
    for row in &report.styling_findings {
        let rule = styling_rule_code(&row.code).unwrap_or("styling");
        *counts.entry(rule.to_owned()).or_default() += 1;
    }
    if prop_drilling > 0 {
        *counts.entry("prop-drilling".to_owned()).or_default() += prop_drilling;
    }
    if let Some(gaps) = &report.coverage_gaps {
        if !gaps.files.is_empty() {
            *counts.entry("untested-file".to_owned()).or_default() += gaps.files.len();
        }
        if !gaps.exports.is_empty() {
            *counts.entry("untested-export".to_owned()).or_default() += gaps.exports.len();
        }
    }
    counts
}

fn merge_counts(total: &mut Counts, section: &Counts) {
    for (rule, count) in section {
        *total.entry(rule.clone()).or_default() += *count;
    }
}

fn collect_lean_shared_actions(
    results: &AnalysisResults,
    prefix: &RootPrefix<'_>,
    harmonized: &rustc_hash::FxHashMap<(&'static str, usize), String>,
    config_fixable: bool,
) -> Result<Map<String, Value>, serde_json::Error> {
    let mut tallies: Vec<TypeTally> = Vec::new();
    macro_rules! tally_slice {
        ($meta:expr, $items:expr) => {{
            let fix_dup = config_fixable && $meta.result_key == "duplicate_exports";
            for (idx, item) in $items.iter().enumerate() {
                let mut row = serde_json::to_value(relative(item, prefix))?;
                if let Some(actions) = row.get_mut("actions") {
                    let comment = harmonized.get(&($meta.result_key, idx));
                    patch_actions_value(actions, comment.map(String::as_str), fix_dup, None);
                }
                if let Some(actions) = row.get("actions").and_then(Value::as_array) {
                    for action in actions {
                        if let Some(map) = action.as_object() {
                            tally_action(&mut tallies, map);
                        }
                    }
                }
            }
        }};
    }
    for_each_check_family!(results, CheckSlice::All, tally_slice);
    Ok(shared_action_text(&tallies))
}

#[expect(
    clippy::too_many_arguments,
    reason = "check finding stream threads slice selector, prefix, and overlays"
)]
fn write_check_findings(
    arr: &mut ArrWriter<'_, '_>,
    kind: &str,
    results: &AnalysisResults,
    slice: CheckSlice,
    prefix: &RootPrefix<'_>,
    harmonized: &rustc_hash::FxHashMap<(&'static str, usize), String>,
    config_fixable: bool,
    lean_shared: Option<&Map<String, Value>>,
) -> Result<(), serde_json::Error> {
    macro_rules! emit_slice {
        ($meta:expr, $items:expr) => {{
            let fix_dup = config_fixable && $meta.result_key == "duplicate_exports";
            for (idx, item) in $items.iter().enumerate() {
                emit_projected_item(
                    arr,
                    kind,
                    $meta.result_key,
                    $meta.code,
                    item,
                    prefix,
                    harmonized.get(&($meta.result_key, idx)).map(String::as_str),
                    fix_dup,
                    lean_shared,
                )?;
            }
        }};
    }
    if lean_shared.is_none() && slice.includes("unused_files") && !results.unused_files.is_empty() {
        for meta in result_finding_metas() {
            if !slice.includes(meta.result_key) {
                continue;
            }
            if meta.result_key == "unused_files" {
                for (idx, item) in results.unused_files.iter().enumerate() {
                    if let Some(comment) = harmonized.get(&("unused_files", idx)) {
                        emit_projected_item(
                            arr,
                            kind,
                            "unused_files",
                            meta.code,
                            item,
                            prefix,
                            Some(comment.as_str()),
                            false,
                            None,
                        )?;
                    } else {
                        let (writer, scratch) = arr.before_row()?;
                        crate::wire_capture::write_compact_unused_file_row(
                            writer, scratch, kind, item, prefix,
                        )?;
                    }
                }
                continue;
            }
            for_each_check_family_key!(meta, results, emit_slice);
        }
        return Ok(());
    }
    for_each_check_family!(results, slice, emit_slice);
    Ok(())
}

/// The root `type_aware` status of a report.
pub(crate) fn type_aware_status(meta: Option<&fallow_types::envelope::TypeAwareMeta>) -> Value {
    let version = meta
        .and_then(|m| {
            serde_json::to_value(m).ok().and_then(|v| {
                v.get("backend_version")
                    .or_else(|| v.get("sidecar_version"))
                    .cloned()
            })
        })
        .unwrap_or(Value::Null);
    json!({
        "enabled": meta.is_some(),
        "version": version,
    })
}

fn has_no_source_files_diagnostic(
    diagnostics: &[fallow_types::workspace::WorkspaceDiagnostic],
) -> bool {
    diagnostics.iter().any(|d| {
        matches!(
            d.kind,
            WorkspaceDiagnosticKind::NoSourceFilesAnalyzed { .. }
        )
    })
}

// ---------------------------------------------------------------------------
// Standalone `dead-code` and `architecture` streaming JSON
// ---------------------------------------------------------------------------

/// Stream a `dead-code` or `architecture` JSON report directly to `writer`.
///
/// # Errors
///
/// Returns a `serde_json::Error` if serialization or writing fails.
#[expect(
    clippy::too_many_lines,
    reason = "sequential envelope emission preserves exact wire JSON key order"
)]
pub fn write_check_wire_json(
    writer: &mut dyn Write,
    input: CheckJsonOutputInput<'_>,
    pretty: bool,
    lean: bool,
) -> Result<(), serde_json::Error> {
    let command = input.envelope;
    let kind = command.kind();
    let lean = lean && command == CheckEnvelope::DeadCode;
    let root_str = format!("{}/", input.root.display());
    let prefix = RootPrefix::new(&root_str);

    let mut run_id = input.telemetry_analysis_run_id;
    let mut output = check_envelope(CheckOutputInput {
        schema_version: command.schema_version(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        results: input.results,
        elapsed: input.elapsed,
        config_fixable: input.config_fixable,
        meta: input.meta,
        workspace_diagnostics: input.workspace_diagnostics,
        next_steps: input.next_steps,
    });
    output.production = input.extras.production;
    output.package_baselines = input.extras.package_baselines;
    output.baseline_deltas = input.extras.baseline_deltas;
    output.baseline = input.extras.baseline;
    output.baseline_staleness = input.extras.baseline_staleness;
    output.finding_id_query = input.extras.finding_id_query;
    output.regression = input.extras.regression;
    output.gate_outcomes = input.extras.gate_outcomes;
    output.request_outcomes = input.extras.request_outcomes;
    output.add_analysis_coverage(command);
    if let Some(telemetry) = output
        .meta
        .as_mut()
        .and_then(|meta| meta.telemetry.as_mut())
        && let Some(id) = run_id.take()
    {
        telemetry.analysis_run_id = Some(id.to_owned());
    }

    let harmonized = compute_harmonized_comments(Some(output.results), None);
    let lean_shared = if lean {
        collect_lean_shared_actions(
            output.results,
            &prefix,
            &harmonized.dead_code,
            input.config_fixable,
        )?
    } else {
        Map::new()
    };

    let counts = count_check_rules(output.results, CheckSlice::All);
    let total_projected: usize = counts.values().sum();
    let exit_code = apply_ci_gates_and_exit_code(
        kind,
        has_no_source_files_diagnostic(&output.workspace_diagnostics),
        &mut output.gate_outcomes,
    );
    let type_aware = type_aware_status(output.meta.as_ref().and_then(|m| m.type_aware.as_ref()));
    let abstain = output.results.unused_load_data_keys_global_abstain;

    let mut summary = serde_json::to_value(&output.summary)?;
    if let Value::Object(map) = &mut summary {
        crate::wire::retain_owned_counts(map, kind);
        if lean {
            map.retain(|_, count| count.as_u64() != Some(0));
        }
        map.insert("by_rule".into(), serde_json::to_value(&counts)?);
        map.insert("total_findings".into(), json!(total_projected));
    }

    let mut buffered = JsonOut::stream(writer, pretty);
    let mut obj = ObjWriter::open(&mut buffered)?;
    obj.field("kind", kind)?;
    obj.field("protocol_version", &REPORT_PROTOCOL_VERSION)?;
    obj.field("schema_version", &1_u32)?;
    if lean {
        obj.field("profile", crate::lean_profile::LEAN_PROFILE)?;
    }
    obj.field("version", &relative(&output.version, &prefix))?;
    obj.field("elapsed_ms", &output.elapsed_ms)?;
    obj.field("total_findings", &output.total_findings)?;
    if let Some(entries) = &output.entry_points {
        obj.field("entry_points", entries)?;
    }
    if output.production {
        obj.field("production", &true)?;
    }
    obj.field("summary", &summary)?;

    if let Some(shared) = &output.results.shared_state {
        let mut inventory = serde_json::to_value(shared)?;
        crate::shared_state::normalize_paths(&mut inventory, &root_str);
        obj.field("shared_state", &inventory)?;
    }

    write_check_envelope_tail(
        &mut obj,
        &output,
        run_id,
        &lean_shared,
        abstain,
        exit_code,
        lean,
        &prefix,
    )?;

    obj.key("findings")?;
    let mut arr = ArrWriter::open(obj.writer)?;
    write_check_findings(
        &mut arr,
        kind,
        output.results,
        CheckSlice::All,
        &prefix,
        &harmonized.dead_code,
        input.config_fixable,
        lean.then_some(&lean_shared),
    )?;
    arr.close()?;

    obj.field("type_aware", &type_aware)?;
    obj.close()?;
    buffered.finish()
}

#[expect(
    clippy::too_many_arguments,
    reason = "envelope tail keeps exact wire key order for abstain, meta, and exit_code"
)]
fn write_check_envelope_tail(
    obj: &mut ObjWriter<'_, '_>,
    output: &crate::CheckOutput<&AnalysisResults>,
    run_id: Option<&str>,
    shared_actions: &Map<String, Value>,
    abstain: bool,
    exit_code: u8,
    lean: bool,
    prefix: &RootPrefix<'_>,
) -> Result<(), serde_json::Error> {
    if let Some(hidden) = output.results.misplaced_dependencies_hidden {
        obj.field("misplaced_dependencies_hidden", &hidden)?;
    }
    if output.results.cascade_hidden != 0 {
        obj.field("cascade_hidden", &output.results.cascade_hidden)?;
    }
    macro_rules! opt_rel {
        ($($field:ident),+) => {
            $(if let Some(value) = &output.$field {
                obj.field(stringify!($field), &relative(value, prefix))?;
            })+
        };
    }
    opt_rel!(
        baseline_deltas,
        baseline,
        baseline_staleness,
        finding_id_query,
        regression,
        gate_outcomes
    );
    if let Some(requests) = &output.request_outcomes {
        obj.field("request_outcomes", requests)?;
    }
    if !output.package_baselines.is_empty() {
        obj.field(
            "package_baselines",
            &relative(&output.package_baselines, prefix),
        )?;
    }

    let meta_before_diags = output.meta.is_some();
    let meta_after_next_steps =
        !meta_before_diags && (run_id.is_some() || !shared_actions.is_empty());
    let meta_after_exit = !meta_before_diags && !meta_after_next_steps && abstain;

    if meta_before_diags {
        write_check_meta_field(
            obj,
            output.meta.as_ref(),
            run_id,
            shared_actions,
            abstain,
            prefix,
        )?;
    }
    if !output.workspace_diagnostics.is_empty() {
        let diagnostics = relative(&output.workspace_diagnostics, prefix);
        if lean {
            let mut fields = Map::new();
            fields.insert(
                "workspace_diagnostics".into(),
                serde_json::to_value(diagnostics)?,
            );
            crate::lean_pass::group_workspace_diagnostics(&mut fields);
            obj.field("workspace_diagnostics", &fields["workspace_diagnostics"])?;
        } else {
            obj.field("workspace_diagnostics", &diagnostics)?;
        }
    }
    if let Some(coverage) = &output.analysis_coverage {
        obj.field("analysis_coverage", coverage)?;
    }
    if !output.next_steps.is_empty() {
        obj.field("next_steps", &relative(&output.next_steps, prefix))?;
    }
    if meta_after_next_steps {
        write_check_meta_field(obj, None, run_id, shared_actions, abstain, prefix)?;
    }
    obj.field("exit_code", &exit_code)?;
    if meta_after_exit {
        obj.field(
            "_meta",
            &json!({ "unused_load_data_keys_global_abstain": true }),
        )?;
    }
    Ok(())
}

fn write_check_meta_field(
    obj: &mut ObjWriter<'_, '_>,
    meta: Option<&Meta>,
    run_id: Option<&str>,
    shared_actions: &Map<String, Value>,
    abstain: bool,
    prefix: &RootPrefix<'_>,
) -> Result<(), serde_json::Error> {
    #[derive(Serialize)]
    struct RunId<'a> {
        analysis_run_id: std::borrow::Cow<'a, str>,
    }
    #[derive(Serialize)]
    struct MetaDoc<'a, T> {
        #[serde(flatten)]
        details: T,
        #[serde(skip_serializing_if = "Option::is_none")]
        telemetry: Option<RunId<'a>>,
        #[serde(skip_serializing_if = "Map::is_empty")]
        actions: &'a Map<String, Value>,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        unused_load_data_keys_global_abstain: bool,
    }
    let doc = MetaDoc {
        details: relative(&meta, prefix),
        telemetry: run_id.map(|id| RunId {
            analysis_run_id: strip_root_prefix_str(id, prefix),
        }),
        actions: shared_actions,
        unused_load_data_keys_global_abstain: abstain,
    };
    obj.field("_meta", &doc)
}

// ---------------------------------------------------------------------------
// Combined (`bare`) streaming JSON
// ---------------------------------------------------------------------------

/// Stream a bare `fallow --format json` combined report directly to `writer`.
///
/// # Errors
///
/// Returns a `serde_json::Error` if serialization or writing fails.
pub fn write_combined_wire_json<M: CloneMetadata>(
    writer: &mut dyn Write,
    input: CombinedJsonOutputInput<'_, M>,
    duplication_report: Option<&DuplicationReport>,
    duplication_baseline: Option<&BaselineStaleness>,
    pretty: bool,
) -> Result<(), serde_json::Error> {
    write_combined_wire_json_with_fingerprints(
        writer,
        input,
        duplication_report,
        duplication_baseline,
        None,
        pretty,
    )
}

#[expect(
    clippy::too_many_lines,
    reason = "sequential combined envelope emission preserves exact wire JSON key order"
)]
pub(crate) fn write_combined_wire_json_with_fingerprints<M: CloneMetadata>(
    writer: &mut dyn Write,
    mut input: CombinedJsonOutputInput<'_, M>,
    duplication_report: Option<&DuplicationReport>,
    duplication_baseline: Option<&BaselineStaleness>,
    precomputed_fingerprints: Option<&(M::Fingerprints, Vec<String>)>,
    pretty: bool,
) -> Result<(), serde_json::Error> {
    let root_str = format!("{}/", input.root.display());
    let prefix = RootPrefix::new(&root_str);

    let harmonized =
        compute_harmonized_comments(input.check.as_ref().map(|c| c.results), input.health);

    let mut total_counts = Counts::new();
    let check_counts = input
        .check
        .as_ref()
        .map(|c| count_check_rules(c.results, CheckSlice::DeadCodeOnly));
    let arch_counts = input
        .check
        .as_ref()
        .map(|c| count_check_rules(c.results, CheckSlice::ArchitectureOnly));
    let dup_counts = duplication_report
        .map(count_duplication_rules)
        .or_else(|| input.duplication.map(count_duplication_payload_rules));
    let shared_reports = SharedReports::from_skipped(&input.skipped);
    // Without a `dead_code` section, `health` is the only section with chains.
    let dead_code = input
        .check
        .as_ref()
        .filter(|_| shared_reports != SharedReports::Architecture)
        .map(|c| c.results);
    let health_chains = input
        .health
        .map_or_default(|health| health_only_prop_drilling(health, dead_code));
    let health_counts = input
        .health
        .map(|health| count_health_rules(health, health_chains.len()));

    for section in [
        check_counts.as_ref(),
        arch_counts.as_ref(),
        dup_counts.as_ref(),
        health_counts.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        merge_counts(&mut total_counts, section);
    }

    let exit_code = apply_ci_gates_and_exit_code(
        "combined",
        has_no_source_files_diagnostic(&input.workspace_diagnostics),
        &mut input.gate_outcomes,
    );
    let type_aware = type_aware_status(
        input
            .type_aware
            .as_ref()
            .or(input.health_type_aware.as_ref()),
    );

    let combined_meta = build_combined_wire_meta(&input, duplication_report.is_some());
    let mut buffered = JsonOut::stream(writer, pretty);
    let mut obj = ObjWriter::open(&mut buffered)?;

    obj.field("kind", "combined")?;
    obj.field("protocol_version", &REPORT_PROTOCOL_VERSION)?;
    obj.field("schema_version", &1_u32)?;
    obj.field(
        "version",
        &ToolVersion(env!("CARGO_PKG_VERSION").to_owned()),
    )?;
    obj.field(
        "elapsed_ms",
        &ElapsedMs(u64::try_from(input.elapsed.as_millis()).unwrap_or(u64::MAX)),
    )?;
    if let Some(v) = &input.gate_outcomes {
        obj.field("gate_outcomes", &relative(v, &prefix))?;
    }
    if let Some(v) = &input.request_outcomes {
        obj.field("request_outcomes", v)?;
    }
    if !input.package_baselines.is_empty() {
        obj.field(
            "package_baselines",
            &relative(&input.package_baselines, &prefix),
        )?;
    }
    if let Some(grouped_by) = input.grouped_by {
        obj.field("grouped_by", &grouped_by)?;
    }
    if let Some(meta) = &combined_meta.before_sections {
        obj.field("_meta", meta)?;
    }

    if let Some(report) = duplication_report {
        write_combined_duplication_from_report::<M>(
            &mut obj,
            report,
            precomputed_fingerprints,
            &prefix,
            dup_counts.as_ref().unwrap_or(&Counts::new()),
        )?;
    } else if let Some(payload) = input.duplication {
        write_combined_duplication_from_payload(
            &mut obj,
            payload,
            &prefix,
            dup_counts.as_ref().unwrap_or(&Counts::new()),
        )?;
    }
    if let Some(health) = input.health {
        write_combined_health_section(
            &mut obj,
            CombinedHealthSection {
                report: health,
                grouping: input.health_grouping,
                prefix: &prefix,
                harmonized: &harmonized,
                counts: health_counts.as_ref().unwrap_or(&Counts::new()),
                prop_drilling: &health_chains,
            },
        )?;
    }
    if !input.workspace_diagnostics.is_empty() {
        obj.field(
            "workspace_diagnostics",
            &relative(&input.workspace_diagnostics, &prefix),
        )?;
    }
    if !input.next_steps.is_empty() {
        obj.field("next_steps", &relative(&input.next_steps, &prefix))?;
    }
    if !input.skipped.is_empty() {
        obj.field("skipped", &relative(&input.skipped, &prefix))?;
    }
    if let Some(meta) = &combined_meta.after_skipped {
        obj.field("_meta", meta)?;
    }
    obj.field("exit_code", &exit_code)?;

    let check_baseline = input
        .check
        .as_ref()
        .and_then(|c| c.extras.baseline_staleness.as_ref());
    if let Some(section) = &input.check {
        let (slice, counts) = if shared_reports == SharedReports::Architecture {
            (CheckSlice::ArchitectureOnly, &arch_counts)
        } else {
            (CheckSlice::DeadCodeOnly, &check_counts)
        };
        write_combined_check_section(
            &mut obj,
            section,
            slice,
            &prefix,
            &harmonized,
            counts.as_ref().unwrap_or(&Counts::new()),
        )?;
        if shared_reports == SharedReports::Both {
            write_combined_architecture_section(
                &mut obj,
                section,
                &prefix,
                &harmonized,
                arch_counts.as_ref().unwrap_or(&Counts::new()),
            )?;
        }
    }

    let health_baseline = input
        .health
        .and_then(|h| h.summary.baseline_staleness.as_ref());
    write_combined_hoisted_baselines(
        &mut obj,
        shared_reports,
        check_baseline,
        duplication_baseline,
        health_baseline,
        &prefix,
    )?;

    let total_findings: usize = total_counts.values().sum();
    obj.field(
        "summary",
        &json!({ "by_rule": total_counts, "total_findings": total_findings }),
    )?;
    obj.field("type_aware", &type_aware)?;
    obj.close()?;
    buffered.finish()
}

fn write_combined_hoisted_baselines(
    obj: &mut ObjWriter<'_, '_>,
    shared_reports: SharedReports,
    check_baseline: Option<&BaselineStaleness>,
    duplication_baseline: Option<&BaselineStaleness>,
    health_baseline: Option<&BaselineStaleness>,
    prefix: &RootPrefix<'_>,
) -> Result<(), serde_json::Error> {
    if check_baseline.is_none() && duplication_baseline.is_none() && health_baseline.is_none() {
        return Ok(());
    }
    obj.key("baseline_staleness")?;
    let mut bs = ObjWriter::open(obj.writer)?;
    for &section_key in crate::wire::BASELINE_STALENESS_SECTION_ORDER {
        let value = match section_key {
            "dead_code" if shared_reports != SharedReports::Architecture => check_baseline,
            "architecture" if shared_reports == SharedReports::Architecture => check_baseline,
            "duplication" => duplication_baseline,
            "health" => health_baseline,
            _ => None,
        };
        if let Some(baseline) = value {
            bs.field(section_key, &relative(baseline, prefix))?;
        }
    }
    bs.close()
}

/// Write the section that holds the data of the shared analysis. It is
/// `dead_code`, or `architecture` when the run leaves the dead-code report out.
fn write_combined_check_section(
    obj: &mut ObjWriter<'_, '_>,
    section: &crate::combined_output::CombinedCheckJsonSection<'_>,
    slice: CheckSlice,
    prefix: &RootPrefix<'_>,
    harmonized: &HarmonizedComments,
    counts: &Counts,
) -> Result<(), serde_json::Error> {
    let (key, kind, envelope, other) = if slice == CheckSlice::ArchitectureOnly {
        (
            "architecture",
            "architecture",
            CheckEnvelope::Architecture,
            CheckSlice::DeadCodeOnly,
        )
    } else {
        (
            "dead_code",
            "dead-code",
            CheckEnvelope::DeadCode,
            CheckSlice::ArchitectureOnly,
        )
    };
    let other_total: usize = count_check_rules(section.results, other).values().sum();
    let check_total = section.results.total_findings().saturating_sub(other_total);
    let output = check_envelope(CheckOutputInput {
        schema_version: envelope.schema_version(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        results: section.results,
        elapsed: section.elapsed,
        config_fixable: section.config_fixable,
        meta: None,
        workspace_diagnostics: Vec::new(),
        next_steps: Vec::new(),
    });
    let rule_total: usize = counts.values().sum();
    let mut summary = serde_json::to_value(&output.summary)?;
    if let Value::Object(map) = &mut summary {
        crate::wire::retain_owned_counts(map, kind);
        map.insert("total_findings".into(), json!(rule_total));
        map.insert("by_rule".into(), serde_json::to_value(counts)?);
    }

    obj.key(key)?;
    let mut sec = ObjWriter::open(obj.writer)?;
    sec.field("schema_version", &1_u32)?;
    sec.field("version", &relative(&output.version, prefix))?;
    sec.field("elapsed_ms", &output.elapsed_ms)?;
    sec.field("total_findings", &check_total)?;
    if let Some(entries) = &output.entry_points {
        sec.field("entry_points", entries)?;
    }
    if section.extras.production {
        sec.field("production", &true)?;
    }
    sec.field("summary", &summary)?;
    if let Some(shared) = &section.results.shared_state {
        let mut inventory = serde_json::to_value(shared)?;
        crate::shared_state::normalize_paths(
            &mut inventory,
            &format!("{}/", section.root.display()),
        );
        sec.field("shared_state", &inventory)?;
    }
    if let Some(hidden) = section.results.misplaced_dependencies_hidden {
        sec.field("misplaced_dependencies_hidden", &hidden)?;
    }
    if section.results.cascade_hidden > 0 {
        sec.field("cascade_hidden", &section.results.cascade_hidden)?;
    }
    write_combined_check_extras(&mut sec, &section.extras, prefix)?;
    if section.results.unused_load_data_keys_global_abstain {
        sec.field(
            "_meta",
            &json!({"unused_load_data_keys_global_abstain": true}),
        )?;
    }
    sec.key("findings")?;
    let mut arr = ArrWriter::open(sec.writer)?;
    write_check_findings(
        &mut arr,
        kind,
        section.results,
        slice,
        prefix,
        &harmonized.dead_code,
        section.config_fixable,
        None,
    )?;
    arr.close()?;
    sec.close()
}

/// Write the data that the run adds to the shared analysis, such as the
/// baseline match and the regression result.
fn write_combined_check_extras(
    sec: &mut ObjWriter<'_, '_>,
    extras: &crate::json_output::CheckJsonExtraOutputs,
    prefix: &RootPrefix<'_>,
) -> Result<(), serde_json::Error> {
    if let Some(v) = &extras.baseline_deltas {
        sec.field("baseline_deltas", &relative(v, prefix))?;
    }
    if let Some(v) = &extras.baseline {
        sec.field("baseline", &relative(v, prefix))?;
    }
    if let Some(v) = &extras.finding_id_query {
        sec.field("finding_id_query", &relative(v, prefix))?;
    }
    if let Some(v) = &extras.regression {
        sec.field("regression", &relative(v, prefix))?;
    }
    if let Some(v) = &extras.gate_outcomes {
        sec.field("gate_outcomes", &relative(v, prefix))?;
    }
    if let Some(v) = &extras.request_outcomes {
        sec.field("request_outcomes", v)?;
    }
    if !extras.package_baselines.is_empty() {
        sec.field(
            "package_baselines",
            &relative(&extras.package_baselines, prefix),
        )?;
    }
    Ok(())
}

fn write_combined_architecture_section(
    obj: &mut ObjWriter<'_, '_>,
    section: &crate::combined_output::CombinedCheckJsonSection<'_>,
    prefix: &RootPrefix<'_>,
    harmonized: &HarmonizedComments,
    counts: &Counts,
) -> Result<(), serde_json::Error> {
    let arch_total: usize = counts.values().sum();
    let output = check_envelope(CheckOutputInput {
        schema_version: CheckEnvelope::Architecture.schema_version(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        results: section.results,
        elapsed: section.elapsed,
        config_fixable: section.config_fixable,
        meta: None,
        workspace_diagnostics: Vec::new(),
        next_steps: Vec::new(),
    });
    let mut summary = serde_json::to_value(&output.summary)?;
    if let Value::Object(map) = &mut summary {
        // The total follows the counts in this section.
        map.shift_remove("total_findings");
        crate::wire::retain_owned_counts(map, "architecture");
        map.insert("total_findings".into(), json!(arch_total));
        map.insert("by_rule".into(), serde_json::to_value(counts)?);
    }

    obj.key("architecture")?;
    let mut sec = ObjWriter::open(obj.writer)?;
    sec.field("schema_version", &1_u32)?;
    sec.field("total_findings", &arch_total)?;
    sec.field("summary", &summary)?;
    sec.key("findings")?;
    let mut arr = ArrWriter::open(sec.writer)?;
    write_check_findings(
        &mut arr,
        "architecture",
        section.results,
        CheckSlice::ArchitectureOnly,
        prefix,
        &harmonized.dead_code,
        section.config_fixable,
        None,
    )?;
    arr.close()?;
    sec.close()
}

fn write_combined_duplication_from_report<M: CloneMetadata>(
    obj: &mut ObjWriter<'_, '_>,
    report: &DuplicationReport,
    precomputed_fingerprints: Option<&(M::Fingerprints, Vec<String>)>,
    prefix: &RootPrefix<'_>,
    counts: &Counts,
) -> Result<(), serde_json::Error> {
    let owned_fps;
    let (fp_set, ordered): (&M::Fingerprints, &[String]) = match precomputed_fingerprints {
        Some((set, list)) if list.len() == report.clone_groups.len() => (set, list.as_slice()),
        _ => {
            owned_fps = M::fingerprints(&report.clone_groups);
            (&owned_fps.0, owned_fps.1.as_slice())
        }
    };
    let (_, near_ordered) = if report.near_clone_groups.is_empty() {
        (None, Vec::new())
    } else {
        let (set, list) = M::fingerprints(&report.near_clone_groups);
        (Some(set), list)
    };
    let group_index = crate::duplication_output::index_clone_groups(&report.clone_groups);
    let suggested_names: Vec<Option<String>> = report
        .clone_groups
        .iter()
        .map(M::dominant_identifier)
        .collect();
    let total_findings: usize = counts.values().sum();

    obj.key("duplication")?;
    let mut sec = ObjWriter::open(obj.writer)?;
    sec.field("schema_version", &1_u32)?;

    sec.key("near_clone_groups")?;
    let mut near_arr = ArrWriter::open(sec.writer)?;
    for (group, fp) in report.near_clone_groups.iter().zip(near_ordered) {
        let suggested_name = M::dominant_identifier(group).map(std::borrow::Cow::Owned);
        let finding = crate::duplication_output::BorrowedCloneGroupFinding::new(
            group,
            std::borrow::Cow::Owned(fp),
            suggested_name,
        );
        near_arr.item(&relative(&finding, prefix))?;
    }
    near_arr.close()?;

    sec.key("clone_families")?;
    let mut fam_arr = ArrWriter::open(sec.writer)?;
    for family in &report.clone_families {
        let finding = crate::duplication_output::build_clone_family_finding_for_stream::<M>(
            family,
            &report.clone_groups,
            ordered,
            &suggested_names,
            &group_index,
            fp_set,
        );
        fam_arr.item(&relative(&finding, prefix))?;
    }
    fam_arr.close()?;

    if !report.mirrored_directories.is_empty() {
        sec.field(
            "mirrored_directories",
            &relative(&report.mirrored_directories, prefix),
        )?;
    }
    sec.field("stats", &relative(&report.stats, prefix))?;
    if let Some(profile) = &report.test_harness_profile {
        write_test_harness_profile_from_report::<M>(&mut sec, profile, prefix)?;
    }

    sec.key("findings")?;
    let mut arr = ArrWriter::open(sec.writer)?;
    write_combined_duplication_report_findings(
        &mut arr,
        report,
        ordered,
        &suggested_names,
        prefix,
    )?;
    arr.close()?;
    sec.field(
        "summary",
        &json!({ "by_rule": counts, "total_findings": total_findings }),
    )?;
    sec.close()
}

fn write_test_harness_profile_from_report<M: CloneMetadata>(
    sec: &mut ObjWriter<'_, '_>,
    profile: &fallow_types::duplication::TestHarnessDuplicationProfile,
    prefix: &RootPrefix<'_>,
) -> Result<(), serde_json::Error> {
    let (_, ordered) = if profile.clone_groups.is_empty() {
        (None, Vec::new())
    } else {
        let (set, list) = M::fingerprints(&profile.clone_groups);
        (Some(set), list)
    };
    let (_, near_ordered) = if profile.near_clone_groups.is_empty() {
        (None, Vec::new())
    } else {
        let (set, list) = M::fingerprints(&profile.near_clone_groups);
        (Some(set), list)
    };
    sec.key("test_harness_profile")?;
    let mut obj = ObjWriter::open(sec.writer)?;
    obj.field("report_only", &profile.report_only)?;
    obj.key("clone_groups")?;
    let mut arr = ArrWriter::open(obj.writer)?;
    for (group, fp) in profile.clone_groups.iter().zip(ordered) {
        let suggested_name = M::dominant_identifier(group).map(std::borrow::Cow::Owned);
        let finding = crate::duplication_output::BorrowedCloneGroupFinding::new(
            group,
            std::borrow::Cow::Owned(fp),
            suggested_name,
        );
        arr.item(&relative(&finding, prefix))?;
    }
    arr.close()?;
    if !profile.near_clone_groups.is_empty() {
        obj.key("near_clone_groups")?;
        let mut near_arr = ArrWriter::open(obj.writer)?;
        for (group, fp) in profile.near_clone_groups.iter().zip(near_ordered) {
            let suggested_name = M::dominant_identifier(group).map(std::borrow::Cow::Owned);
            let finding = crate::duplication_output::BorrowedCloneGroupFinding::new(
                group,
                std::borrow::Cow::Owned(fp),
                suggested_name,
            );
            near_arr.item(&relative(&finding, prefix))?;
        }
        near_arr.close()?;
    }
    obj.field("stats", &relative(&profile.stats, prefix))?;
    if !profile.mixed_test_files.is_empty() {
        let paths: Vec<String> = profile
            .mixed_test_files
            .iter()
            .map(|path| path.to_string_lossy().replace('\\', "/"))
            .collect();
        obj.field("mixed_test_files", &relative(&paths, prefix))?;
    }
    obj.close()
}

fn write_combined_duplication_report_findings(
    arr: &mut ArrWriter<'_, '_>,
    report: &DuplicationReport,
    ordered: &[String],
    suggested_names: &[Option<String>],
    prefix: &RootPrefix<'_>,
) -> Result<(), serde_json::Error> {
    for ((group, fp), suggested_name) in
        report.clone_groups.iter().zip(ordered).zip(suggested_names)
    {
        let finding = crate::duplication_output::BorrowedCloneGroupFinding::new(
            group,
            std::borrow::Cow::Borrowed(fp.as_str()),
            suggested_name.as_deref().map(std::borrow::Cow::Borrowed),
        );
        emit_projected_item(
            arr,
            "duplication",
            "clone_groups",
            "code-duplication",
            &finding,
            prefix,
            None,
            false,
            None,
        )?;
    }
    for problem in &report.range_marker_problems {
        emit_projected_item(
            arr,
            "duplication",
            "range_marker_problems",
            "invalid-suppression-marker",
            problem,
            prefix,
            None,
            false,
            None,
        )?;
    }
    for supp in &report.stale_suppressions {
        emit_projected_item(
            arr,
            "duplication",
            "stale_suppressions",
            "stale-suppression",
            supp,
            prefix,
            None,
            false,
            None,
        )?;
    }
    Ok(())
}

fn write_combined_duplication_from_payload<M: CloneMetadata>(
    obj: &mut ObjWriter<'_, '_>,
    payload: &DuplicationReportPayload<M>,
    prefix: &RootPrefix<'_>,
    counts: &Counts,
) -> Result<(), serde_json::Error> {
    let total_findings: usize = counts.values().sum();
    obj.key("duplication")?;
    let mut sec = ObjWriter::open(obj.writer)?;
    sec.field("schema_version", &1_u32)?;
    sec.field(
        "near_clone_groups",
        &relative(&payload.near_clone_groups, prefix),
    )?;
    sec.field("clone_families", &relative(&payload.clone_families, prefix))?;
    if !payload.mirrored_directories.is_empty() {
        sec.field(
            "mirrored_directories",
            &relative(&payload.mirrored_directories, prefix),
        )?;
    }
    sec.field("stats", &relative(&payload.stats, prefix))?;
    if let Some(profile) = &payload.test_harness_profile {
        sec.field("test_harness_profile", &relative(profile, prefix))?;
    }
    if !payload.clone_regions.is_empty() {
        sec.field("clone_regions", &relative(&payload.clone_regions, prefix))?;
    }
    sec.key("findings")?;
    let mut arr = ArrWriter::open(sec.writer)?;
    for group in &payload.clone_groups {
        emit_projected_item(
            &mut arr,
            "duplication",
            "clone_groups",
            "code-duplication",
            group,
            prefix,
            None,
            false,
            None,
        )?;
    }
    for problem in &payload.range_marker_problems {
        emit_projected_item(
            &mut arr,
            "duplication",
            "range_marker_problems",
            "invalid-suppression-marker",
            problem,
            prefix,
            None,
            false,
            None,
        )?;
    }
    for supp in &payload.stale_suppressions {
        emit_projected_item(
            &mut arr,
            "duplication",
            "stale_suppressions",
            "stale-suppression",
            supp,
            prefix,
            None,
            false,
            None,
        )?;
    }
    arr.close()?;
    sec.field(
        "summary",
        &json!({ "by_rule": counts, "total_findings": total_findings }),
    )?;
    sec.close()
}

#[derive(Clone, Copy)]
struct CombinedHealthSection<'a> {
    report: &'a HealthReport,
    grouping: Option<&'a crate::HealthGrouping>,
    prefix: &'a RootPrefix<'a>,
    harmonized: &'a HarmonizedComments,
    counts: &'a Counts,
    prop_drilling: &'a [(usize, &'a PropDrillingChainFinding)],
}

fn write_health_grouping_fields(
    sec: &mut ObjWriter<'_, '_>,
    grouping: &crate::HealthGrouping,
    prefix: &RootPrefix<'_>,
) -> Result<(), serde_json::Error> {
    sec.field("grouped_by", &grouping.mode)?;
    if let Some(filter) = &grouping.filter {
        sec.field("group_filter", filter)?;
    }
    let mut groups_value = serde_json::to_value(relative(&grouping.groups, prefix))?;
    if let Some(groups) = groups_value.as_array_mut() {
        crate::wire::project_groups(groups, "health");
    }
    sec.field("groups", &groups_value)
}

fn write_combined_health_section(
    obj: &mut ObjWriter<'_, '_>,
    section: CombinedHealthSection<'_>,
) -> Result<(), serde_json::Error> {
    let CombinedHealthSection {
        report,
        grouping,
        prefix,
        harmonized,
        counts,
        prop_drilling,
    } = section;
    let mut summary = serde_json::to_value(relative(&report.summary, prefix))?;
    let total_findings: usize = counts.values().sum();
    if let Value::Object(map) = &mut summary {
        map.shift_remove("baseline_staleness");
        map.insert("by_rule".into(), serde_json::to_value(counts)?);
        map.insert("total_findings".into(), json!(total_findings));
    }

    obj.key("health")?;
    let mut sec = ObjWriter::open(obj.writer)?;
    sec.field("schema_version", &1_u32)?;
    sec.field("summary", &summary)?;
    write_health_score_and_gap_fields(&mut sec, report, prefix)?;
    write_health_runtime_and_style_fields(&mut sec, report, prefix)?;
    if let Some(grouping) = grouping {
        write_health_grouping_fields(&mut sec, grouping, prefix)?;
    }

    sec.key("findings")?;
    let mut arr = ArrWriter::open(sec.writer)?;
    for (idx, item) in report.findings.iter().enumerate() {
        emit_projected_item(
            &mut arr,
            "health",
            "findings",
            "complexity",
            item,
            prefix,
            harmonized.health_findings.get(&idx).map(String::as_str),
            false,
            None,
        )?;
    }
    for item in &report.threshold_findings {
        emit_projected_item(
            &mut arr,
            "health",
            "threshold_findings",
            "invalid-threshold-override",
            item,
            prefix,
            None,
            false,
            None,
        )?;
    }
    for item in &report.styling_findings {
        emit_projected_item(
            &mut arr,
            "health",
            "styling_findings",
            "styling",
            item,
            prefix,
            None,
            false,
            None,
        )?;
    }
    for (idx, item) in prop_drilling {
        emit_projected_item(
            &mut arr,
            "health",
            "prop_drilling_chains",
            "prop-drilling",
            *item,
            prefix,
            harmonized.health_prop_drilling.get(idx).map(String::as_str),
            false,
            None,
        )?;
    }
    write_health_coverage_gap_findings(&mut arr, report, prefix)?;
    arr.close()?;
    sec.close()
}

fn write_health_coverage_gap_findings(
    arr: &mut ArrWriter<'_, '_>,
    report: &HealthReport,
    prefix: &RootPrefix<'_>,
) -> Result<(), serde_json::Error> {
    let Some(gaps) = &report.coverage_gaps else {
        return Ok(());
    };
    for item in &gaps.files {
        emit_projected_item(
            arr,
            "health",
            "files",
            "untested-file",
            item,
            prefix,
            None,
            false,
            None,
        )?;
    }
    for item in &gaps.exports {
        emit_projected_item(
            arr,
            "health",
            "exports",
            "untested-export",
            item,
            prefix,
            None,
            false,
            None,
        )?;
    }
    Ok(())
}

fn write_health_score_and_gap_fields(
    sec: &mut ObjWriter<'_, '_>,
    report: &HealthReport,
    prefix: &RootPrefix<'_>,
) -> Result<(), serde_json::Error> {
    if let Some(sections) = &report.sections {
        sec.field("sections", &relative(sections, prefix))?;
    }
    if !report.threshold_overrides.is_empty() {
        sec.field(
            "threshold_overrides",
            &relative(&report.threshold_overrides, prefix),
        )?;
    }
    if !report.inline_threshold_overrides.is_empty() {
        sec.field(
            "inline_threshold_overrides",
            &relative(&report.inline_threshold_overrides, prefix),
        )?;
    }
    if let Some(crap_unmatched) = &report.crap_unmatched {
        sec.field("crap_unmatched", &relative(crap_unmatched, prefix))?;
    }
    if let Some(vital_signs) = &report.vital_signs {
        sec.field("vital_signs", &relative(vital_signs, prefix))?;
    }
    if let Some(health_score) = &report.health_score {
        sec.field("health_score", &relative(health_score, prefix))?;
    }
    if !report.file_scores.is_empty() {
        sec.field("file_scores", &relative(&report.file_scores, prefix))?;
    }
    if let Some(gaps) = &report.coverage_gaps {
        let mut gaps_val = serde_json::to_value(relative(gaps, prefix))?;
        if let Value::Object(map) = &mut gaps_val {
            map.shift_remove("files");
            map.shift_remove("exports");
        }
        sec.field("coverage_gaps", &gaps_val)?;
    }
    if !report.hotspots.is_empty() {
        sec.field("hotspots", &relative(&report.hotspots, prefix))?;
    }
    if let Some(hotspot_summary) = &report.hotspot_summary {
        sec.field("hotspot_summary", &relative(hotspot_summary, prefix))?;
    }
    if let Some(change_coupling) = &report.change_coupling {
        sec.field("change_coupling", &relative(change_coupling, prefix))?;
    }
    Ok(())
}

fn write_health_runtime_and_style_fields(
    sec: &mut ObjWriter<'_, '_>,
    report: &HealthReport,
    prefix: &RootPrefix<'_>,
) -> Result<(), serde_json::Error> {
    if let Some(shallow) = &report.shallow_directories {
        sec.field("shallow_directories", &relative(shallow, prefix))?;
    }
    if let Some(rt) = &report.runtime_coverage {
        sec.field("runtime_coverage", &relative(rt, prefix))?;
    }
    if let Some(mutation) = &report.mutation {
        sec.field("mutation", &relative(mutation, prefix))?;
    }
    if let Some(ci) = &report.coverage_intelligence {
        sec.field("coverage_intelligence", &relative(ci, prefix))?;
    }
    if !report.large_functions.is_empty() {
        sec.field(
            "large_functions",
            &relative(&report.large_functions, prefix),
        )?;
    }
    if let Some(omitted) = report.large_functions_omitted {
        sec.field("large_functions_omitted", &omitted)?;
    }
    if !report.targets.is_empty() {
        sec.field("targets", &relative(&report.targets, prefix))?;
    }
    if let Some(thresholds) = &report.target_thresholds {
        sec.field("target_thresholds", &relative(thresholds, prefix))?;
    }
    if let Some(trend) = &report.health_trend {
        sec.field("health_trend", &relative(trend, prefix))?;
    }
    if let Some(actions_meta) = &report.actions_meta {
        sec.field("actions_meta", &relative(actions_meta, prefix))?;
    }
    if let Some(fw) = &report.framework_health {
        sec.field("framework_health", &relative(fw, prefix))?;
    }
    if let Some(css) = &report.css_analytics {
        sec.field("css_analytics", &relative(css, prefix))?;
    }
    if let Some(sh) = &report.styling_health {
        sec.field("styling_health", &relative(sh, prefix))?;
    }
    Ok(())
}

struct CombinedWireMeta {
    before_sections: Option<Value>,
    after_skipped: Option<Value>,
}

fn build_combined_wire_meta<M: CloneMetadata>(
    input: &CombinedJsonOutputInput<'_, M>,
    has_duplication_report: bool,
) -> CombinedWireMeta {
    let mut meta = input.explain.then(|| crate::CombinedMeta {
        check: input.check.is_some().then(check_meta),
        duplication: (input.duplication.is_some() || has_duplication_report).then(duplication_meta),
        health: input.health.is_some().then(health_meta),
        telemetry: None,
    });
    if let Some(ta) = &input.type_aware {
        let cm = meta.get_or_insert(crate::CombinedMeta {
            check: None,
            duplication: None,
            health: None,
            telemetry: None,
        });
        cm.check.get_or_insert_with(Meta::default).type_aware = Some(ta.clone());
    }
    if let Some(ta) = &input.health_type_aware {
        meta.get_or_insert(crate::CombinedMeta {
            check: None,
            duplication: None,
            health: None,
            telemetry: None,
        })
        .health
        .get_or_insert_with(Meta::default)
        .type_aware = Some(ta.clone());
    }
    if let (Some(check), Some(check_meta)) = (
        input.check.as_ref(),
        meta.as_mut().and_then(|m| m.check.as_mut()),
    ) {
        retain_reported_rules(check_meta, [check.results]);
    }
    if let Some(meta) = meta {
        let mut val = serde_json::to_value(meta).unwrap_or_else(|_| json!({}));
        if let Some(id) = input.telemetry_analysis_run_id
            && let Value::Object(map) = &mut val
        {
            map.insert("telemetry".into(), json!({ "analysis_run_id": id }));
        }
        if let Value::Object(map) = &mut val {
            if let Some(check) = map.shift_remove("check") {
                map.insert("dead_code".into(), check);
            }
            match SharedReports::from_skipped(&input.skipped) {
                SharedReports::Both => {
                    if let Some(architecture) = map
                        .get_mut("dead_code")
                        .and_then(crate::wire::take_architecture_meta)
                    {
                        map.insert("architecture".into(), architecture);
                    }
                }
                SharedReports::DeadCode => {}
                SharedReports::Architecture => crate::wire::move_architecture_meta(map),
            }
        }
        return CombinedWireMeta {
            before_sections: Some(val),
            after_skipped: None,
        };
    }
    let after_skipped = input
        .telemetry_analysis_run_id
        .map(|id| json!({ "telemetry": { "analysis_run_id": id } }));
    CombinedWireMeta {
        before_sections: None,
        after_skipped,
    }
}

#[cfg(test)]
#[path = "wire_stream_parity_tests.rs"]
mod wire_stream_parity_tests;
