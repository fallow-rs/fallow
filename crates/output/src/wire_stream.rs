//! Direct streaming serializers for v4 wire JSON reports.
//!
//! Writes `dead-code`, `architecture`, `duplication`, and `combined` reports
//! directly to any `io::Write` without materializing intermediate
//! `serde_json::Value` DOM trees or cloning analysis results.

use std::collections::BTreeMap;
use std::io::{BufWriter, Write};

use fallow_types::envelope::{ElapsedMs, Meta, ToolVersion};
use fallow_types::finding_meta::result_finding_metas;
use fallow_types::output::FindingAction;
use fallow_types::results::AnalysisResults;
use fallow_types::rules::Rule;
use rustc_hash::FxHashMap;
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::check::{HarmonizedComments, check_envelope, compute_harmonized_comments};
use crate::combined_output::CombinedJsonOutputInput;
use crate::duplication_output::{CloneMetadata, DuplicationReportPayload};
use crate::exit_code::EXIT_OK;
use crate::json_output::{CheckJsonOutputInput, DuplicationJsonOutputInput};
use crate::json_paths::{RootPrefix, strip_root_prefix_str};
use crate::json_paths_stream::relative;
use crate::lean_pass::{TypeTally, remove_shared_text, shared_action_text, tally_action};
use crate::wire::REPORT_PROTOCOL_VERSION;
use crate::wire_row::{RowScratch, write_json_at_depth, write_wire_row};
use crate::{
    ARCHITECTURE_RESULT_KEYS, BaselineStaleness, CheckEnvelope, CheckOutputInput,
    ExceededThreshold, GateOutcomes, HealthReport, architecture_meta, check_meta, duplication_meta,
    health_meta, retain_reported_rules,
};
use fallow_types::output_health::{HealthFindingAction, HealthFindingActionType};

type Counts = BTreeMap<&'static str, usize>;

// ---------------------------------------------------------------------------
// Compact / pretty JSON object & array stream helpers
// ---------------------------------------------------------------------------

fn write_indent<W: Write>(writer: &mut W, depth: usize) -> Result<(), serde_json::Error> {
    const SPACES: &[u8] = b"                                ";
    let mut rem = depth * 2;
    while rem > 0 {
        let chunk = rem.min(SPACES.len());
        writer
            .write_all(&SPACES[..chunk])
            .map_err(serde_json::Error::io)?;
        rem -= chunk;
    }
    Ok(())
}

struct ObjWriter<'a, W> {
    writer: &'a mut W,
    depth: Option<usize>,
    first: bool,
}

impl<'a, W: Write> ObjWriter<'a, W> {
    fn open(writer: &'a mut W, depth: Option<usize>) -> Result<Self, serde_json::Error> {
        writer.write_all(b"{").map_err(serde_json::Error::io)?;
        Ok(Self {
            writer,
            depth,
            first: true,
        })
    }

    fn key(&mut self, name: &str) -> Result<(), serde_json::Error> {
        if let Some(d) = self.depth {
            self.writer
                .write_all(if self.first { b"\n" } else { b",\n" })
                .map_err(serde_json::Error::io)?;
            write_indent(self.writer, d + 1)?;
            serde_json::to_writer(&mut *self.writer, name)?;
            self.writer
                .write_all(b": ")
                .map_err(serde_json::Error::io)?;
        } else {
            if !self.first {
                self.writer.write_all(b",").map_err(serde_json::Error::io)?;
            }
            serde_json::to_writer(&mut *self.writer, name)?;
            self.writer.write_all(b":").map_err(serde_json::Error::io)?;
        }
        self.first = false;
        Ok(())
    }

    fn field<V: Serialize + ?Sized>(
        &mut self,
        name: &str,
        value: &V,
    ) -> Result<(), serde_json::Error> {
        self.key(name)?;
        write_json_at_depth(self.writer, value, self.depth.map(|d| d + 1))
    }

    fn child_depth(&self) -> Option<usize> {
        self.depth.map(|d| d + 1)
    }

    fn close(self) -> Result<(), serde_json::Error> {
        if let Some(d) = self.depth
            && !self.first
        {
            self.writer
                .write_all(b"\n")
                .map_err(serde_json::Error::io)?;
            write_indent(self.writer, d)?;
        }
        self.writer.write_all(b"}").map_err(serde_json::Error::io)
    }
}

struct ArrWriter<'a, W> {
    writer: &'a mut W,
    depth: Option<usize>,
    first: bool,
}

impl<'a, W: Write> ArrWriter<'a, W> {
    fn open(writer: &'a mut W, depth: Option<usize>) -> Result<Self, serde_json::Error> {
        writer.write_all(b"[").map_err(serde_json::Error::io)?;
        Ok(Self {
            writer,
            depth,
            first: true,
        })
    }

    fn before_item(&mut self) -> Result<Option<usize>, serde_json::Error> {
        if let Some(d) = self.depth {
            self.writer
                .write_all(if self.first { b"\n" } else { b",\n" })
                .map_err(serde_json::Error::io)?;
            write_indent(self.writer, d + 1)?;
        } else if !self.first {
            self.writer.write_all(b",").map_err(serde_json::Error::io)?;
        }
        self.first = false;
        Ok(self.depth.map(|d| d + 1))
    }

    fn close(self) -> Result<(), serde_json::Error> {
        if let Some(d) = self.depth
            && !self.first
        {
            self.writer
                .write_all(b"\n")
                .map_err(serde_json::Error::io)?;
            write_indent(self.writer, d)?;
        }
        self.writer.write_all(b"]").map_err(serde_json::Error::io)
    }
}

// ---------------------------------------------------------------------------
// Helpers shared across check / duplication / health / combined
// ---------------------------------------------------------------------------

