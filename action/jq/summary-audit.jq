# Legacy renderer for fallow before 3.4.2. The action runs this file only when
# the binary has no `fallow report`. Do not add new finding kinds: the binaries
# that use this file do not emit them. Newer binaries render natively.

def plural(n; word): "\(n) \(word)\(if n == 1 then "" else "s" end)";
def rel_path: if startswith("/") then (split("/") | if length > 3 then .[-3:] | join("/") else join("/") end) else . end;
# Mirrors markdown_table_code_span in the native renderer: code span whose
# fence grows past inner backticks, pipes escaped, line endings collapsed.
def code_cell:
  gsub("\r\n"; " ") | gsub("[\r\n]"; " ") | gsub("\\|"; "\\|")
  | ([scan("`+") | length] | max // 0) as $run
  | ("`" * ($run + 1)) as $fence
  | if startswith("`") or endswith("`")
       or (startswith(" ") and endswith(" ") and (gsub(" "; "") != ""))
    then "\($fence) \(.) \($fence)"
    else "\($fence)\(.)\($fence)"
    end;
def verdict_label:
  if . == "fail" then "[!WARNING]\n> **Audit failed**"
  elif . == "warn" then "[!WARNING]\n> **Audit passed with warnings**"
  else "[!NOTE]\n> **Audit passed**"
  end;
def introduced(v): if v == true then "new" elif v == false then "inherited" else "-" end;
def path_line: "`\(.path | rel_path)\(if .line then ":\(.line)" else "" end)`";
def first_import_site:
  if ((.imported_from // []) | length) > 0 then
    (.imported_from[0] | "`\(.path | rel_path):\(.line)`")
  else path_line end;
def dead_code_rows:
  ([ (.dead_code.unused_files // [])[] | {kind:"Unused file", location:("`\(.path | rel_path)`"), item:"-", introduced:.introduced} ] +
   [ (.dead_code.unused_exports // [])[] | {kind:"Unused export", location:path_line, item:("`\(.export_name)`"), introduced:.introduced} ] +
   [ (.dead_code.unused_types // [])[] | {kind:"Unused type", location:path_line, item:("`\(.export_name)`"), introduced:.introduced} ] +
   [ (.dead_code.private_type_leaks // [])[] | {kind:"Private type leak", location:path_line, item:("`\(.export_name)` -> `\(.type_name)`"), introduced:.introduced} ] +
   [ (.dead_code.unused_dependencies // [])[] | {kind:"Unused dependency", location:path_line, item:("`\(.package_name)`"), introduced:.introduced} ] +
   [ (.dead_code.unused_dev_dependencies // [])[] | {kind:"Unused devDependency", location:path_line, item:("`\(.package_name)`"), introduced:.introduced} ] +
   [ (.dead_code.unused_optional_dependencies // [])[] | {kind:"Unused optionalDependency", location:path_line, item:("`\(.package_name)`"), introduced:.introduced} ] +
   [ (.dead_code.unused_enum_members // [])[] | {kind:"Unused enum member", location:path_line, item:("`\(.parent_name).\(.member_name)`"), introduced:.introduced} ] +
   [ (.dead_code.unused_class_members // [])[] | {kind:"Unused class member", location:path_line, item:("`\(.parent_name).\(.member_name)`"), introduced:.introduced} ] +
   [ (.dead_code.unused_namespace_members // [])[] | {kind:"Unused namespace member", location:path_line, item:("`\(.parent_name).\(.member_name)`"), introduced:.introduced} ] +
   [ (.dead_code.unused_protected_class_members // [])[] | {kind:"Unused protected class member", location:path_line, item:("`\(.parent_name).\(.member_name)`"), introduced:.introduced} ] +
   [ (.dead_code.namespace_escapes // [])[] | {kind:"Namespace escape", location:path_line, item:("`\(.local_name)`"), introduced:.introduced} ] +
   [ (.dead_code.test_only_exports // [])[] | {kind:"Test-only export", location:path_line, item:("`\(.export_name)`"), introduced:.introduced} ] +
   [ (.dead_code.low_signal_tests // [])[] | {kind:"Low-signal test", location:path_line, item:("`\(.category)`: \(.evidence)"), introduced:.introduced} ] +
   [ (.dead_code.unused_store_members // [])[] | {kind:"Unused store member", location:path_line, item:("`\(.parent_name).\(.member_name)`"), introduced:.introduced} ] +
   [ (.dead_code.unresolved_imports // [])[] | {kind:"Unresolved import", location:path_line, item:("`\(.specifier)`"), introduced:.introduced} ] +
   [ (.dead_code.unlisted_dependencies // [])[] | {kind:"Unlisted dependency", location:first_import_site, item:("`\(.package_name)`"), introduced:.introduced} ] +
   [ (.dead_code.unlisted_binaries // [])[] | {kind:"Unlisted binary", location:((.used_in // [])[:1] | map("`\(.path | rel_path):\(.line)`") | join("")), item:("`\(.binary_name)`"), introduced:.introduced} ] +
   [ (.dead_code.duplicate_exports // [])[] | {kind:"Duplicate export", location:(.locations[:3] | map("`\(.path | rel_path):\(.line)`") | join(", ")), item:("`\(.export_name)`"), introduced:.introduced} ] +
   [ (.dead_code.circular_dependencies // [])[] | {kind:"Circular dependency", location:((.files // []) | map("`\(. | rel_path)`") | join(" -> ")), item:"cycle", introduced:.introduced} ] +
   [ (.dead_code.re_export_cycles // [])[] | {kind:"Re-export cycle", location:((.files // []) | map("`\(. | rel_path)`") | join(" <-> ")), item:(.kind // "cycle"), introduced:.introduced} ] +
   [ (.dead_code.boundary_violations // [])[] | {kind:"Boundary violation", location:("`\(.from_path | rel_path):\(.line)`"), item:("\(.from_zone | code_cell) -> \(.to_zone | code_cell)"), introduced:.introduced} ] +
   [ (.dead_code.boundary_coverage_violations // [])[] | {kind:"Boundary coverage", location:("`\(.path | rel_path):\(.line)`"), item:"no matching zone", introduced:.introduced} ] +
   [ (.dead_code.boundary_call_violations // [])[] | {kind:"Boundary call", location:("`\(.path | rel_path):\(.line)`"), item:("`\(.callee)` in \(.zone | code_cell)"), introduced:.introduced} ] +
   [ (.dead_code.policy_violations // [])[] | {kind:"Policy violation", location:("`\(.path | rel_path):\(.line)`"), item:("\(.matched | code_cell) banned by \("\(.pack)/\(.rule_id)" | code_cell)"), introduced:.introduced} ] +
   [ (.dead_code.invalid_client_exports // [])[] | {kind:"Invalid client export", location:("`\(.path | rel_path):\(.line)`"), item:("`\(.export_name)` in `\"\(.directive)\"`"), introduced:.introduced} ] +
   [ (.dead_code.mixed_client_server_barrels // [])[] | {kind:"Mixed client/server barrel", location:("`\(.path | rel_path):\(.line)`"), item:("`\(.client_origin)` + `\(.server_origin)`"), introduced:.introduced} ] +
   [ (.dead_code.misplaced_directives // [])[] | {kind:"Misplaced directive", location:("`\(.path | rel_path):\(.line)`"), item:("`\"\(.directive)\"`"), introduced:.introduced} ] +
   [ (.dead_code.unused_server_actions // [])[] | {kind:"Unused server action", location:path_line, item:("`\(.action_name)`"), introduced:.introduced} ] +
   [ (.dead_code.route_collisions // [])[] | {kind:"Route collision", location:("`\(.path | rel_path)`"), item:("`\(.url)`"), introduced:.introduced} ] +
   [ (.dead_code.dynamic_segment_name_conflicts // [])[] | {kind:"Dynamic segment conflict", location:("`\(.path | rel_path)`"), item:("`\(.conflicting_segments | join(", "))`"), introduced:.introduced} ] +
   [ (.dead_code.unrendered_components // [])[] | {kind:"Unrendered component", location:path_line, item:("`\(.component_name)` (\(.framework))"), introduced:.introduced} ] +
   [ (.dead_code.unused_component_props // [])[] | {kind:"Unused component prop", location:path_line, item:("`\(.component_name).\(.prop_name)`"), introduced:.introduced} ] +
   [ (.dead_code.unused_component_emits // [])[] | {kind:"Unused component emit", location:path_line, item:("`\(.component_name)` emit `\(.emit_name)`"), introduced:.introduced} ] +
   [ (.dead_code.unused_component_inputs // [])[] | {kind:"Unused component input", location:path_line, item:("`\(.component_name).\(.input_name)`"), introduced:.introduced} ] +
   [ (.dead_code.unused_component_outputs // [])[] | {kind:"Unused component output", location:path_line, item:("`\(.component_name)` output `\(.output_name)`"), introduced:.introduced} ] +
   [ (.dead_code.duplicate_export_aliases // [])[] | {kind:"Duplicate export alias", location:path_line, item:("`\(.local_name)` as \((.export_names // []) | map("`\(.)`") | join(", "))"), introduced:.introduced} ] +
   [ (.dead_code.unused_effect_layers // [])[] | {kind:"Unused Effect layer", location:path_line, item:("`\(.name)`"), introduced:.introduced} ] +
   [ (.dead_code.unused_tagged_errors // [])[] | {kind:"Unused tagged error", location:path_line, item:("`\(.name)` tag `\(.tag)`"), introduced:.introduced} ] +
   [ (.dead_code.unproduced_catch_tags // [])[] | {kind:"Unproduced catch tag", location:path_line, item:("catchTag `\(.tag)`"), introduced:.introduced} ] +
   [ (.dead_code.unused_svelte_events // [])[] | {kind:"Unused Svelte event", location:path_line, item:("`\(.component_name)` event `\(.event_name)`"), introduced:.introduced} ] +
   [ (.dead_code.unprovided_injects // [])[] | {kind:"Unprovided inject", location:path_line, item:("`\(.key_name)` (\(.framework))"), introduced:.introduced} ] +
   [ (.dead_code.unused_load_data_keys // [])[] | {kind:"Unused load data key", location:path_line, item:("`\(.key_name)`"), introduced:.introduced} ] +
   [ (.dead_code.type_only_dependencies // [])[] | {kind:"Type-only dependency", location:path_line, item:("`\(.package_name)`"), introduced:.introduced} ] +
   [ (.dead_code.test_only_dependencies // [])[] | {kind:"Test-only dependency", location:path_line, item:("`\(.package_name)`"), introduced:.introduced} ] +
   [ (.dead_code.dev_dependencies_in_production // [])[] | {kind:"Dev dependency in production", location:path_line, item:("`\(.package_name)`"), introduced:.introduced} ] +
   [ (.dead_code.stale_suppressions // [])[] | {kind:"Stale suppression", location:path_line, item:((.description // "suppression") | code_cell), introduced:.introduced} ] +
   [ (.dead_code.unused_catalog_entries // [])[] | {kind:"Unused catalog entry", location:path_line, item:("`\(.entry_name)` (`\(.catalog_name)`)"), introduced:.introduced} ] +
   [ (.dead_code.empty_catalog_groups // [])[] | {kind:"Empty catalog group", location:path_line, item:("`\(.catalog_name)`"), introduced:.introduced} ] +
   [ (.dead_code.unresolved_catalog_references // [])[] | {kind:"Unresolved catalog reference", location:path_line, item:("`\(.entry_name)` -> `\(.catalog_name)`"), introduced:.introduced} ] +
   [ (.dead_code.unused_dependency_overrides // [])[] | {kind:"Unused dependency override", location:path_line, item:("`\(.raw_key)` (`\(.source)`)"), introduced:.introduced} ] +
   [ (.dead_code.misconfigured_dependency_overrides // [])[] | {kind:"Misconfigured dependency override", location:path_line, item:("`\(.raw_key)` (`\(.source)`)"), introduced:.introduced} ]);
def duplication_rows:
  [(.duplication.clone_groups // [])[] |
    (.instances // []) as $instances |
    (first($instances[] | select(.added == true)) // $instances[0] // {}) as $first |
    {
      location: (if ($first.file // "") != "" then "`\($first.file | rel_path):\($first.start_line // 1)`" else "-" end),
      files: ($instances | map(.file | rel_path | code_cell) | unique | .[:3] | join(", ")),
      size: "\(.line_count // 0) lines / \(.token_count // 0) tokens",
      instances: ($instances | length),
      introduced: .introduced
    }
  ];
def styling_rows:
  [(.complexity.styling_findings // [])[] |
    {
      location: (if (.path? | type) == "string" and (.path | length) > 0 then path_line else "-" end),
      rule: (.code // .sub_kind // "styling"),
      item: ((.value // "-") | tostring),
      severity: (.effective_severity // "warn"),
      introduced: .introduced
    }
  ];

(.verdict // "pass") as $verdict |
(.summary // {}) as $summary |
(.attribution // {}) as $attr |
($summary.dead_code_findings // 0) as $dead |
($summary.complexity_findings // 0) as $complex |
(if (.duplication.clone_regions // null) != null then (.duplication.clone_regions | length)
 else ($summary.duplication_clone_groups // 0) end) as $duplication |
((.complexity.styling_findings // []) | length) as $styling |
(.changed_files_count // 0) as $files |
(.elapsed_ms // 0) as $elapsed |
dead_code_rows as $dead_rows |
(.complexity.findings // []) as $complex_findings |
duplication_rows as $dupe_rows |
styling_rows as $styling_rows |

"## Fallow Audit\n\n" +
"> \($verdict | verdict_label) · \(plural($files; "changed file")) · \($elapsed)ms\n\n" +
"| Category | Findings | Introduced | Inherited |\n|:---------|---------:|-----------:|----------:|\n" +
(if ($summary.dead_code_skipped // false) then "| Dead code | skipped | - | - |\n"
 else "| Dead code | \($dead) | \($attr.dead_code_introduced // 0) | \($attr.dead_code_inherited // 0) |\n" end) +
(if ($summary.complexity_skipped // false) then "| Complexity | skipped | - | - |\n"
 else "| Complexity | \($complex) | \($attr.complexity_introduced // 0) | \($attr.complexity_inherited // 0) |\n" end) +
(if ($summary.duplication_skipped // false) then "| Duplication | skipped | - | - |\n"
 else "| Duplication | \($duplication) | \($attr.duplication_introduced // 0) | \($attr.duplication_inherited // 0) |\n" end) +
(if ($summary.complexity_skipped // false) then "| Styling | skipped | - | - |\n\n"
 else "| Styling | \($styling) | \($attr.styling_introduced // 0) | \($attr.styling_inherited // 0) |\n\n" end) +
(if ($attr.duplication_demoted // 0) > 0 then
  "> \(plural($attr.duplication_demoted; "introduced clone region")) demoted to inherited (not written by this changeset)\n\n"
else "" end) +
(if ($dead_rows | length) > 0 then
  "### Dead Code\n\n" +
  "| Type | Location | Item | Status |\n|:-----|:---------|:-----|:-------|\n" +
  ([$dead_rows[:10][] |
    "| \(.kind) | \(.location) | \(.item) | \(introduced(.introduced)) |"
  ] | join("\n")) +
  (if ($dead_rows | length) > 10 then "\n\n> \(($dead_rows | length) - 10) more dead-code findings in the full audit report" else "" end) +
  "\n\n"
else "" end) +
(if ($complex_findings | length) > 0 then
  "### Complexity\n\n" +
  "| File | Function | Status | Severity | Cyclomatic | Cognitive | Coverage | CRAP |\n|:-----|:---------|:-------|:---------|:-----------|:----------|:---------|:-----|\n" +
  ([$complex_findings[:15][] |
    "| `\(.path):\(.line)` | `\(.name)` | \(introduced(.introduced)) | \(.severity // "moderate") | \(.cyclomatic) | \(.cognitive) | \(.coverage_tier // "-") | \(if .crap == null then "-" else (.crap | tostring) end) |"
  ] | join("\n")) +
  (if ($complex_findings | length) > 15 then "\n\n> \(($complex_findings | length) - 15) more complexity findings in the full audit report" else "" end) +
  ((.complexity.summary.coverage_model // null) as $model |
    (.complexity.summary.istanbul_matched // null) as $matched |
    (.complexity.summary.istanbul_total // null) as $total |
    if $model == "istanbul" then
      (if ($matched != null and $total != null and $total > 0) then
        "\n\n*Coverage model: istanbul. Matched \($matched)/\($total) functions"
        + (if (($matched * 100) / $total) < 50 then ". Low match rate; check `--coverage-root` is correct for this checkout." else "." end)
        + "*"
      else "\n\n*Coverage model: istanbul (exact, from `--coverage`).*" end)
    elif ($model == "static_estimated" or $model == "static_binary") then
      "\n\n*Coverage model: static (estimated). Pair with `--coverage <coverage-final.json>` for measured coverage instead of estimates.*"
    else "" end) +
  "\n\n"
else "" end) +
(if ($styling_rows | length) > 0 then
  "### Styling\n\n" +
  "| Location | Rule | Value | Severity | Status |\n|:---------|:-----|:------|:---------|:-------|\n" +
  ([$styling_rows[:15][] |
    "| \(.location) | `\(.rule)` | `\(.item)` | \(.severity) | \(introduced(.introduced)) |"
  ] | join("\n")) +
  (if ($styling_rows | length) > 15 then "\n\n> \(($styling_rows | length) - 15) more styling findings in the full audit report" else "" end) +
  "\n\n"
else "" end) +
(if ($dupe_rows | length) > 0 then
  "### Duplication\n\n" +
  "| Location | Files | Size | Instances | Status |\n|:---------|:------|:-----|----------:|:-------|\n" +
  ([$dupe_rows[:10][] |
    "| \(.location) | \(.files) | \(.size) | \(.instances) | \(introduced(.introduced)) |"
  ] | join("\n")) +
  (if ($dupe_rows | length) > 10 then "\n\n> \(($dupe_rows | length) - 10) more clone groups in the full audit report" else "" end) +
  "\n\n"
else "" end) +
(if ($attr.gate // "new-only") == "new-only" then
  "*Audit gate: new-only. Inherited findings are reported but do not fail the verdict.*"
else
  "*Audit gate: all. Every finding in changed files affects the verdict.*"
end)
