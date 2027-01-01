//! Borrowed JSON projection for the flat check envelope.

use std::collections::BTreeMap;
use std::path::Path;

use fallow_types::output::FindingAction;
use fallow_types::results::AnalysisResults;
use rustc_hash::FxHashMap;
use serde::Serialize;
use serde::ser::{Error as _, SerializeMap, Serializer};
use serde_json::{Map, Value};

use super::{
    CheckEnvelope, CheckOutput, CheckOutputInput, check_envelope,
    collect_dead_code_suppress_line_anchors, retain_multi_kind_anchors, suppress_anchor,
};
use crate::json_paths::RootPrefix;
use crate::json_paths_stream::{relative, serialize_finding};
use crate::lean_pass::{remove_shared_text, shared_action_text, tally_action};

impl<'a> CheckOutputInput<&'a AnalysisResults> {
    /// Borrow the findings for JSON and add the sections that the caller computes.
    /// Omit the command for a payload inside another report.
    pub fn json(
        self,
        command: Option<CheckEnvelope>,
        run_id: Option<&'a str>,
        root: &'a Path,
        lean: bool,
        add_sections: impl FnOnce(&mut CheckOutput<&'a AnalysisResults>),
    ) -> impl Serialize + 'a {
        let config_fixable = self.config_fixable;
        let mut output = check_envelope(self);
        add_sections(&mut output);
        if let Some(command) = command {
            output.add_analysis_coverage(command);
        }
        let mut run_id = run_id;
        if let Some(telemetry) = output
            .meta
            .as_mut()
            .and_then(|meta| meta.telemetry.as_mut())
            && let Some(id) = run_id.take()
        {
            telemetry.analysis_run_id = Some(id.to_owned());
        }
        Report {
            output,
            command,
            run_id,
            root,
            config_fixable,
            lean: lean && command == Some(CheckEnvelope::DeadCode),
        }
    }
}

struct Report<'a> {
    output: CheckOutput<&'a AnalysisResults>,
    command: Option<CheckEnvelope>,
    run_id: Option<&'a str>,
    root: &'a Path,
    config_fixable: bool,
    lean: bool,
}

#[derive(Serialize)]
struct Metadata<'a, T> {
    #[serde(flatten)]
    details: T,
    #[serde(skip_serializing_if = "Option::is_none")]
    telemetry: Option<RunId<'a>>,
    #[serde(skip_serializing_if = "Map::is_empty")]
    actions: &'a Map<String, Value>,
}

#[derive(Serialize)]
struct RunId<'a> {
    analysis_run_id: std::borrow::Cow<'a, str>,
}

impl Serialize for Report<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let root = format!("{}/", self.root.display());
        let prefix = RootPrefix::new(&root);
        let output = &self.output;
        let mut map = serializer.serialize_map(None)?;
        if let Some(command) = self.command {
            map.serialize_entry("kind", command.kind())?;
        }
        if self.lean {
            map.serialize_entry("profile", crate::lean_profile::LEAN_PROFILE)?;
        }
        map.serialize_entry("schema_version", &output.schema_version)?;
        map.serialize_entry("version", &relative(&output.version, &prefix))?;
        map.serialize_entry("elapsed_ms", &output.elapsed_ms)?;
        map.serialize_entry("total_findings", &output.total_findings)?;
        if let Some(entries) = &output.entry_points {
            map.serialize_entry("entry_points", entries)?;
        }
        if output.production {
            map.serialize_entry("production", &true)?;
        }
        if self.lean {
            let mut summary = serde_json::to_value(&output.summary).map_err(S::Error::custom)?;
            if let Value::Object(counts) = &mut summary {
                counts.retain(|_, count| count.as_u64() != Some(0));
            }
            map.serialize_entry("summary", &summary)?;
        } else {
            map.serialize_entry("summary", &output.summary)?;
        }

        let rows = Rows::new(output.results, &prefix, self.config_fixable, self.lean)
            .map_err(S::Error::custom)?;
        if let Some(shared) = &output.results.shared_state {
            let mut inventory = serde_json::to_value(shared).map_err(S::Error::custom)?;
            crate::shared_state::normalize_paths(&mut inventory, &root);
            map.serialize_entry("shared_state", &inventory)?;
        }
        rows.write(&mut map)?;

        macro_rules! optional {
            ($($field:ident),+) => {
                $(if let Some(value) = &output.$field {
                    map.serialize_entry(stringify!($field), &relative(value, &prefix))?;
                })+
            };
        }
        optional!(
            baseline_deltas,
            baseline,
            baseline_staleness,
            finding_id_query,
            regression,
            gate_outcomes
        );
        if let Some(requests) = &output.request_outcomes {
            map.serialize_entry("request_outcomes", requests)?;
        }
        if !output.package_baselines.is_empty() {
            map.serialize_entry(
                "package_baselines",
                &relative(&output.package_baselines, &prefix),
            )?;
        }

        // An existing telemetry key keeps its position within the metadata.
        // Otherwise the report appends the key after the other definitions.
        let meta = Metadata {
            details: relative(&output.meta, &prefix),
            telemetry: self.run_id.map(|id| RunId {
                analysis_run_id: crate::json_paths::strip_root_prefix_str(id, &prefix),
            }),
            actions: &rows.shared,
        };
        if output.meta.is_some() {
            map.serialize_entry("_meta", &meta)?;
        }
        if !output.workspace_diagnostics.is_empty() {
            let diagnostics = relative(&output.workspace_diagnostics, &prefix);
            if self.lean {
                let mut fields = Map::new();
                fields.insert(
                    "workspace_diagnostics".into(),
                    serde_json::to_value(diagnostics).map_err(S::Error::custom)?,
                );
                crate::lean_pass::group_workspace_diagnostics(&mut fields);
                map.serialize_entry("workspace_diagnostics", &fields["workspace_diagnostics"])?;
            } else {
                map.serialize_entry("workspace_diagnostics", &diagnostics)?;
            }
        }
        if let Some(coverage) = &output.analysis_coverage {
            map.serialize_entry("analysis_coverage", coverage)?;
        }
        if !output.next_steps.is_empty() {
            map.serialize_entry("next_steps", &relative(&output.next_steps, &prefix))?;
        }
        if output.meta.is_none() && (self.run_id.is_some() || !rows.shared.is_empty()) {
            map.serialize_entry("_meta", &meta)?;
        }
        map.end()
    }
}