fn exit_code_from_gates(gates: Option<&GateOutcomes>) -> u8 {
    let Some(gates) = gates else {
        return EXIT_OK;
    };
    crate::GateName::ALL
        .into_iter()
        .filter(|name| {
            gates
                .get(name)
                .is_some_and(|gate| gate.enforced && gate.status == crate::GateStatus::Fail)
        })
        .map(crate::GateName::failure_code)
        .max()
        .unwrap_or(EXIT_OK)
}

#[derive(Serialize)]
struct TypeAwareStatus<'a> {
    enabled: bool,
    version: Option<&'a str>,
}

fn type_aware_status(meta: Option<&fallow_types::envelope::TypeAwareMeta>) -> TypeAwareStatus<'_> {
    TypeAwareStatus {
        enabled: meta.is_some(),
        version: meta.and_then(|m| {
            m.backend_version
                .as_deref()
                .or(m.sidecar_version.as_deref())
        }),
    }
}

#[derive(Serialize)]
struct WireSummary<'a> {
    by_rule: &'a Counts,
    total_findings: usize,
}

fn add_count(counts: &mut Counts, rule: &'static str, n: usize) {
    if n > 0 {
        *counts.entry(rule).or_default() += n;
    }
}

fn merge_counts(totals: &mut Counts, section: &Counts) {
    for (&rule, &n) in section {
        add_count(totals, rule, n);
    }
}

/// Action override helper for dead-code rows (handles `config_fixable`,
/// harmonized suppress-line comments, and `--lean` shared action text).
struct CheckActionContext<'a> {
    prefix: &'a RootPrefix<'a>,
    comments: &'a FxHashMap<(&'static str, usize), String>,
    config_fixable: bool,
    lean: bool,
    shared: Map<String, Value>,
}

impl<'a> CheckActionContext<'a> {
    fn new(
        results: &AnalysisResults,
        prefix: &'a RootPrefix<'a>,
        comments: &'a FxHashMap<(&'static str, usize), String>,
        config_fixable: bool,
        lean: bool,
    ) -> Result<Self, serde_json::Error> {
        let mut ctx = Self {
            prefix,
            comments,
            config_fixable,
            lean,
            shared: Map::new(),
        };
        if lean {
            let mut tallies = Vec::new();
            for meta in result_finding_metas() {
                ctx.tally_family(results, meta.result_key, &mut tallies)?;
            }
            ctx.shared = shared_action_text(&tallies);
        }
        Ok(ctx)
    }

    fn override_for(
        &self,
        actions: &[FindingAction],
        family: &'static str,
        index: usize,
    ) -> Result<Option<Value>, serde_json::Error> {
        let fixable = self.config_fixable
            && family == "duplicate_exports"
            && matches!(actions.first(), Some(FindingAction::AddToConfig(_)));
        let comment = self.comments.get(&(family, index));
        if !self.lean && !fixable && comment.is_none() {
            return Ok(None);
        }
        let mut values = serde_json::to_value(relative(actions, self.prefix))?;
        if fixable {
            values[0]["auto_fixable"] = Value::Bool(true);
        }
        if let Value::Array(items) = &mut values {
            for (value, action) in items.iter_mut().zip(actions) {
                if let Some(comment) = comment
                    && matches!(action, FindingAction::SuppressLine(_))
                {
                    value["comment"] = serde_json::to_value(relative(comment, self.prefix))?;
                }
                if !self.shared.is_empty()
                    && let Value::Object(fields) = value
                {
                    remove_shared_text(fields, &self.shared);
                }
            }
        }
        Ok(Some(values))
    }

    fn tally_family(
        &self,
        results: &AnalysisResults,
        result_key: &'static str,
        tallies: &mut Vec<TypeTally>,
    ) -> Result<(), serde_json::Error> {
        macro_rules! tally_match {
            ($($field:ident),+ $(,)?) => {
                match result_key {
                    $(
                        stringify!($field) => {
                            for (index, row) in results.$field.iter().enumerate() {
                                if let Some(Value::Array(actions)) =
                                    self.override_for(&row.actions, result_key, index)?
                                {
                                    for action in actions.iter().filter_map(Value::as_object) {
                                        tally_action(tallies, action);
                                    }
                                }
                            }
                        }
                    )+
                    _ => {}
                }
            };
        }
        all_check_fields!(tally_match);
        Ok(())
    }
}

macro_rules! all_check_fields {
    ($mac:ident) => {
        $mac!(
            unused_files,
            unused_exports,
            unused_types,
            private_type_leaks,
            deprecated_exports_in_use,
            unused_dependencies,
            unused_dev_dependencies,
            unused_optional_dependencies,
            unused_enum_members,
            unused_class_members,
            unused_namespace_members,
            unused_protected_class_members,
            namespace_escapes,
            test_only_exports,
            low_signal_tests,
            unused_store_members,
            unresolved_imports,
            unlisted_dependencies,
            unlisted_binaries,
            duplicate_exports,
            duplicate_export_aliases,
            type_only_dependencies,
            test_only_dependencies,
            dev_dependencies_in_production,
            circular_dependencies,
            re_export_cycles,
            package_cycles,
            boundary_violations,
            boundary_coverage_violations,
            boundary_call_violations,
            policy_violations,
            stale_suppressions,
            unused_catalog_entries,
            empty_catalog_groups,
            unresolved_catalog_references,
            unused_dependency_overrides,
            misconfigured_dependency_overrides,
            invalid_client_exports,
            mixed_client_server_barrels,
            misplaced_directives,
            unprovided_injects,
            unrendered_components,
            route_collisions,
            dynamic_segment_name_conflicts,
            unused_component_props,
            absent_component_props,
            constant_parameters,
            unused_component_emits,
            unused_component_inputs,
            unused_component_outputs,
            unused_svelte_events,
            unused_effect_layers,
            unused_tagged_errors,
            unproduced_catch_tags,
            unused_server_actions,
            unused_load_data_keys,
            prop_drilling_chains,
            thin_wrappers,
            duplicate_prop_shapes,
        )
    };
}
use all_check_fields;

