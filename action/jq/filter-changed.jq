# This file serves every fallow version: it scopes the input for the native
# renderer and for the legacy renderers. Keep it in step with new finding kinds.

# Filter fallow results to only include findings in changed files.
# Usage: jq --argjson changed '["src/a.ts","src/b.ts"]' -f filter-changed.jq results.json
#
# Handles single-command output (check, duplication, health) and combined output.
# Paths in $changed must be relative to the project root (matching fallow JSON paths).

def in_changed: . as $path | $changed | any(. == $path);

# Filter dead-code (check) results and recalculate total_findings.
# Dependency-level findings (unused_dependencies, unused_dev_dependencies, unused_optional_dependencies,
# type_only_dependencies, test_only_dependencies, dev_dependencies_in_production) are intentionally NOT filtered: they are
# project-wide concerns not attributable to individual changed files. They are still counted in total_findings.
def filter_check:
  (if .prop_drilling_chains then
    .prop_drilling_chains |= map(select(
      if .effective_severity == "error" then
        ((.hops // [] | length) == 0) or (.hops | any(.file | in_changed))
      else
        .hops[0].file | in_changed
      end
    ))
  else . end) |
  (if .thin_wrappers then .thin_wrappers |= map(select(.file | in_changed)) else . end) |
  (if .duplicate_prop_shapes then .duplicate_prop_shapes |= map(select(.file | in_changed)) else . end) |
  (if .unused_files         then .unused_files         |= map(select(.path | in_changed))      else . end) |
  (if .unused_exports       then .unused_exports       |= map(select(.path | in_changed))      else . end) |
  (if .unused_types         then .unused_types         |= map(select(.path | in_changed))      else . end) |
  (if .private_type_leaks   then .private_type_leaks   |= map(select(.path | in_changed))      else . end) |
  (if .deprecated_exports_in_use then .deprecated_exports_in_use |= map(select(.path | in_changed)) else . end) |
  (if .unused_enum_members  then .unused_enum_members  |= map(select(.path | in_changed))      else . end) |
  (if .unused_class_members then .unused_class_members |= map(select(.path | in_changed))      else . end) |
  (if .unused_namespace_members then .unused_namespace_members |= map(select(.path | in_changed))      else . end) |
  (if .unused_protected_class_members then .unused_protected_class_members |= map(select(.path | in_changed))      else . end) |
  (if .namespace_escapes then .namespace_escapes |= map(select(.path | in_changed))      else . end) |
  (if .test_only_exports then .test_only_exports |= map(select(.path | in_changed))      else . end) |
  (if .low_signal_tests then .low_signal_tests |= map(select(.path | in_changed))      else . end) |
  (if .unused_store_members then .unused_store_members |= map(select(.path | in_changed))      else . end) |
  (if .unresolved_imports   then .unresolved_imports   |= map(select(.path | in_changed))      else . end) |
  (if .unlisted_dependencies then
    .unlisted_dependencies |= map(select(.imported_from | any(.path | in_changed)))
  else . end) |
  (if .unlisted_binaries then
    .unlisted_binaries |= map(select(.used_in | any(.path | in_changed)))
  else . end) |
  (if .duplicate_exports then
    .duplicate_exports |= (map(.locations |= map(select(.path | in_changed))) | map(select(.locations | length >= 2)))
  else . end) |
  (if .circular_dependencies then
    .circular_dependencies |= map(select(.files | any(in_changed)))
  else . end) |
  (if .re_export_cycles then
    .re_export_cycles |= map(select(.files | any(in_changed)))
  else . end) |
  (if .package_cycles then
    .package_cycles |= map(select(.edges | any(.path | in_changed)))
  else . end) |
  (if .boundary_violations then
    .boundary_violations |= map(select(.from_path | in_changed))
  else . end) |
  (if .boundary_coverage_violations then
    .boundary_coverage_violations |= map(select(.path | in_changed))
  else . end) |
  (if .boundary_call_violations then
    .boundary_call_violations |= map(select(.path | in_changed))
  else . end) |
  (if .policy_violations then
    .policy_violations |= map(select(.path | in_changed))
  else . end) |
  (if .stale_suppressions then
    .stale_suppressions |= map(select(.path | in_changed))
  else . end) |
  (if .unresolved_catalog_references then
    .unresolved_catalog_references |= map(select(.path | in_changed))
  else . end) |
  (if .empty_catalog_groups then
    .empty_catalog_groups |= map(select(.path | in_changed))
  else . end) |
  (if .unused_dependency_overrides then
    .unused_dependency_overrides |= map(select(.path | in_changed))
  else . end) |
  (if .misconfigured_dependency_overrides then
    .misconfigured_dependency_overrides |= map(select(.path | in_changed))
  else . end) |
  (if .invalid_client_exports then
    .invalid_client_exports |= map(select(.path | in_changed))
  else . end) |
  (if .mixed_client_server_barrels then
    .mixed_client_server_barrels |= map(select(.path | in_changed))
  else . end) |
  (if .misplaced_directives then
    .misplaced_directives |= map(select(.path | in_changed))
  else . end) |
  (if .route_collisions then
    .route_collisions |= map(select(.path | in_changed))
  else . end) |
  (if .dynamic_segment_name_conflicts then
    .dynamic_segment_name_conflicts |= map(select(.path | in_changed))
  else . end) |
  (if .unused_server_actions then
    .unused_server_actions |= map(select(.path | in_changed))
  else . end) |
  (if .unrendered_components then
    .unrendered_components |= map(select(.path | in_changed))
  else . end) |
  (if .unused_component_props then
    .unused_component_props |= map(select(.path | in_changed))
  else . end) |
  (if .absent_component_props then
    .absent_component_props |= map(select(.path | in_changed))
  else . end) |
  (if .constant_parameters then
    .constant_parameters |= map(select(.path | in_changed))
  else . end) |
  (if .unused_component_emits then
    .unused_component_emits |= map(select(.path | in_changed))
  else . end) |
  (if .unused_component_inputs then
    .unused_component_inputs |= map(select(.path | in_changed))
  else . end) |
  (if .unused_component_outputs then
    .unused_component_outputs |= map(select(.path | in_changed))
  else . end) |
  (if .unused_svelte_events then
    .unused_svelte_events |= map(select(.path | in_changed))
  else . end) |
  (if .unused_effect_layers then
    .unused_effect_layers |= map(select(.path | in_changed))
  else . end) |
  (if .duplicate_export_aliases then
    .duplicate_export_aliases |= map(select(.path | in_changed))
  else . end) |
  (if .unused_tagged_errors then
    .unused_tagged_errors |= map(select(.path | in_changed))
  else . end) |
  (if .unproduced_catch_tags then
    .unproduced_catch_tags |= map(select(.path | in_changed))
  else . end) |
  (if .unprovided_injects then
    .unprovided_injects |= map(select(.path | in_changed))
  else . end) |
  (if .unused_load_data_keys then
    .unused_load_data_keys |= map(select(.path | in_changed))
  else . end) |
  # Recalculate total_findings from filtered arrays
  (if .total_findings != null then
    .total_findings = (
      (.unused_files // [] | length) +
      (.unused_exports // [] | length) +
      (.unused_types // [] | length) +
      (.private_type_leaks // [] | length) +
      (.deprecated_exports_in_use // [] | length) +
      (.unused_dependencies // [] | length) +
      (.unused_dev_dependencies // [] | length) +
      (.unused_optional_dependencies // [] | length) +
      (.unused_enum_members // [] | length) +
      (.unused_class_members // [] | length) +
      (.unused_namespace_members // [] | length) +
      (.unused_protected_class_members // [] | length) +
      (.namespace_escapes // [] | length) +
      (.test_only_exports // [] | length) +
      (.low_signal_tests // [] | length) +
      (.unused_store_members // [] | length) +
      (.unresolved_imports // [] | length) +
      (.unlisted_dependencies // [] | length) +
      (.unlisted_binaries // [] | length) +
      (.duplicate_exports // [] | length) +
      (.circular_dependencies // [] | length) +
      (.re_export_cycles // [] | length) +
      (.package_cycles // [] | length) +
      (.boundary_violations // [] | length) +
      (.boundary_coverage_violations // [] | length) +
      (.boundary_call_violations // [] | length) +
      (.policy_violations // [] | length) +
      (.type_only_dependencies // [] | length) +
      (.test_only_dependencies // [] | length) +
      (.dev_dependencies_in_production // [] | length) +
      (.stale_suppressions // [] | length) +
      (.unused_catalog_entries // [] | length) +
      (.empty_catalog_groups // [] | length) +
      (.unresolved_catalog_references // [] | length) +
      (.unused_dependency_overrides // [] | length) +
      (.misconfigured_dependency_overrides // [] | length) +
      (.invalid_client_exports // [] | length) +
      (.mixed_client_server_barrels // [] | length) +
      (.misplaced_directives // [] | length) +
      (.route_collisions // [] | length) +
      (.dynamic_segment_name_conflicts // [] | length) +
      (.unused_server_actions // [] | length) +
      (.unrendered_components // [] | length) +
      (.unused_component_props // [] | length) +
      (.absent_component_props // [] | length) +
      (.constant_parameters // [] | length) +
      (.unused_component_emits // [] | length) +
      (.unused_component_inputs // [] | length) +
      (.unused_component_outputs // [] | length) +
      (.unused_svelte_events // [] | length) +
      (.unused_effect_layers // [] | length) +
      (.duplicate_export_aliases // [] | length) +
      (.unused_tagged_errors // [] | length) +
      (.unproduced_catch_tags // [] | length) +
      (.unprovided_injects // [] | length) +
      (.unused_load_data_keys // [] | length) +
      (.prop_drilling_chains // [] | map(select(.effective_severity == "error")) | length) +
      (.thin_wrappers // [] | map(select(.effective_severity == "error")) | length) +
      (.duplicate_prop_shapes // [] | map(select(.effective_severity == "error")) | length)
    )
  else . end);

# Filter duplication results and recompute stats
def filter_duplication:
  (if .clone_groups then
    .clone_groups |= map(select(.instances | any(.file | in_changed)))
  else . end) |
  (if .stats then
    .stats.clone_groups = (.clone_groups // [] | length) |
    .stats.clone_instances = ([(.clone_groups // [])[] | .instances | length] | add // 0) |
    .stats.duplicated_lines = ([(.clone_groups // [])[] | (.line_count // 0)] | add // 0) |
    .stats.files_with_clones = ([(.clone_groups // [])[] | .instances[].file] | unique | length)
  else . end) |
  (if .clone_families then
    .clone_families |= map(.groups |= map(select(.instances | any(.file | in_changed)))) |
    .clone_families |= map(select(.groups | length > 0))
  else . end);

def filter_health:
  (if .findings then
    .findings |= map(select(.path | in_changed))
  else . end) |
  (if .summary then
    .summary.functions_above_threshold = (.findings // [] | length)
  else . end) |
  (if .file_scores then
    .file_scores |= map(select(.path | in_changed))
  else . end) |
  (if .hotspots then
    .hotspots |= map(select(.path | in_changed))
  else . end) |
  # Keep a hidden coupling pair when either file changed. The partner file
  # outside the diff is the point of the pair.
  (if .change_coupling.pairs then
    .change_coupling.pairs |= map(select((.path_a | in_changed) or (.path_b | in_changed))) |
    .change_coupling.total_pairs = (.change_coupling.pairs | length)
  else . end) |
  (if .targets then
    .targets |= map(select(.path | in_changed))
  else . end);

if .check or .duplication or .health then
  (if .check  then .check  |= filter_check  else . end) |
  (if .duplication  then .duplication  |= filter_duplication  else . end) |
  (if .health then .health |= filter_health else . end)
elif .total_findings != null then
  filter_check
elif .clone_groups then
  filter_duplication
elif .findings then
  filter_health
else
  .
end
