# Legacy renderer for fallow before 3.4.2. The action runs this file only when
# the binary has no `fallow report`. Do not add new finding kinds: the binaries
# that use this file do not emit them. Newer binaries render natively.

def san: tostring | gsub("%"; "%25") | gsub("\r"; "%0D") | gsub("\n"; "%0A");
def prop: select(type == "string" and length > 0) | san | gsub(","; "%2C") | gsub(":"; "%3A");
def n(default): if type == "number" then . else default end;
def nl: "%0A";
# The marker word of a suppression comment origin.
def marker_word: if .is_range then "fallow-ignore-start" elif .is_file_level then "fallow-ignore-file" else "fallow-ignore-next-line" end;
# Newer binaries write `effective_severity` on each finding. `error` gives
# `::error` and `warn` gives `::warning`. Without the field, or with an
# unknown value, keep the level these binaries always used.
def lvl(fallback): if .effective_severity == "error" then "error" elif .effective_severity == "warn" then "warning" else fallback end;
def pm: $ENV.PKG_MANAGER // "npm";
def remove_cmd(pkg): if pm == "pnpm" then "pnpm remove \(pkg)" elif pm == "yarn" then "yarn remove \(pkg)" else "npm uninstall \(pkg)" end;
def add_cmd(pkg): if pm == "pnpm" then "pnpm add \(pkg)" elif pm == "yarn" then "yarn add \(pkg)" else "npm install \(pkg)" end;
# The verdict behind this finding rests on a file the run never fully read.
# An annotation is the surface that suggests the mutation ("Run: npm uninstall
# x", "remove the export keyword"), so the qualifier has to travel with it: a
# suggestion that reads as confident while its evidence is incomplete is the
# failure this mechanism exists to prevent. The token set is OPEN, so an
# unrecognised value is rendered as itself with its separators relaxed rather
# than dropped; dropping it would turn a caveated finding back into a
# confident one.
def caveat_note:
  ((.reachability_caveats // []) | map(select(type == "string") | gsub("-"; " ") | san)) as $labels |
  if ($labels | length) == 0 then
    ""
  else
    "\(nl)\(nl)Caveat: \($labels | join(", ")). A file this run did not fully read can hide the reference that would credit this, so verify before removing."
  end;
def workspace_context:
  if ((.used_in_workspaces // []) | length) > 0 then
    "\(nl)\(nl)Imported in other workspaces: " + (.used_in_workspaces | map(san) | join(", "))
  else
    ""
  end;
def dependency_action(pkg):
  if ((.used_in_workspaces // []) | length) > 0 then
    "Move this dependency to the consuming workspace package.json."
  else
    "Run: \(remove_cmd(pkg))"
  end;
[
  (.unused_files[]? |
    "::\(lvl("warning")) file=\(.path | prop),title=Unused file::This file is not imported by any other module and unreachable from entry points.\(nl)Consider removing it or importing it where needed.\(caveat_note)"),
  (.unused_exports[]? |
    "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Unused export::\(if .is_re_export then "Re-exported" else "Exported" end) \(if .is_type_only then "type" else "value" end) '\(.export_name | san)' is never imported by other modules.\(nl)\(nl)If this export is part of a public API, consider adding it to the entry configuration.\(nl)Otherwise, remove the export keyword or delete the declaration.\(caveat_note)"),
  (.unused_types[]? |
    "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Unused type::\(if .is_re_export then "Re-exported" else "Exported" end) type '\(.export_name | san)' is never imported by other modules.\(nl)\(nl)If only used internally, remove the export keyword."),
  (.private_type_leaks[]? |
    "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Private type leak::Export '\(.export_name | san)' references private type '\(.type_name | san)'.\(nl)\(nl)Export the referenced type or remove it from the public signature."),
  (.unused_dependencies[]? |
    "::\(lvl("warning")) file=\(.path | prop)\(if .line > 0 then ",line=\(.line | n(1))" else "" end),title=Unused dependency::Package '\(.package_name | san)' is listed in dependencies but never imported by this package.\(workspace_context)\(nl)\(nl)\(dependency_action(.package_name | san))\(caveat_note)"),
  (.unused_dev_dependencies[]? |
    "::\(lvl("warning")) file=\(.path | prop)\(if .line > 0 then ",line=\(.line | n(1))" else "" end),title=Unused devDependency::Package '\(.package_name | san)' is listed in devDependencies but never imported by this package.\(workspace_context)\(nl)\(nl)\(dependency_action(.package_name | san))\(caveat_note)"),
  (.unused_optional_dependencies[]? |
    "::\(lvl("warning")) file=\(.path | prop)\(if .line > 0 then ",line=\(.line | n(1))" else "" end),title=Unused optionalDependency::Package '\(.package_name | san)' is listed in optionalDependencies but never imported by this package.\(workspace_context)\(nl)\(nl)\(dependency_action(.package_name | san))\(caveat_note)"),
  (.unused_enum_members[]? |
    "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Unused enum member::Enum member '\(.parent_name | san).\(.member_name | san)' is never referenced in the codebase.\(nl)\(nl)Consider removing it to keep the enum minimal."),
  (.unused_class_members[]? |
    "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Unused class member::Class member '\(.parent_name | san).\(.member_name | san)' is never referenced.\(nl)\(nl)Consider removing it or marking it as private."),
  (.unused_namespace_members[]? |
    "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Unused namespace member::Namespace member '\(.parent_name | san).\(.member_name | san)' is never referenced.\(nl)\(nl)Consider removing it, or removing its export keyword when only the namespace body uses it."),
  (.unused_protected_class_members[]? |
    "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Unused protected class member::Protected class member '\(.parent_name | san).\(.member_name | san)' is never referenced by its class or a subclass.\(nl)\(nl)Consider removing it or marking it as private."),
  (.namespace_escapes[]? |
    "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Namespace escape::namespace \(.local_name | san) \(if .reason == "re-exported-binding" then "is re-exported as a whole object" elif .reason == "no-member-read" then "has no member read by name" else "is used as a whole value" end); \(.hidden_exports | n(0)) \(if (.hidden_exports | n(0)) == 1 then "export" else "exports" end) of \(.module | san) \(if (.hidden_exports | n(0)) == 1 then "is" else "are" end) not checked.\(nl)\(nl)Read the members by name, or suppress the import with // fallow-ignore-next-line namespace-escape."),
  (.test_only_exports[]? |
    ((.test_importers.files // [] | length) + (.test_importers.remaining | n(0))) as $count |
    "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Test-only export::\(if .is_type_only then "type export" else "export" end) \(.export_name | san) is used only by \($count) test-side \(if $count == 1 then "file" else "files" end).\(nl)\(nl)\(if .is_type_only then "Derive the type from the public API or move it into test code." else "Remove the export and its tests, or test through the public interface of the module." end) To keep it, suppress the line with // fallow-ignore-next-line test-only-export."),
  (.low_signal_tests[]? |
    "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Low-signal test::low-signal test (\(.category | san)): \(.evidence | san).\(nl)\(nl)Strengthen the test assertion or timing, or suppress the line with // fallow-ignore-next-line low-signal-test."),
  (.unused_store_members[]? |
    "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Unused store member::Store member '\(.parent_name | san).\(.member_name | san)' is never accessed by any consumer.\(nl)\(nl)Consider removing the unused store state, getter, or action."),
  (.unresolved_imports[]? |
    "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Unresolved import::Import '\(.specifier | san)' could not be resolved to a file or package.\(nl)\(nl)Check for typos, missing dependencies, or incorrect path aliases."),
  (.unlisted_dependencies[]? | (.package_name | san) as $pkg | lvl("warning") as $lvl | .imported_from[]? |
    "::\($lvl) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Unlisted dependency::Package '\($pkg)' is imported here but not listed in package.json.\(nl)\(nl)Run: \(add_cmd($pkg))"),
  (.unlisted_binaries[]? | (.binary_name | san) as $bin | lvl("warning") as $lvl | .used_in[]? |
    "::\($lvl) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Unlisted binary::Binary '\($bin)' runs here, but no installed or listed package provides it.\(nl)\(nl)Add the package that provides it to devDependencies, or add '\($bin)' to ignoreBinaries when the system provides it."),
  (.duplicate_exports[]? | (.export_name | san) as $name | lvl("warning") as $lvl | .locations as $locs | .locations[]? |
    "::\($lvl) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Duplicate export::Export '\($name)' is defined in \($locs | length) modules:\(nl)\($locs | map("  \u2022 " + (.path | san) + ":" + (.line | san)) | join(nl))\(nl)\(nl)This causes ambiguity for consumers. Keep one canonical location."),
  (.circular_dependencies[]? |
    "::\(lvl("warning")) file=\(.files[0] | prop)\(if .line > 0 then ",line=\(.line | n(1)),col=\((.col | n(0)) + 1)" else "" end),title=Circular dependency::Circular import chain detected:\(nl)\(.files | map(san) | join(" \u2192 ")) \u2192 \(.files[0] | san)\(nl)\(nl)Circular dependencies can cause initialization bugs and make code harder to reason about.\(nl)Consider extracting shared logic into a separate module."),
  (.re_export_cycles[]? | (.files | length) as $n | .files as $files | .kind as $kind |
    "::\(lvl("warning")) file=\($files[0] | prop),title=Re-export cycle::\(if $kind == "self-loop" then "Self-loop: this file re-exports from itself." else "Re-export cycle (" + ($n | tostring) + " files): " + ($files | map(san) | join(" <-> ")) + "." end)\(nl)\(nl)Chain propagation through the loop is a no-op, so imports through any member may silently come up empty.\(nl)\(if $kind == "self-loop" then "Remove the `export * from './'` (or equivalent) inside this file." else "Remove one `export * from` statement on any one member file to break the cycle." end)"),
  (.boundary_violations[]? |
    "::\(lvl("warning")) file=\(.from_path | prop)\(if .line > 0 then ",line=\(.line | n(1)),col=\((.col | n(0)) + 1)" else "" end),title=Boundary violation::Import from zone '\(.from_zone | san)' to zone '\(.to_zone | san)' is not allowed.\(nl)\(.from_path | san) -> \(.to_path | san)\(nl)\(nl)Route the import through an allowed zone or restructure the dependency."),
  (.boundary_coverage_violations[]? |
    "::\(lvl("warning")) file=\(.path | prop)\(if .line > 0 then ",line=\(.line | n(1)),col=\((.col | n(0)) + 1)" else "" end),title=Boundary coverage::File does not match any configured architecture boundary zone.\(nl)\(nl)Add the file to a zone pattern or allow-list it with boundaries.coverage.allowUnmatched."),
  (.boundary_call_violations[]? |
    "::\(lvl("warning")) file=\(.path | prop)\(if .line > 0 then ",line=\(.line | n(1)),col=\((.col | n(0)) + 1)" else "" end),title=Boundary call violation::Call to '\(.callee | san)' matches forbidden pattern '\(.pattern | san)' in zone '\(.zone | san)'.\(nl)\(nl)Move the call behind an allowed abstraction or adjust boundaries.calls.forbidden."),
  (.policy_violations[]? |
    "::\(if .severity == "error" then "error" else "warning" end) file=\(.path | prop)\(if .line > 0 then ",line=\(.line | n(1)),col=\((.col | n(0)) + 1)" else "" end),title=Policy violation::'\(.matched | san)' is banned by rule '\(.pack | san)/\(.rule_id | san)'.\(if .message then "\(nl)\(nl)\(.message | san)" else "" end)"),
  (.invalid_client_exports[]? |
    "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Invalid client export::Export '\(.export_name | san)' is not allowed in a \"\(.directive | san)\" file (Next.js server-only / route-config name).\(nl)\(nl)Move the server-only export to a non-client module, or remove the \"\(.directive | san)\" directive."),
  (.mixed_client_server_barrels[]? |
    "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Mixed client/server barrel::This barrel re-exports both a \"use client\" module ('\(.client_origin | san)') and a server-only module ('\(.server_origin | san)'); one import drags the other's directive across the boundary.\(nl)\(nl)Split the barrel so client and server-only modules are re-exported from separate entry points."),
  (.misplaced_directives[]? |
    "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Misplaced directive::Directive \"\(.directive | san)\" is not in the leading position, so the RSC bundler ignores it.\(nl)\(nl)Move the directive to the very top of the file, above every import."),
  (.unused_server_actions[]? |
    "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Unused server action::Server Action '\(.action_name | san)' in this \"use server\" file is referenced by no project code.\(nl)\(nl)The action stays POST-able, but nothing calls it. Remove it to shrink the action surface, or wire it up to a consumer."),
  (.route_collisions[]? |
    "::\(lvl("warning")) file=\(.path | prop),title=Route collision::This route file resolves to '\(.url | san)', also owned by \(.conflicting_paths | length) other file(s). Next.js fails the build because a URL can have only one owner.\(nl)\(nl)Move or merge one of the colliding files; route groups and parallel slots do not change the URL."),
  (.dynamic_segment_name_conflicts[]? |
    "::\(lvl("warning")) file=\(.path | prop),title=Dynamic segment conflict::Dynamic segments at '\(.position | san)' use different slug names (\(.conflicting_segments | join(", ") | san)). Next.js requires one consistent name per dynamic path.\(nl)\(nl)Rename the dynamic segments at this position to a single slug name."),
  (.unrendered_components[]? |
    "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Unrendered component::\(.framework | san) component '\(.component_name | san)' is reachable but rendered nowhere: no tag, no dynamic binding, no registration.\(nl)\(nl)Render it where it is needed, or remove the component and the re-export keeping it reachable."),
  (.unused_component_props[]? |
    "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Unused component prop::Prop '\(.prop_name | san)' on component '\(.component_name | san)' is referenced nowhere in its own component (neither script nor template).\(nl)\(nl)Remove the prop, or use it. If it is part of a deliberately-stable public API, suppress this finding."),
  (.unused_component_emits[]? |
    "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Unused component emit::Emit '\(.emit_name | san)' on component '\(.component_name | san)' is emitted nowhere in its own component.\(nl)\(nl)Remove the emit, or emit it. If it is part of a deliberately-stable public API, suppress this finding."),
  (.unused_component_inputs[]? |
    "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Unused component input::Input '\(.input_name | san)' on component '\(.component_name | san)' is read nowhere in its own component (neither class body nor template).\(nl)\(nl)Remove the input, or use it. If it is part of a deliberately-stable public API, suppress this finding."),
  (.unused_component_outputs[]? |
    "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Unused component output::Output '\(.output_name | san)' on component '\(.component_name | san)' is emitted nowhere in its own component.\(nl)\(nl)Remove the output, or emit it. If it is part of a deliberately-stable public API, suppress this finding."),
  (.duplicate_export_aliases[]? |
    "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Duplicate export alias::'\(.local_name | san)' is exported under several names: \((.export_names // []) | map(san) | join(", ")).\(nl)\(nl)Keep one export name, or add the names to ignoreExports when they are an intentional public API."),
  (.unused_effect_layers[]? |
    "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Unused Effect layer::Layer '\(.name | san)' is composed only into layers that nothing uses.\(nl)\(nl)Remove the unused consumer layers first, then this layer, or compose it into a layer that reaches a runtime."),
  (.unused_tagged_errors[]? |
    "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Unused tagged error::Tagged error '\(.name | san)' (tag '\(.tag | san)') is never constructed or failed with in the project.\(nl)\(nl)Fail with it where the condition occurs, or remove the class and its catchTag handlers."),
  (.unproduced_catch_tags[]? |
    "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Unproduced catch tag::No code in the project produces tag '\(.tag | san)', so this catchTag handler never runs.\(nl)\(nl)Remove the handler, or fail with the error where the condition occurs."),
  (.unused_svelte_events[]? |
    "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Unused Svelte event::Event '\(.event_name | san)' dispatched by component '\(.component_name | san)' is listened to nowhere in the project.\(nl)\(nl)Remove the dispatched event, or listen for it. If it is part of a deliberately-stable public API, suppress this finding."),
  (.unprovided_injects[]? |
    "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Unprovided inject::\(.framework | san) inject for key '\(.key_name | san)' has no matching provider in the project.\(nl)\(nl)Add a provide/setContext for this key, or remove the dead inject."),
  (.unused_load_data_keys[]? |
    "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),title=Unused load data key::Route data return key '\(.key_name | san)' is read by no consumer (no read in the route component, page.data or useLoaderData()).\(nl)\(nl)The key runs a real server fetch / DB cost per request for data nothing renders. Remove the key, or use it."),
  (.type_only_dependencies[]? |
    "::\(lvl("warning")) file=\(.path | prop)\(if .line > 0 then ",line=\(.line | n(1))" else "" end),title=Type-only dependency::Package '\(.package_name | san)' is only used via type imports.\(nl)\(nl)Move it from dependencies to devDependencies to reduce production bundle size."),
  (.test_only_dependencies[]? |
    "::\(lvl("warning")) file=\(.path | prop)\(if .line > 0 then ",line=\(.line | n(1))" else "" end),title=Test-only dependency::Package '\(.package_name | san)' is only imported from test or config files.\(nl)\(nl)Move it from dependencies to devDependencies to reduce production bundle size."),
  (.dev_dependencies_in_production[]? |
    "::\(lvl("warning")) file=\(.path | prop)\(if .line > 0 then ",line=\(.line | n(1))" else "" end),title=Dev dependency in production::Package '\(.package_name | san)' is a devDependency imported by production code at runtime.\(nl)\(nl)Move it from devDependencies to dependencies so a production-only install does not break at runtime."),
  (.stale_suppressions[]? |
    if .missing_reason == true then
      "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Suppression without a reason::This \(if .origin.type == "jsdoc_tag" then "@expected-unused tag" else "'\(.origin | marker_word)' comment" end)\(if .origin.finding_kind then " for '\(.origin.finding_kind | san)'" else "" end) has no reason.\(nl)\(nl)Add a human-authored reason after `--` on the same line."
    elif .origin.type == "jsdoc_tag" then
      "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Stale @expected-unused::The @expected-unused tag on '\(.origin.export_name | san)' is stale because the export is now used.\(nl)\(nl)Remove the @expected-unused tag."
    elif (.origin.kind_known == false) then
      "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Unknown suppression kind::'\((.origin.finding_kind // "") | san)' is not a recognized fallow rule. Other tokens on this '\(.origin | marker_word)' line still apply.\(nl)\(nl)Fix the typo or remove the unknown token."
    else
      "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),col=\((.col | n(0)) + 1),title=Stale suppression::This '\(.origin | marker_word)' comment\(if .origin.finding_kind then " for '\(.origin.finding_kind | san)'" else "" end) no longer matches any active finding.\(nl)\(nl)Remove the suppression comment to keep the codebase clean."
    end),
  (.unused_catalog_entries[]? |
    "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),title=Unused catalog entry::Catalog entry '\(.entry_name | san)' (catalog '\(.catalog_name | san)') is not referenced by any workspace package via the catalog: protocol.\(nl)\(nl)\(if ((.hardcoded_consumers // []) | length) > 0 then "Hardcoded consumers: " + (.hardcoded_consumers | map(san) | join(", ")) + ".\(nl)Switch them to catalog: before removing." else "Remove the entry from pnpm-workspace.yaml." end)"),
  (.empty_catalog_groups[]? |
    "::\(lvl("warning")) file=\(.path | prop),line=\(.line | n(1)),title=Empty catalog group::Catalog group '\(.catalog_name | san)' has no entries.\(nl)\(nl)Remove the empty group header from pnpm-workspace.yaml."),
  (.unresolved_catalog_references[]? |
    "::\(lvl("error")) file=\(.path | prop),line=\(.line | n(1)),title=Unresolved catalog reference::Package '\(.entry_name | san)' is referenced via `catalog:\(if .catalog_name == "default" then "" else (.catalog_name | san) end)` but \(if .catalog_name == "default" then "the default catalog" else "catalog '" + (.catalog_name | san) + "'" end) does not declare it. `pnpm install` will fail.\(nl)\(nl)\(if ((.available_in_catalogs // []) | length) > 0 then "Available in: " + (.available_in_catalogs | map(san) | join(", ")) + ".\(nl)Switch the reference to a catalog that declares this package, or add it to the named catalog." else "Add this package to the named catalog in pnpm-workspace.yaml, or remove the reference and pin a hardcoded version." end)"),
  (.unused_dependency_overrides[]? |
    "::\(lvl("warning")) file=\((.path // "") | prop),line=\(.line | n(0)),title=Unused dependency override::Override `\((.raw_key // "") | san)` forces `\((.target_package // "") | san)` to `\((.version_range // "") | san)` but no workspace package depends on `\((.target_package // "") | san)`.\(nl)\(nl)\(if .hint then (.hint | san) + ".\(nl)" else "" end)Delete the entry, or scope it under a real parent (`pkg>\((.target_package // "") | san)`) if it pins a transitive."),
  (.misconfigured_dependency_overrides[]? |
    "::\(lvl("error")) file=\((.path // "") | prop),line=\(.line | n(0)),title=Misconfigured dependency override::Override `\((.raw_key // "") | san)` -> `\((.raw_value // "") | san)` is malformed (\((.reason // "unparsable") | san)). `pnpm install` will reject this entry.\(nl)\(nl)Fix the key/value to match pnpm's override grammar, or remove the entry.")
] | .[]