#[derive(Clone, Copy, PartialEq, Eq)]
enum CheckSlice {
    All,
    DeadCodeOnly,
    ArchitectureOnly,
}

impl CheckSlice {
    fn includes_key(self, key: &str) -> bool {
        match self {
            Self::All => true,
            Self::DeadCodeOnly => !ARCHITECTURE_RESULT_KEYS.contains(&key),
            Self::ArchitectureOnly => ARCHITECTURE_RESULT_KEYS.contains(&key),
        }
    }
}

fn count_check_rules(results: &AnalysisResults, slice: CheckSlice) -> Counts {
    let mut counts = Counts::new();
    for meta in result_finding_metas() {
        if !slice.includes_key(meta.result_key) {
            continue;
        }
        if meta.result_key == "stale_suppressions" {
            let mut missing = 0;
            let mut stale = 0;
            for row in &results.stale_suppressions {
                if row.missing_reason {
                    missing += 1;
                } else {
                    stale += 1;
                }
            }
            add_count(&mut counts, "missing-suppression-reason", missing);
            add_count(&mut counts, meta.code, stale);
            continue;
        }
        let len = check_field_len(results, meta.result_key);
        add_count(&mut counts, meta.code, len);
    }
    counts
}

fn check_field_len(results: &AnalysisResults, result_key: &str) -> usize {
    macro_rules! len_match {
        ($($field:ident),+ $(,)?) => {
            match result_key {
                $(stringify!($field) => results.$field.len(),)+
                _ => 0,
            }
        };
    }
    all_check_fields!(len_match)
}

