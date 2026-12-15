# Legacy renderer for fallow before 3.4.2. The action runs this file only when
# the binary has no `fallow report`. Do not add new finding kinds: the binaries
# that use this file do not emit them. Newer binaries render natively.

def docs(anchor): "https://fallow.tools/docs/explanations/dead-code/#" + anchor;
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
def workspace_context:
  if ((.used_in_workspaces // []) | length) > 0 then
    (.used_in_workspaces | map("`\(.)`") | join(", "))
  else
    ""
  end;

def table_row(name; key; anchor):
  (.[key] | length) as $n |
  if $n > 0 then "| [\(name)](\(docs(anchor))) | \($n) |" else empty end;

def section(name; key; header; fmt):
  (.[key] | length) as $n |
  if $n > 0 then
    "\n<details><summary><strong>\(name) (\($n))</strong></summary>\n\n" +
    header +
    ([.[key][:25][] | fmt] | join("\n")) +
    (if $n > 25 then "\n\n> \($n - 25) more \u2014 run `fallow` locally for the full list" else "" end) +
    "\n\n</details>\n"
  else "" end;

if .total_findings == 0 then
  "# Fallow Analysis\n\n" +
  "> [!NOTE]\n> **No findings found** \u00b7 \(.elapsed_ms)ms\n\n" +
  "All exports are used, all dependencies are declared, and no findings were detected."
else
  "# Fallow Analysis\n\n" +
  "> [!WARNING]\n> **\(.total_findings) findings** found \u00b7 \(.elapsed_ms)ms\n\n" +
  "| Category | Count |\n|----------|------:|\n" +
  ([
    table_row("Unused files"; "unused_files"; "unused-files"),
    table_row("Unused exports"; "unused_exports"; "unused-exports"),
    table_row("Unused types"; "unused_types"; "unused-types"),
    table_row("Private type leaks"; "private_type_leaks"; "private-type-leaks"),
    table_row("Unused dependencies"; "unused_dependencies"; "unused-dependencies"),
    table_row("Unused devDependencies"; "unused_dev_dependencies"; "unused-dependencies"),
    table_row("Unused optionalDependencies"; "unused_optional_dependencies"; "unused-dependencies"),
    table_row("Unused enum members"; "unused_enum_members"; "unused-enum-members"),
    table_row("Unused class members"; "unused_class_members"; "unused-class-members"),
    table_row("Unused namespace members"; "unused_namespace_members"; "unused-namespace-members"),
    table_row("Unused protected class members"; "unused_protected_class_members"; "unused-protected-class-members"),
    table_row("Namespace escapes"; "namespace_escapes"; "namespace-escapes"),
    table_row("Test-only exports"; "test_only_exports"; "test-only-exports"),
    table_row("Low-signal tests"; "low_signal_tests"; "low-signal-tests"),
    table_row("Unused store members"; "unused_store_members"; "unused-store-members"),
    table_row("Unresolved imports"; "unresolved_imports"; "unresolved-imports"),
    table_row("Unlisted dependencies"; "unlisted_dependencies"; "unlisted-dependencies"),
    table_row("Unlisted binaries"; "unlisted_binaries"; "unlisted-binaries"),
    table_row("Duplicate exports"; "duplicate_exports"; "duplicate-exports"),
    table_row("Duplicate export aliases"; "duplicate_export_aliases"; "duplicate-export-aliases"),
    table_row("Circular dependencies"; "circular_dependencies"; "circular-dependencies"),
    table_row("Re-export cycles"; "re_export_cycles"; "re-export-cycles"),
    table_row("Boundary violations"; "boundary_violations"; "boundary-violations"),
    table_row("Boundary coverage"; "boundary_coverage_violations"; "boundary-violations"),
    table_row("Boundary calls"; "boundary_call_violations"; "boundary-violations"),
    table_row("Policy violations"; "policy_violations"; "policy-violations"),
    table_row("Invalid client exports"; "invalid_client_exports"; "invalid-client-exports"),
    table_row("Mixed client/server barrels"; "mixed_client_server_barrels"; "mixed-client-server-barrels"),
    table_row("Misplaced directives"; "misplaced_directives"; "misplaced-directives"),
    table_row("Unused server actions"; "unused_server_actions"; "unused-server-actions"),
    table_row("Route collisions"; "route_collisions"; "route-collisions"),
    table_row("Dynamic segment conflicts"; "dynamic_segment_name_conflicts"; "dynamic-segment-name-conflicts"),
    table_row("Unrendered components"; "unrendered_components"; "unrendered-components"),
    table_row("Unused component props"; "unused_component_props"; "unused-component-props"),
    table_row("Unused component emits"; "unused_component_emits"; "unused-component-emits"),
    table_row("Unused component inputs"; "unused_component_inputs"; "unused-component-inputs"),
    table_row("Unused component outputs"; "unused_component_outputs"; "unused-component-outputs"),
    table_row("Unused Svelte events"; "unused_svelte_events"; "unused-svelte-events"),
    table_row("Unused Effect layers"; "unused_effect_layers"; "unused-effect-layers"),
    table_row("Unused tagged errors"; "unused_tagged_errors"; "unused-tagged-errors"),
    table_row("Unproduced catch tags"; "unproduced_catch_tags"; "unproduced-catch-tags"),
    table_row("Unprovided injects"; "unprovided_injects"; "unprovided-injects"),
    table_row("Unused load data keys"; "unused_load_data_keys"; "unused-load-data-keys"),
    table_row("Type-only dependencies"; "type_only_dependencies"; "type-only-dependencies"),
    table_row("Test-only dependencies"; "test_only_dependencies"; "test-only-dependencies"),
    table_row("Dev dependencies used in production"; "dev_dependencies_in_production"; "dev-dependencies-in-production"),
    table_row("Stale suppressions"; "stale_suppressions"; "stale-suppressions"),
    table_row("Unused catalog entries"; "unused_catalog_entries"; "unused-catalog-entries"),
    table_row("Empty catalog groups"; "empty_catalog_groups"; "empty-catalog-groups"),
    table_row("Unresolved catalog references"; "unresolved_catalog_references"; "unresolved-catalog-references"),
    table_row("Unused dependency overrides"; "unused_dependency_overrides"; "unused-dependency-overrides"),
    table_row("Misconfigured dependency overrides"; "misconfigured_dependency_overrides"; "misconfigured-dependency-overrides")
  ] | join("\n")) +
  "\n\n---\n" +
  section("Unused files"; "unused_files";
    "Files not reachable from any entry point.\n\n| File |\n|------|\n";
    "| `\(.path)` |") +
  section("Unused exports"; "unused_exports";
    "Exported symbols with no known consumers.\n\n| File | Line | Export |\n|------|-----:|--------|\n";
    "| `\(.path)` | \(.line) | `\(.export_name)`\(if .is_re_export then " *(re-export)*" else "" end) |") +
  section("Unused types"; "unused_types";
    "Type exports with no known consumers.\n\n| File | Line | Type |\n|------|-----:|------|\n";
    "| `\(.path)` | \(.line) | `\(.export_name)` |") +
  section("Private type leaks"; "private_type_leaks";
    "Exported signatures that reference same-file private types.\n\n| File | Line | Export | Private type |\n|------|-----:|--------|--------------|\n";
    "| `\(.path)` | \(.line) | `\(.export_name)` | `\(.type_name)` |") +
  section("Unused dependencies"; "unused_dependencies";
    "Listed in `dependencies` but never imported by the declaring workspace.\n\n| Package | Imported elsewhere |\n|---------|--------------------|\n";
    "| `\(.package_name)` | \(workspace_context) |") +
  section("Unused devDependencies"; "unused_dev_dependencies";
    "Listed in `devDependencies` but never imported or referenced by the declaring workspace.\n\n| Package | Imported elsewhere |\n|---------|--------------------|\n";
    "| `\(.package_name)` | \(workspace_context) |") +
  section("Unused optionalDependencies"; "unused_optional_dependencies";
    "Listed in `optionalDependencies` but never imported by the declaring workspace.\n\n| Package | Imported elsewhere |\n|---------|--------------------|\n";
    "| `\(.package_name)` | \(workspace_context) |") +
  section("Unused enum members"; "unused_enum_members";
    "Enum members never referenced outside their declaration.\n\n| File | Line | Enum | Member |\n|------|-----:|------|--------|\n";
    "| `\(.path)` | \(.line) | `\(.parent_name)` | `\(.member_name)` |") +
  section("Unused class members"; "unused_class_members";
    "Class methods or properties that no code uses, also not through `this`.\n\n| File | Line | Class | Member |\n|------|-----:|-------|--------|\n";
    "| `\(.path)` | \(.line) | `\(.parent_name)` | `\(.member_name)` |") +
  section("Unused namespace members"; "unused_namespace_members";
    "Exported members of an exported TypeScript namespace that no code reads.\n\n| File | Line | Namespace | Member |\n|------|-----:|-----------|--------|\n";
    "| `\(.path)` | \(.line) | `\(.parent_name)` | `\(.member_name)` |") +
  section("Unused protected class members"; "unused_protected_class_members";
    "Protected class members that neither the class nor a subclass reads.\n\n| File | Line | Class | Member |\n|------|-----:|-------|--------|\n";
    "| `\(.path)` | \(.line) | `\(.parent_name)` | `\(.member_name)` |") +
  section("Namespace escapes"; "namespace_escapes";
    "Namespace imports used as a whole value, so fallow does not check the exports of the module.\n\n| File | Line | Binding | Module | Hidden exports |\n|------|-----:|---------|--------|---------------:|\n";
    "| `\(.path)` | \(.line) | `\(.local_name)` | `\(.module)` | \(.hidden_exports) |") +
  section("Test-only exports"; "test_only_exports";
    "Exports that only test-side files use. Production code does not use them.\n\n| File | Line | Export | Colocated |\n|------|-----:|--------|-----------|\n";
    "| `\(.path)` | \(.line) | `\(.export_name)` | \(if .colocated_only then "yes" else "no" end) |") +
  section("Low-signal tests"; "low_signal_tests";
    "Tests that provide weak or noisy verification signal.\n\n| File | Line | Category | Evidence |\n|------|-----:|----------|----------|\n";
    "| `\(.path)` | \(.line) | `\(.category)` | `\(.evidence)` |") +
  section("Unused store members"; "unused_store_members";
    "Pinia store members (state, getter, action) never accessed by any consumer.\n\n| File | Line | Store | Member |\n|------|-----:|-------|--------|\n";
    "| `\(.path)` | \(.line) | `\(.parent_name)` | `\(.member_name)` |") +
  section("Unresolved imports"; "unresolved_imports";
    "Import paths that could not be resolved \u2014 check for missing packages or broken paths.\n\n| File | Line | Import |\n|------|-----:|--------|\n";
    "| `\(.path)` | \(.line) | `\(.specifier)` |") +
  section("Unlisted dependencies"; "unlisted_dependencies";
    "Packages imported in code but missing from `package.json`.\n\n| Package | Used in |\n|---------|--------|\n";
    "| `\(.package_name)` | \(if (.imported_from | length) > 0 then (.imported_from[:3] | map("`\(.path):\(.line)`") | join(", ")) + (if (.imported_from | length) > 3 then " *+\((.imported_from | length) - 3) more*" else "" end) else "" end) |") +
  section("Unlisted binaries"; "unlisted_binaries";
    "Binaries that scripts or process calls run, but that no installed package provides.\n\n| Binary | Used in |\n|--------|--------|\n";
    "| `\(.binary_name)` | \(.used_in[:3] | map("`\(.path):\(.line)`") | join(", "))\(if (.used_in | length) > 3 then " *+\((.used_in | length) - 3) more*" else "" end) |") +
  section("Duplicate exports"; "duplicate_exports";
    "Same export name defined in multiple files \u2014 barrel re-exports may resolve ambiguously.\n\n| Export | Locations |\n|--------|-----------|\n";
    "| `\(.export_name)` | \(.locations[:3] | map("`\(.path):\(.line)`") | join(", "))\(if (.locations | length) > 3 then " *+\((.locations | length) - 3) more*" else "" end) |") +
  section("Circular dependencies"; "circular_dependencies";
    "Import cycles that can cause initialization failures and prevent tree-shaking.\n\n| Cycle | Length |\n|-------|-------:|\n";
    "| \(.files | map(code_cell) | join(" \u2192 ")) | \(.length) |") +
  section("Re-export cycles"; "re_export_cycles";
    "Barrel files that re-export from each other in a loop. Chain propagation through the loop is a no-op, so imports through any member may silently come up empty.\n\n| Cycle | Kind | Members |\n|-------|------|--------:|\n";
    "| \(.files | map("`\(.)`") | join(" <-> ")) | \(.kind) | \(.files | length) |") +
  section("Boundary violations"; "boundary_violations";
    "Imports that cross defined architecture zone boundaries.\n\n| From | To | Zones |\n|------|-----|-------|\n";
    "| `\(.from_path):\(.line)` | `\(.to_path)` | \(.from_zone | code_cell) \u2192 \(.to_zone | code_cell) |") +
  section("Boundary coverage"; "boundary_coverage_violations";
    "Files that match no configured architecture boundary zone.\n\n| File |\n|------|\n";
    "| `\(.path):\(.line)` |") +
  section("Boundary calls"; "boundary_call_violations";
    "Calls from zoned files to callees forbidden for that zone.\n\n| File | Callee | Zone | Pattern |\n|------|--------|------|---------|\n";
    "| `\(.path):\(.line)` | `\(.callee)` | \(.zone | code_cell) | `\(.pattern)` |") +
  section("Policy violations"; "policy_violations";
    "Banned calls, imports, exports, effects, or dependencies matched by configured rule packs or bannedDependencies.\n\n| File | Matched | Rule | Severity |\n|------|---------|------|----------|\n";
    "| `\(.path):\(.line)` | \(.matched | code_cell) | \("\(.pack)/\(.rule_id)" | code_cell) | \(.severity) |") +
  section("Invalid client exports"; "invalid_client_exports";
    "`\"use client\"` files exporting a Next.js server-only / route-config name. Next.js rejects this at build time.\n\n| File | Export | Directive |\n|------|--------|-----------|\n";
    "| `\(.path):\(.line)` | `\(.export_name)` | `\"\(.directive)\"` |") +
  section("Mixed client/server barrels"; "mixed_client_server_barrels";
    "Barrels re-exporting both a `\"use client\"` module and a server-only module. One import drags the other's directive across the boundary.\n\n| File | Client origin | Server origin |\n|------|---------------|---------------|\n";
    "| `\(.path):\(.line)` | `\(.client_origin)` | `\(.server_origin)` |") +
  section("Misplaced directives"; "misplaced_directives";
    "`\"use client\"` / `\"use server\"` directives written after a non-directive statement, so the RSC bundler ignores them. Move the directive to the top of the file.\n\n| File | Directive |\n|------|-----------|\n";
    "| `\(.path):\(.line)` | `\"\(.directive)\"` |") +
  section("Unused server actions"; "unused_server_actions";
    "Next.js Server Actions (exports of a `\"use server\"` file) that no project code references. The endpoint stays POST-able, but no code calls it (likely dead).\n\n| File | Action |\n|------|--------|\n";
    "| `\(.path):\(.line)` | `\(.action_name)` |") +
  section("Route collisions"; "route_collisions";
    "Next.js App Router route files that resolve to the same URL within one app-root. Next.js fails the build because a URL can have only one owner.\n\n| File | URL |\n|------|-----|\n";
    "| `\(.path)` | `\(.url)` |") +
  section("Dynamic segment conflicts"; "dynamic_segment_name_conflicts";
    "Sibling Next.js dynamic route segments at one position using different slug names. Next.js requires one consistent name per dynamic path.\n\n| File | Position | Segments |\n|------|----------|----------|\n";
    "| `\(.path)` | `\(.position)` | `\(.conflicting_segments | join(", "))` |") +
  section("Unrendered components"; "unrendered_components";
    "Vue/Svelte components reachable in the module graph but rendered nowhere: no tag, no dynamic binding, no registration. A barrel re-export keeps them alive even though nothing instantiates them.\n\n| File | Component | Framework |\n|------|-----------|-----------|\n";
    "| `\(.path):\(.line)` | `\(.component_name)` | \(.framework) |") +
  section("Unused component props"; "unused_component_props";
    "Vue `defineProps` props referenced nowhere inside their own single-file component (neither script nor template).\n\n| File | Component | Prop |\n|------|-----------|------|\n";
    "| `\(.path):\(.line)` | `\(.component_name)` | `\(.prop_name)` |") +
  section("Unused component emits"; "unused_component_emits";
    "Vue `defineEmits` events emitted nowhere inside their own single-file component (no matching `emit()` call).\n\n| File | Component | Event |\n|------|-----------|-------|\n";
    "| `\(.path):\(.line)` | `\(.component_name)` | `\(.emit_name)` |") +
  section("Unused component inputs"; "unused_component_inputs";
    "Angular `@Input()` / signal `input()` declarations read nowhere inside their own component (neither class body nor template).\n\n| File | Component | Input |\n|------|-----------|-------|\n";
    "| `\(.path):\(.line)` | `\(.component_name)` | `\(.input_name)` |") +
  section("Unused component outputs"; "unused_component_outputs";
    "Angular `@Output()` / signal `output()` declarations emitted nowhere inside their own component (no matching `emit()` call).\n\n| File | Component | Output |\n|------|-----------|--------|\n";
    "| `\(.path):\(.line)` | `\(.component_name)` | `\(.output_name)` |") +
  section("Unused Svelte events"; "unused_svelte_events";
    "Svelte components dispatching a `createEventDispatcher` event listened to nowhere in the project (cross-file dead-output direction).\n\n| File | Component | Event |\n|------|-----------|-------|\n";
    "| `\(.path):\(.line)` | `\(.component_name)` | `\(.event_name)` |") +
  section("Duplicate export aliases"; "duplicate_export_aliases";
    "One binding exported under two or more names in one file.\n\n| File | Binding | Names |\n|------|---------|-------|\n";
    "| `\(.path):\(.line)` | `\(.local_name)` | \((.export_names // []) | map("`\(.)`") | join(", ")) |") +
  section("Unused Effect layers"; "unused_effect_layers";
    "Effect layers composed only into layers that nothing uses.\n\n| File | Layer |\n|------|-------|\n";
    "| `\(.path):\(.line)` | `\(.name)` |") +
  section("Unused tagged errors"; "unused_tagged_errors";
    "Effect tagged errors that no code constructs or fails with.\n\n| File | Class | Tag |\n|------|-------|-----|\n";
    "| `\(.path):\(.line)` | `\(.name)` | `\(.tag)` |") +
  section("Unproduced catch tags"; "unproduced_catch_tags";
    "`catchTag` handlers for a project tag that no code produces.\n\n| File | Tag |\n|------|-----|\n";
    "| `\(.path):\(.line)` | `\(.tag)` |") +
  section("Unprovided injects"; "unprovided_injects";
    "Vue `inject` / Svelte `getContext` calls for a key that no ancestor `provide` / `setContext` supplies.\n\n| File | Key | Framework |\n|------|-----|-----------|\n";
    "| `\(.path):\(.line)` | `\(.key_name)` | \(.framework) |") +
  section("Unused load data keys"; "unused_load_data_keys";
    "SvelteKit `load()` and React Router / Remix `loader` return-object keys read by no consumer (no read in the route component, `page.data` or `useLoaderData()`). The key runs a real server fetch / DB cost per request for data nothing renders.\n\n| File | Route | Key |\n|------|-------|-----|\n";
    "| `\(.path):\(.line)` | `\(.route_dir)` | `\(.key_name)` |") +
  section("Type-only dependencies"; "type_only_dependencies";
    "Dependencies only used for type imports \u2014 consider moving to `devDependencies`.\n\n| Package |\n|---------|\n";
    "| `\(.package_name)` |") +
  section("Test-only dependencies"; "test_only_dependencies";
    "Production dependencies only imported by test files \u2014 consider moving to `devDependencies`.\n\n| Package |\n|---------|\n";
    "| `\(.package_name)` |") +
  section("Dev dependencies used in production"; "dev_dependencies_in_production";
    "`devDependencies` imported by production code at runtime \u2014 consider moving to `dependencies` so a production-only install does not break.\n\n| Package |\n|---------|\n";
    "| `\(.package_name)` |") +
  section("Stale suppressions"; "stale_suppressions";
    "Suppression comments or JSDoc tags that no longer match any active finding.\n\n| File | Line | Description |\n|------|-----:|-------------|\n";
    "| `\(.path)` | \(.line) | \(if .missing_reason == true then "missing reason\(if .origin.finding_kind then " for `\(.origin.finding_kind)`" else "" end)" elif .origin.type == "jsdoc_tag" then "`@expected-unused` on `\(.origin.export_name)`" elif (.origin.kind_known == false) then "unknown kind `\(.origin.finding_kind)`" elif .origin.finding_kind then "`\(.origin.finding_kind)`" else "blanket" end) |") +
  section("Unused catalog entries"; "unused_catalog_entries";
    "pnpm catalog entries not referenced by any workspace package.\n\n| Entry | Catalog | Location | Hardcoded consumers |\n|-------|---------|----------|---------------------|\n";
    "| `\(.entry_name)` | `\(.catalog_name)` | `\(.path):\(.line)` | \(if ((.hardcoded_consumers // []) | length) > 0 then (.hardcoded_consumers | map("`\(.)`") | join(", ")) else "" end) |") +
  section("Empty catalog groups"; "empty_catalog_groups";
    "Named pnpm catalog groups with no entries.\n\n| Catalog | Location |\n|---------|----------|\n";
    "| `\(.catalog_name)` | `\(.path):\(.line)` |") +
  section("Unresolved catalog references"; "unresolved_catalog_references";
    "Workspace `package.json` references to catalogs that do not declare the package. `pnpm install` will fail until each entry is added to its named catalog or the reference is switched.\n\n| Entry | Catalog | Location | Available in |\n|-------|---------|----------|--------------|\n";
    "| `\(.entry_name)` | `\(.catalog_name)` | `\(.path):\(.line)` | \(if ((.available_in_catalogs // []) | length) > 0 then (.available_in_catalogs | map("`\(.)`") | join(", ")) else "" end) |") +
  section("Unused dependency overrides"; "unused_dependency_overrides";
    "`pnpm.overrides` entries forcing a version no workspace package depends on. Some entries may be intentional pins for transitive CVEs; the hint column flags those.\n\n| Override | Forces | Source | Location | Hint |\n|----------|--------|--------|----------|------|\n";
    "| `\(.raw_key)` | `\(.target_package)` -> `\(.version_range)` | `\(.source)` | `\(.path):\(.line)` | \(.hint // "") |") +
  section("Misconfigured dependency overrides"; "misconfigured_dependency_overrides";
    "`pnpm.overrides` entries with an unparsable key or empty value. `pnpm install` will reject these.\n\n| Override | Value | Source | Location | Reason |\n|----------|-------|--------|----------|--------|\n";
    "| `\(.raw_key // "")` | `\(.raw_value // "")` | `\(.source)` | `\(.path):\(.line)` | \(.reason // "unparsable") |") +
  "\n\n> [!TIP]\n" +
  (if ((.unused_exports // []) + (.unused_dependencies // []) + (.unused_enum_members // [])) | length > 0 then
    "> Run `fallow fix --dry-run` to preview safe auto-fixes.\n"
  else "" end) +
  (if (.unused_exports // []) | length > 0 then
    "> Intentionally public? Add [`/** @public */`](https://fallow.tools/docs/configuration/suppression/) above exports to preserve them.\n"
  else "" end) +
  "> Add [`// fallow-ignore-next-line`](https://fallow.tools/docs/configuration/suppression/) above a line to suppress a specific finding."
end