// The check arrays follow the declaration order of `AnalysisResults`.
// The abstention flag separates dead-code findings from health findings.
macro_rules! check_arrays {
    ($visit:ident $(, $abstention:expr)?) => {
        $visit!(unused_files);
        $visit!(unused_exports);
        $visit!(unused_types);
        $visit!(private_type_leaks);
        $visit!(deprecated_exports_in_use);
        $visit!(unused_dependencies);
        $visit!(unused_dev_dependencies);
        $visit!(unused_optional_dependencies);
        $visit!(unused_enum_members);
        $visit!(unused_class_members);
        $visit!(unused_namespace_members, optional);
        $visit!(unused_protected_class_members, optional);
        $visit!(unused_frozen_object_members, optional);
        $visit!(namespace_escapes, optional);
        $visit!(test_only_exports, optional);
        $visit!(test_only_files, optional);
        $visit!(unconsumed_workspace_exports, optional);
        $visit!(unused_package_imports, optional);
        $visit!(missing_package_targets, optional);
        $visit!(low_signal_tests, optional);
        $visit!(missing_unique_constraints, optional);
        $visit!(unused_store_members, optional);
        $visit!(unresolved_imports);
        $visit!(unlisted_dependencies);
        $visit!(unlisted_binaries);
        $visit!(duplicate_exports);
        $visit!(duplicate_export_aliases, optional);
        $visit!(type_only_dependencies);
        $visit!(test_only_dependencies);
        $visit!(dev_dependencies_in_production);
        $visit!(circular_dependencies);
        $visit!(re_export_cycles);
        $visit!(package_cycles);
        $visit!(boundary_violations);
        $visit!(boundary_coverage_violations);
        $visit!(boundary_call_violations);
        $visit!(policy_violations);
        $visit!(stale_suppressions);
        $visit!(unused_catalog_entries);
        $visit!(empty_catalog_groups);
        $visit!(unresolved_catalog_references);
        $visit!(unused_dependency_overrides);
        $visit!(misconfigured_dependency_overrides);
        $visit!(invalid_client_exports);
        $visit!(mixed_client_server_barrels);
        $visit!(misplaced_directives);
        $visit!(unprovided_injects, optional);
        $visit!(writes_outside_transaction, optional);
        $visit!(unrendered_components, optional);
        $visit!(route_collisions);
        $visit!(dynamic_segment_name_conflicts);
        $visit!(unused_component_props, optional);
        $visit!(absent_component_props, optional);
        $visit!(constant_parameters, optional);
        $visit!(unused_return_keys, optional);
        $visit!(unused_argument_keys, optional);
        $visit!(absent_component_slots, optional);
        $visit!(absent_component_listeners, optional);
        $visit!(unused_component_emits, optional);
        $visit!(unused_component_inputs, optional);
        $visit!(unused_component_outputs, optional);
        $visit!(unused_svelte_events, optional);
        $visit!(unused_effect_layers, optional);
        $visit!(unused_tagged_errors, optional);
        $visit!(unproduced_catch_tags, optional);
        $visit!(unused_server_actions, optional);
        $visit!(unused_load_data_keys, optional);
        $($abstention;)?
        $visit!(prop_drilling_chains, optional);
        $visit!(thin_wrappers, optional);
        $visit!(duplicate_prop_shapes, optional);
    };
}