fn write_check_findings<W: Write>(
    arr: &mut ArrWriter<'_, W>,
    scratch: &mut RowScratch,
    kind: &str,
    results: &AnalysisResults,
    slice: CheckSlice,
    actions_ctx: &CheckActionContext<'_>,
) -> Result<(), serde_json::Error> {
    for meta in result_finding_metas() {
        let key = meta.result_key;
        if !slice.includes_key(key) {
            continue;
        }
        macro_rules! emit_match {
            ($($field:ident),+ $(,)?) => {
                match key {
                    $(
                        stringify!($field) => {
                            for (index, row) in results.$field.iter().enumerate() {
                                let item_depth = arr.before_item()?;
                                let override_val =
                                    actions_ctx.override_for(&row.actions, key, index)?;
                                write_wire_row(
                                    arr.writer,
                                    scratch,
                                    kind,
                                    key,
                                    meta.code,
                                    row,
                                    actions_ctx.prefix,
                                    override_val.as_ref(),
                                    item_depth,
                                )?;
                            }
                        }
                    )+
                    _ => {}
                }
            };
        }
        all_check_fields!(emit_match);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 1. Standalone dead-code / architecture streaming writer
// ---------------------------------------------------------------------------

/// Stream a complete v4 `dead-code` or `architecture` JSON report directly to
/// `writer` without building an intermediate `serde_json::Value` DOM.
///
/// # Errors
///
/// Returns a `serde_json::Error` if serialization or writing to `writer` fails.
pub fn write_check_wire_json<W: Write>(
    writer: W,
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
    input.extras.apply_to(&mut output);
    if let Some(telemetry) = output
        .meta
        .as_mut()
        .and_then(|meta| meta.telemetry.as_mut())
        && let Some(id) = run_id.take()
    {
        telemetry.analysis_run_id = Some(id.to_owned());
    }

    let harmonized = compute_harmonized_comments(Some(output.results), None);
    let actions_ctx = CheckActionContext::new(
        output.results,
        &prefix,
        &harmonized.dead_code,
        input.config_fixable,
        lean,
    )?;

    let counts = count_check_rules(output.results, CheckSlice::All);
    let total_projected: usize = counts.values().sum();
    let exit_code = exit_code_from_gates(output.gate_outcomes.as_ref());
    let type_aware = type_aware_status(output.meta.as_ref().and_then(|m| m.type_aware.as_ref()));
    let abstain = output.results.unused_load_data_keys_global_abstain;

    // Build summary map matching wire::write_counts + lean zero-filtering.
    let mut summary = serde_json::to_value(&output.summary)?;
    if let Value::Object(map) = &mut summary {
        if lean {
            map.retain(|_, count| count.as_u64() != Some(0));
        }
        map.insert("by_rule".into(), serde_json::to_value(&counts)?);
        map.insert("total_findings".into(), json!(total_projected));
    }

    let root_depth = pretty.then_some(0);
    let mut buffered = BufWriter::with_capacity(64 * 1024, writer);
    let mut obj = ObjWriter::open(&mut buffered, root_depth)?;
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
    obj.field("summary", &summary)?;

    if let Some(shared) = &output.results.shared_state {
        let mut inventory = serde_json::to_value(shared)?;
        crate::shared_state::normalize_paths(&mut inventory, &root_str);
        obj.field("shared_state", &inventory)?;
    }
    write_check_envelope_tail(
        &mut obj,
        &output,
        &actions_ctx,
        run_id,
        abstain,
        exit_code,
        lean,
        &prefix,
    )?;

    obj.key("findings")?;
    let mut scratch = RowScratch::new();
    let findings_depth = obj.child_depth();
    let mut arr = ArrWriter::open(obj.writer, findings_depth)?;
    write_check_findings(
        &mut arr,
        &mut scratch,
        kind,
        output.results,
        CheckSlice::All,
        &actions_ctx,
    )?;
    arr.close()?;

    obj.field("type_aware", &type_aware)?;
    obj.close()?;
    buffered.flush().map_err(serde_json::Error::io)
}

#[expect(
    clippy::too_many_arguments,
    reason = "sequential envelope tail helper preserves exact JSON key order"
)]
fn write_check_envelope_tail<W: Write>(
    obj: &mut ObjWriter<'_, W>,
    output: &crate::CheckOutput<&AnalysisResults>,
    actions_ctx: &CheckActionContext<'_>,
    run_id: Option<&str>,
    abstain: bool,
    exit_code: u8,
    lean: bool,
    prefix: &RootPrefix<'_>,
) -> Result<(), serde_json::Error> {
    if abstain {
        // `wire::move_abstention` removes `unused_load_data_keys_global_abstain`
        // via `Map::remove` (`IndexMap::swap_remove`), moving `exit_code` (the
        // last key at that moment) into this slot.
        obj.field("exit_code", &exit_code)?;
    }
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
        !meta_before_diags && (run_id.is_some() || !actions_ctx.shared.is_empty());
    let meta_after_exit = !meta_before_diags && !meta_after_next_steps && abstain;

    if meta_before_diags {
        write_check_meta_field(
            obj,
            output.meta.as_ref(),
            run_id,
            &actions_ctx.shared,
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
    if !output.next_steps.is_empty() {
        obj.field("next_steps", &relative(&output.next_steps, prefix))?;
    }
    if meta_after_next_steps {
        write_check_meta_field(obj, None, run_id, &actions_ctx.shared, abstain, prefix)?;
    }
    if !abstain {
        obj.field("exit_code", &exit_code)?;
    }
    if meta_after_exit {
        obj.field(
            "_meta",
            &json!({ "unused_load_data_keys_global_abstain": true }),
        )?;
    }
    Ok(())
}

fn write_check_meta_field<W: Write>(
    obj: &mut ObjWriter<'_, W>,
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
// 2. Duplication section / standalone streaming helpers
// ---------------------------------------------------------------------------

fn count_duplication_rules<M: CloneMetadata>(payload: &DuplicationReportPayload<M>) -> Counts {
    let mut counts = Counts::new();
    add_count(&mut counts, "code-duplication", payload.clone_groups.len());
    add_count(
        &mut counts,
        "invalid-suppression-marker",
        payload.range_marker_problems.len(),
    );
    let mut missing = 0;
    let mut stale = 0;
    for row in &payload.stale_suppressions {
        if row.missing_reason {
            missing += 1;
        } else {
            stale += 1;
        }
    }
    add_count(&mut counts, "missing-suppression-reason", missing);
    add_count(&mut counts, "stale-suppression", stale);
    counts
}

fn write_duplication_findings<M: CloneMetadata, W: Write>(
    arr: &mut ArrWriter<'_, W>,
    scratch: &mut RowScratch,
    payload: &DuplicationReportPayload<M>,
    prefix: &RootPrefix<'_>,
) -> Result<(), serde_json::Error> {
    for group in &payload.clone_groups {
        let d = arr.before_item()?;
        write_wire_row(
            arr.writer,
            scratch,
            "duplication",
            "clone_groups",
            "code-duplication",
            group,
            prefix,
            None,
            d,
        )?;
    }
    for problem in &payload.range_marker_problems {
        let d = arr.before_item()?;
        write_wire_row(
            arr.writer,
            scratch,
            "duplication",
            "range_marker_problems",
            "invalid-suppression-marker",
            problem,
            prefix,
            None,
            d,
        )?;
    }
    for stale in &payload.stale_suppressions {
        let d = arr.before_item()?;
        write_wire_row(
            arr.writer,
            scratch,
            "duplication",
            "stale_suppressions",
            "stale-suppression",
            stale,
            prefix,
            None,
            d,
        )?;
    }
    Ok(())
}

/// Stream a standalone v4 `duplication` JSON report directly to `writer`.
///
/// # Errors
///
/// Returns a `serde_json::Error` if serialization or writing to `writer` fails.
#[expect(
    clippy::too_many_lines,
    reason = "sequential envelope field emission preserves exact JSON key order"
)]
pub fn write_duplication_wire_json<M: CloneMetadata, W: Write>(
    writer: W,
    input: DuplicationJsonOutputInput<'_>,
    mut payload: DuplicationReportPayload<M>,
    pretty: bool,
) -> Result<(), serde_json::Error> {
    if !input.include_fragments {
        payload.strip_fragments();
    }
    let root_str = format!("{}/", input.root.display());
    let prefix = RootPrefix::new(&root_str);
    let counts = count_duplication_rules(&payload);
    let total_projected: usize = counts.values().sum();
    let exit_code = exit_code_from_gates(input.gate_outcomes.as_ref());

    let mut meta = input.meta;
    let mut run_id = input.telemetry_analysis_run_id;
    if let Some(telemetry) = meta.as_mut().and_then(|m| m.telemetry.as_mut())
        && let Some(id) = run_id.take()
    {
        telemetry.analysis_run_id = Some(id.to_owned());
    }
    let type_aware = type_aware_status(meta.as_ref().and_then(|m| m.type_aware.as_ref()));

    let root_depth = pretty.then_some(0);
    let mut buffered = BufWriter::with_capacity(64 * 1024, writer);
    let mut obj = ObjWriter::open(&mut buffered, root_depth)?;
    obj.field("kind", "duplication")?;
    obj.field("protocol_version", &REPORT_PROTOCOL_VERSION)?;
    obj.field("schema_version", &1_u32)?;
    obj.field(
        "version",
        &relative(&ToolVersion(env!("CARGO_PKG_VERSION").to_owned()), &prefix),
    )?;
    obj.field(
        "elapsed_ms",
        &ElapsedMs(u64::try_from(input.elapsed.as_millis()).unwrap_or(u64::MAX)),
    )?;
    obj.field(
        "near_clone_groups",
        &relative(&payload.near_clone_groups, &prefix),
    )?;
    obj.field(
        "clone_families",
        &relative(&payload.clone_families, &prefix),
    )?;
    if !payload.mirrored_directories.is_empty() {
        obj.field(
            "mirrored_directories",
            &relative(&payload.mirrored_directories, &prefix),
        )?;
    }
    obj.field("stats", &relative(&payload.stats, &prefix))?;
    if !payload.clone_regions.is_empty() {
        obj.field("clone_regions", &relative(&payload.clone_regions, &prefix))?;
    }
    obj.field("clone_groups_shown", &input.report.clone_groups_shown())?;
    obj.field("clone_groups_omitted", &input.report.clone_groups_omitted())?;
    obj.field("clone_families_shown", &input.report.clone_families_shown())?;
    obj.field(
        "clone_families_omitted",
        &input.report.clone_families_omitted(),
    )?;
    if let Some(staleness) = &input.baseline_staleness {
        obj.field("baseline_staleness", &relative(staleness, &prefix))?;
    }
    if let Some(gates) = &input.gate_outcomes {
        obj.field("gate_outcomes", &relative(gates, &prefix))?;
    }
    if let Some(requests) = &input.request_outcomes {
        obj.field("request_outcomes", requests)?;
    }
    if !input.package_baselines.is_empty() {
        obj.field(
            "package_baselines",
            &relative(&input.package_baselines, &prefix),
        )?;
    }
    if meta.is_some() {
        write_check_meta_field(&mut obj, meta.as_ref(), run_id, &Map::new(), false, &prefix)?;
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
    if meta.is_none() && run_id.is_some() {
        write_check_meta_field(&mut obj, None, run_id, &Map::new(), false, &prefix)?;
    }
    obj.field("exit_code", &exit_code)?;
    obj.key("findings")?;
    let mut scratch = RowScratch::new();
    let findings_depth = obj.child_depth();
    let mut arr = ArrWriter::open(obj.writer, findings_depth)?;
    write_duplication_findings(&mut arr, &mut scratch, &payload, &prefix)?;
    arr.close()?;
    obj.field(
        "summary",
        &WireSummary {
            by_rule: &counts,
            total_findings: total_projected,
        },
    )?;
    obj.field("type_aware", &type_aware)?;
    obj.close()?;
    buffered.flush().map_err(serde_json::Error::io)
}

// ---------------------------------------------------------------------------
// 3. Health section streaming helpers (used by combined)
// ---------------------------------------------------------------------------

fn health_exceeded_rule(exceeded: ExceededThreshold) -> &'static str {
    match exceeded {
        ExceededThreshold::Cyclomatic | ExceededThreshold::Both => "high-cyclomatic-complexity",
        ExceededThreshold::Cognitive => "high-cognitive-complexity",
        ExceededThreshold::Crap
        | ExceededThreshold::CyclomaticCrap
        | ExceededThreshold::CognitiveCrap
        | ExceededThreshold::All => "high-crap-score",
        ExceededThreshold::FileLines => "long-file",
    }
}

fn count_health_rules(report: &HealthReport) -> Counts {
    let mut counts = Counts::new();
    for finding in &report.findings {
        add_count(
            &mut counts,
            health_exceeded_rule(finding.violation.exceeded),
            1,
        );
    }
    add_count(
        &mut counts,
        "invalid-threshold-override",
        report.threshold_findings.len(),
    );
    for finding in &report.styling_findings {
        let code = finding.code.as_str();
        let rule = if code.starts_with("css-")
            && let Some(r) = Rule::from_code(code)
        {
            r.descriptor().code
        } else {
            "styling"
        };
        add_count(&mut counts, rule, 1);
    }
    add_count(
        &mut counts,
        "prop-drilling",
        report.prop_drilling_chains.len(),
    );
    if let Some(gaps) = &report.coverage_gaps {
        add_count(&mut counts, "untested-file", gaps.files.len());
        add_count(&mut counts, "untested-export", gaps.exports.len());
    }
    counts
}

fn health_actions_override(
    actions: &[HealthFindingAction],
    comment: Option<&String>,
    prefix: &RootPrefix<'_>,
) -> Result<Option<Value>, serde_json::Error> {
    let Some(comment) = comment else {
        return Ok(None);
    };
    let mut values = serde_json::to_value(relative(actions, prefix))?;
    if let Value::Array(items) = &mut values {
        for (value, action) in items.iter_mut().zip(actions) {
            if matches!(action.kind, HealthFindingActionType::SuppressLine) {
                value["comment"] = serde_json::to_value(relative(comment, prefix))?;
            }
        }
    }
    Ok(Some(values))
}

fn finding_actions_override(
    actions: &[FindingAction],
    comment: Option<&String>,
    prefix: &RootPrefix<'_>,
) -> Result<Option<Value>, serde_json::Error> {
    let Some(comment) = comment else {
        return Ok(None);
    };
    let mut values = serde_json::to_value(relative(actions, prefix))?;
    if let Value::Array(items) = &mut values {
        for (value, action) in items.iter_mut().zip(actions) {
            if matches!(action, FindingAction::SuppressLine(_)) {
                value["comment"] = serde_json::to_value(relative(comment, prefix))?;
            }
        }
    }
    Ok(Some(values))
}

struct HealthSectionCtx<'a> {
    report: &'a HealthReport,
    harmonized: &'a HarmonizedComments,
    prefix: &'a RootPrefix<'a>,
    counts: &'a Counts,
    section_depth: Option<usize>,
}