struct Rows<'a> {
    results: &'a AnalysisResults,
    prefix: &'a RootPrefix<'a>,
    comments: FxHashMap<(&'static str, usize), String>,
    config_fixable: bool,
    lean: bool,
    shared: Map<String, Value>,
}

impl<'a> Rows<'a> {
    fn new(
        results: &'a AnalysisResults,
        prefix: &'a RootPrefix<'a>,
        config_fixable: bool,
        lean: bool,
    ) -> Result<Self, serde_json::Error> {
        let mut anchors = BTreeMap::new();
        collect_dead_code_suppress_line_anchors(results, &mut anchors);
        retain_multi_kind_anchors(&mut anchors);
        let mut comments = FxHashMap::default();
        if !anchors.is_empty() {
            macro_rules! index_comments {
                ($($field:ident => $($site:ident).+),+ $(,)?) => {
                    $(
                        for (index, row) in results.$field.iter().enumerate() {
                            if let Some((path, line)) = suppression_site!(row, $($site).+)
                                && let Some(kinds) = anchors.get(&suppress_anchor(path, line))
                            {
                                comments.insert((stringify!($field), index), format!("// fallow-ignore-next-line {}", kinds.join(", ")));
                            }
                        }
                    )+
                };
            }
            suppression_families!(index_comments);
        }
        let mut rows = Self {
            results,
            prefix,
            comments,
            config_fixable,
            lean,
            shared: Map::new(),
        };
        if lean {
            let mut tallies = Vec::new();
            macro_rules! tally {
                ($field:ident $(, optional)?) => {
                    for (index, row) in results.$field.iter().enumerate() {
                        let actions = rows.actions(&row.actions, stringify!($field), index)?;
                        if let Some(Value::Array(actions)) = actions {
                            for action in actions.iter().filter_map(Value::as_object) {
                                tally_action(&mut tallies, action);
                            }
                        }
                    }
                };
            }
            check_arrays!(tally);
            rows.shared = shared_action_text(&tallies);
        }
        Ok(rows)
    }

    fn actions(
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

    fn write<M: SerializeMap>(&self, map: &mut M) -> Result<(), M::Error> {
        let results = self.results;
        macro_rules! write_rows {
            ($field:ident, optional) => {
                write_rows!($field, true);
            };
            ($field:ident) => {
                write_rows!($field, self.lean);
            };
            ($field:ident, $omit_empty:expr) => {
                if !$omit_empty || !results.$field.is_empty() {
                    let name = stringify!($field);
                    let family = Family(|| {
                        results.$field.iter().enumerate().map(|(index, row)| Row {
                            value: row,
                            prefix: self.prefix,
                            actions: self.actions(&row.actions, name, index),
                        })
                    });
                    map.serialize_entry(name, &family)?;
                }
            };
        }
        check_arrays!(
            write_rows,
            if results.unused_load_data_keys_global_abstain {
                map.serialize_entry("unused_load_data_keys_global_abstain", &true)?;
            }
        );
        if let Some(hidden) = results.misplaced_dependencies_hidden {
            map.serialize_entry("misplaced_dependencies_hidden", &hidden)?;
        }
        if results.cascade_hidden != 0 {
            map.serialize_entry("cascade_hidden", &results.cascade_hidden)?;
        }
        Ok(())
    }
}

struct Family<F>(F);

impl<F, I> Serialize for Family<F>
where
    F: Fn() -> I,
    I: Iterator,
    I::Item: Serialize,
{
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq((self.0)())
    }
}

struct Row<'a, T> {
    value: &'a T,
    prefix: &'a RootPrefix<'a>,
    actions: Result<Option<Value>, serde_json::Error>,
}

impl<T: Serialize> Serialize for Row<'_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if let Some(actions) = self.actions.as_ref().map_err(S::Error::custom)? {
            serialize_finding(self.value, self.prefix, actions, serializer)
        } else {
            relative(self.value, self.prefix).serialize(serializer)
        }
    }
}