fn write_health_section<W: Write>(
    writer: &mut W,
    scratch: &mut RowScratch,
    ctx: &HealthSectionCtx<'_>,
) -> Result<(), serde_json::Error> {
    let report = ctx.report;
    let prefix = ctx.prefix;
    let total_projected: usize = ctx.counts.values().sum();
    let mut summary = serde_json::to_value(relative(&report.summary, prefix))?;
    if let Value::Object(map) = &mut summary {
        // baseline_staleness is hoisted to root by wire::project_sections.
        map.remove("baseline_staleness");
        map.insert("by_rule".into(), serde_json::to_value(ctx.counts)?);
        map.insert("total_findings".into(), json!(total_projected));
    }

    let mut sec = ObjWriter::open(writer, ctx.section_depth)?;
    sec.field("schema_version", &1_u32)?;
    sec.field("summary", &summary)?;
    write_health_metadata_fields(&mut sec, report, prefix)?;

    sec.key("findings")?;
    let findings_depth = sec.child_depth();
    let mut arr = ArrWriter::open(sec.writer, findings_depth)?;
    write_health_findings(&mut arr, scratch, report, ctx.harmonized, prefix)?;
    arr.close()?;
    sec.close()
}

fn write_health_metadata_fields<W: Write>(
    sec: &mut ObjWriter<'_, W>,
    report: &HealthReport,
    prefix: &RootPrefix<'_>,
) -> Result<(), serde_json::Error> {
    write_health_score_and_gap_fields(sec, report, prefix)?;
    write_health_runtime_and_style_fields(sec, report, prefix)
}

fn write_health_score_and_gap_fields<W: Write>(
    sec: &mut ObjWriter<'_, W>,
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

fn write_health_runtime_and_style_fields<W: Write>(
    sec: &mut ObjWriter<'_, W>,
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

fn write_health_findings<W: Write>(
    arr: &mut ArrWriter<'_, W>,
    scratch: &mut RowScratch,
    report: &HealthReport,
    harmonized: &HarmonizedComments,
    prefix: &RootPrefix<'_>,
) -> Result<(), serde_json::Error> {
    for (index, finding) in report.findings.iter().enumerate() {
        let d = arr.before_item()?;
        let ov = health_actions_override(
            &finding.actions,
            harmonized.health_findings.get(&index),
            prefix,
        )?;
        write_wire_row(
            arr.writer,
            scratch,
            "health",
            "findings",
            "complexity",
            finding,
            prefix,
            ov.as_ref(),
            d,
        )?;
    }
    for finding in &report.threshold_findings {
        let d = arr.before_item()?;
        write_wire_row(
            arr.writer,
            scratch,
            "health",
            "threshold_findings",
            "invalid-threshold-override",
            finding,
            prefix,
            None,
            d,
        )?;
    }
    for finding in &report.styling_findings {
        let d = arr.before_item()?;
        write_wire_row(
            arr.writer,
            scratch,
            "health",
            "styling_findings",
            "styling",
            finding,
            prefix,
            None,
            d,
        )?;
    }
    for (index, finding) in report.prop_drilling_chains.iter().enumerate() {
        let d = arr.before_item()?;
        let ov = finding_actions_override(
            &finding.actions,
            harmonized.health_prop_drilling.get(&index),
            prefix,
        )?;
        write_wire_row(
            arr.writer,
            scratch,
            "health",
            "prop_drilling_chains",
            "prop-drilling",
            finding,
            prefix,
            ov.as_ref(),
            d,
        )?;
    }
    if let Some(gaps) = &report.coverage_gaps {
        for file in &gaps.files {
            let d = arr.before_item()?;
            write_wire_row(
                arr.writer,
                scratch,
                "health",
                "files",
                "untested-file",
                file,
                prefix,
                None,
                d,
            )?;
        }
        for export in &gaps.exports {
            let d = arr.before_item()?;
            write_wire_row(
                arr.writer,
                scratch,
                "health",
                "exports",
                "untested-export",
                export,
                prefix,
                None,
                d,
            )?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 4. Combined (bare `fallow`) streaming writer
// ---------------------------------------------------------------------------

/// Stream a complete v4 `combined` (bare `fallow`) JSON report directly to
/// `writer` without cloning `AnalysisResults` / `HealthReport` or building
/// intermediate `serde_json::Value` DOM trees.
///
/// # Errors
///
/// Returns a `serde_json::Error` if serialization or writing to `writer` fails.
#[expect(
    clippy::too_many_lines,
    reason = "sequential combined envelope emission preserves exact JSON key order"
)]
pub fn write_combined_wire_json<M: CloneMetadata, W: Write>(
    writer: W,
    input: CombinedJsonOutputInput<'_, M>,
    duplication_baseline_staleness: Option<&BaselineStaleness>,
    pretty: bool,
) -> Result<(), serde_json::Error> {
    let root_str = format!("{}/", input.root.display());
    let root_prefix = RootPrefix::new(&root_str);

    // Compute harmonized suppress-line comments on borrowed slices (no clone!).
    let harmonized =
        compute_harmonized_comments(input.check.as_ref().map(|c| c.results), input.health);

    // Precompute rule counts for each section and combined totals.
    let mut totals = Counts::new();
    let dead_code_counts = input.check.as_ref().map(|c| {
        let counts = count_check_rules(c.results, CheckSlice::DeadCodeOnly);
        merge_counts(&mut totals, &counts);
        counts
    });
    let arch_counts = input.check.as_ref().map(|c| {
        let counts = count_check_rules(c.results, CheckSlice::ArchitectureOnly);
        merge_counts(&mut totals, &counts);
        counts
    });
    let dup_counts = input.duplication.map(|d| {
        let counts = count_duplication_rules(d);
        merge_counts(&mut totals, &counts);
        counts
    });
    let health_counts = input.health.map(|h| {
        let counts = count_health_rules(h);
        merge_counts(&mut totals, &counts);
        counts
    });

    // Build combined `_meta` (small metadata struct, never holds findings).
    let combined_meta = build_combined_wire_meta(&input);
    let semantic_meta = input
        .type_aware
        .as_ref()
        .or(input.health_type_aware.as_ref());
    let type_aware = type_aware_status(semantic_meta);
    let exit_code = exit_code_from_gates(input.gate_outcomes.as_ref());

    let root_depth = pretty.then_some(0);
    let mut buffered = BufWriter::with_capacity(64 * 1024, writer);
    let mut obj = ObjWriter::open(&mut buffered, root_depth)?;
    let mut scratch = RowScratch::new();

    obj.field("kind", "combined")?;
    obj.field("protocol_version", &REPORT_PROTOCOL_VERSION)?;
    obj.field("schema_version", &1_u32)?;
    obj.field("version", env!("CARGO_PKG_VERSION"))?;
    obj.field(
        "elapsed_ms",
        &ElapsedMs(u64::try_from(input.elapsed.as_millis()).unwrap_or(u64::MAX)),
    )?;
    if let Some(gates) = &input.gate_outcomes {
        obj.field("gate_outcomes", gates)?;
    }
    if let Some(requests) = &input.request_outcomes {
        obj.field("request_outcomes", requests)?;
    }
    if !input.package_baselines.is_empty() {
        obj.field("package_baselines", &input.package_baselines)?;
    }
    if let Some(meta) = &combined_meta.before_sections {
        obj.field("_meta", meta)?;
    }

    // Duplication section (stays in its CombinedOutput position before health).
    if let (Some(payload), Some(counts)) = (input.duplication, dup_counts.as_ref()) {
        obj.key("duplication")?;
        let sec_depth = obj.child_depth();
        write_combined_duplication_section(
            obj.writer,
            &mut scratch,
            payload,
            &root_prefix,
            counts,
            sec_depth,
        )?;
    }

    // Health section (stays in its CombinedOutput position before workspace_diagnostics).
    if let (Some(report), Some(counts)) = (input.health, health_counts.as_ref()) {
        obj.key("health")?;
        let sec_depth = obj.child_depth();
        write_health_section(
            obj.writer,
            &mut scratch,
            &HealthSectionCtx {
                report,
                harmonized: &harmonized,
                prefix: &root_prefix,
                counts,
                section_depth: sec_depth,
            },
        )?;
    }

    if !input.workspace_diagnostics.is_empty() {
        obj.field(
            "workspace_diagnostics",
            &relative(&input.workspace_diagnostics, &root_prefix),
        )?;
    }
    if !input.next_steps.is_empty() {
        obj.field("next_steps", &input.next_steps)?;
    }
    if !input.skipped.is_empty() {
        obj.field("skipped", &input.skipped)?;
    }
    if let Some(meta) = &combined_meta.after_skipped {
        obj.field("_meta", meta)?;
    }

    obj.field("exit_code", &exit_code)?;

    // `dead_code` (renamed from `check` by wire::project_sections -> moves after exit_code).
    let mut check_baseline_staleness = None;
    if let (Some(check), Some(dc_counts), Some(ar_counts)) =
        (input.check, dead_code_counts.as_ref(), arch_counts.as_ref())
    {
        check_baseline_staleness = check.extras.baseline_staleness;
        write_combined_check_and_arch_sections(
            &mut obj,
            &mut scratch,
            check,
            dc_counts,
            ar_counts,
            &harmonized,
        )?;
    }

    write_combined_baseline_staleness(
        &mut obj,
        check_baseline_staleness,
        duplication_baseline_staleness.copied(),
        input
            .health
            .and_then(|h| h.summary.baseline_staleness.as_ref()),
        &root_prefix,
    )?;

    let grand_total: usize = totals.values().sum();
    obj.field(
        "summary",
        &WireSummary {
            by_rule: &totals,
            total_findings: grand_total,
        },
    )?;
    obj.field("type_aware", &type_aware)?;
    obj.close()?;
    buffered.flush().map_err(serde_json::Error::io)
}

fn write_combined_baseline_staleness<W: Write>(
    obj: &mut ObjWriter<'_, W>,
    check_staleness: Option<BaselineStaleness>,
    duplication_staleness: Option<BaselineStaleness>,
    health_staleness: Option<&BaselineStaleness>,
    root_prefix: &RootPrefix<'_>,
) -> Result<(), serde_json::Error> {
    if check_staleness.is_none() && duplication_staleness.is_none() && health_staleness.is_none() {
        return Ok(());
    }
    let mut hoisted = Map::new();
    if let Some(s) = check_staleness {
        hoisted.insert(
            "dead_code".into(),
            serde_json::to_value(relative(&s, root_prefix))?,
        );
    }
    if let Some(s) = duplication_staleness {
        hoisted.insert("duplication".into(), serde_json::to_value(s)?);
    }
    if let Some(s) = health_staleness {
        hoisted.insert(
            "health".into(),
            serde_json::to_value(relative(s, root_prefix))?,
        );
    }
    obj.field("baseline_staleness", &Value::Object(hoisted))
}

fn write_combined_check_and_arch_sections<W: Write>(
    obj: &mut ObjWriter<'_, W>,
    scratch: &mut RowScratch,
    check: crate::combined_output::CombinedCheckJsonSection<'_>,
    dc_counts: &Counts,
    ar_counts: &Counts,
    harmonized: &HarmonizedComments,
) -> Result<(), serde_json::Error> {
    let check_root_str = format!("{}/", check.root.display());
    let check_prefix = RootPrefix::new(&check_root_str);
    let actions_ctx = CheckActionContext::new(
        check.results,
        &check_prefix,
        &harmonized.dead_code,
        check.config_fixable,
        false,
    )?;

    let mut output = check_envelope(CheckOutputInput {
        schema_version: crate::CHECK_SCHEMA_VERSION,
        version: env!("CARGO_PKG_VERSION").to_owned(),
        results: check.results,
        elapsed: check.elapsed,
        config_fixable: check.config_fixable,
        meta: None,
        workspace_diagnostics: Vec::new(),
        next_steps: Vec::new(),
    });
    check.extras.apply_to(&mut output);

    let arch_total: usize = ar_counts.values().sum();
    let dc_total: usize = dc_counts.values().sum();
    let mut dc_summary = serde_json::to_value(&output.summary)?;
    let mut arch_summary = Map::new();
    if let Value::Object(map) = &mut dc_summary {
        for &key in ARCHITECTURE_RESULT_KEYS {
            if let Some(count) = map.shift_remove(key) {
                arch_summary.insert(key.into(), count);
            }
        }
        map.insert("total_findings".into(), json!(dc_total));
        map.insert("by_rule".into(), serde_json::to_value(dc_counts)?);
    }
    arch_summary.insert("total_findings".into(), json!(arch_total));
    arch_summary.insert("by_rule".into(), serde_json::to_value(ar_counts)?);

    // Emit `dead_code` section.
    obj.key("dead_code")?;
    let sec_depth = obj.child_depth();
    let mut sec = ObjWriter::open(obj.writer, sec_depth)?;
    sec.field("schema_version", &1_u32)?;
    sec.field("version", &relative(&output.version, &check_prefix))?;
    sec.field("elapsed_ms", &output.elapsed_ms)?;
    sec.field(
        "total_findings",
        &output.total_findings.saturating_sub(arch_total),
    )?;
    if let Some(entries) = &output.entry_points {
        sec.field("entry_points", entries)?;
    }
    sec.field("summary", &dc_summary)?;
    write_combined_check_optional_fields(&mut sec, &output, &check_root_str, &check_prefix)?;
    sec.key("findings")?;
    let f_depth = sec.child_depth();
    let mut arr = ArrWriter::open(sec.writer, f_depth)?;
    write_check_findings(
        &mut arr,
        scratch,
        "dead-code",
        output.results,
        CheckSlice::DeadCodeOnly,
        &actions_ctx,
    )?;
    arr.close()?;
    sec.close()?;

    // Emit `architecture` section.
    obj.key("architecture")?;
    let arch_depth = obj.child_depth();
    let mut arch_sec = ObjWriter::open(obj.writer, arch_depth)?;
    arch_sec.field("schema_version", &1_u32)?;
    arch_sec.field("total_findings", &arch_total)?;
    arch_sec.field("summary", &Value::Object(arch_summary))?;
    arch_sec.key("findings")?;
    let af_depth = arch_sec.child_depth();
    let mut arr = ArrWriter::open(arch_sec.writer, af_depth)?;
    write_check_findings(
        &mut arr,
        scratch,
        "architecture",
        output.results,
        CheckSlice::ArchitectureOnly,
        &actions_ctx,
    )?;
    arr.close()?;
    arch_sec.close()
}

fn write_combined_check_optional_fields<W: Write>(
    sec: &mut ObjWriter<'_, W>,
    output: &crate::CheckOutput<&AnalysisResults>,
    check_root_str: &str,
    check_prefix: &RootPrefix<'_>,
) -> Result<(), serde_json::Error> {
    if let Some(shared) = &output.results.shared_state {
        let mut inventory = serde_json::to_value(shared)?;
        crate::shared_state::normalize_paths(&mut inventory, check_root_str);
        sec.field("shared_state", &inventory)?;
    }
    if let Some(hidden) = output.results.misplaced_dependencies_hidden {
        sec.field("misplaced_dependencies_hidden", &hidden)?;
    }
    if output.results.cascade_hidden != 0 {
        sec.field("cascade_hidden", &output.results.cascade_hidden)?;
    }
    macro_rules! opt_dc {
        ($($field:ident),+) => {
            $(if let Some(value) = &output.$field {
                sec.field(stringify!($field), &relative(value, check_prefix))?;
            })+
        };
    }
    opt_dc!(
        baseline_deltas,
        baseline,
        finding_id_query,
        regression,
        gate_outcomes
    );
    if let Some(requests) = &output.request_outcomes {
        sec.field("request_outcomes", requests)?;
    }
    if !output.package_baselines.is_empty() {
        sec.field(
            "package_baselines",
            &relative(&output.package_baselines, check_prefix),
        )?;
    }
    if output.results.unused_load_data_keys_global_abstain {
        sec.field(
            "_meta",
            &json!({ "unused_load_data_keys_global_abstain": true }),
        )?;
    }
    Ok(())
}

fn write_combined_duplication_section<M: CloneMetadata, W: Write>(
    writer: &mut W,
    scratch: &mut RowScratch,
    payload: &DuplicationReportPayload<M>,
    prefix: &RootPrefix<'_>,
    counts: &Counts,
    section_depth: Option<usize>,
) -> Result<(), serde_json::Error> {
    let total_projected: usize = counts.values().sum();
    let mut sec = ObjWriter::open(writer, section_depth)?;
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
    if !payload.clone_regions.is_empty() {
        sec.field("clone_regions", &relative(&payload.clone_regions, prefix))?;
    }
    sec.key("findings")?;
    let f_depth = sec.child_depth();
    let mut arr = ArrWriter::open(sec.writer, f_depth)?;
    write_duplication_findings(&mut arr, scratch, payload, prefix)?;
    arr.close()?;
    sec.field(
        "summary",
        &WireSummary {
            by_rule: counts,
            total_findings: total_projected,
        },
    )?;
    sec.close()
}

struct CombinedWireMeta {
    before_sections: Option<Value>,
    after_skipped: Option<Value>,
}

fn build_combined_wire_meta<M: CloneMetadata>(
    input: &CombinedJsonOutputInput<'_, M>,
) -> CombinedWireMeta {
    let mut meta = input.explain.then(|| crate::CombinedMeta {
        check: input.check.is_some().then(check_meta),
        duplication: input.duplication.is_some().then(duplication_meta),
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
            if let Some(rules) = map
                .get_mut("dead_code")
                .and_then(|m| m.get_mut("rules"))
                .and_then(Value::as_object_mut)
            {
                let mut arch = architecture_meta();
                arch.rules.retain(|rule, _| rules.remove(rule).is_some());
                map.insert(
                    "architecture".into(),
                    serde_json::to_value(arch).unwrap_or_else(|_| json!({})),
                );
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
