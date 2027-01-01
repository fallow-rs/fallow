//! The dead-code sections of the GitHub check summary.

use super::*;

#[expect(
    clippy::too_many_lines,
    reason = "keep the row templates in the order of the summary sections"
)]
pub(super) fn check_sections_core() -> Vec<SectionSpec> {
    vec![
        SectionSpec {
            name: "Unused files",
            key: "unused_files",
            header: "Files not reachable from any entry point.\n\n| File |\n|------|\n",
            row: |it| format!("| {}{} |", path_cell(it, "path"), caveat_cell_suffix(it)),
        },
        SectionSpec {
            name: "Unused exports",
            key: "unused_exports",
            header: "Exported symbols with no known consumers.\n\n| File | Line | Export |\n|------|-----:|--------|\n",
            row: |it| {
                format!(
                    "| {} | {} | {}{}{} |",
                    path_cell(it, "path"),
                    num(it, "line"),
                    code_cell(it, "export_name"),
                    if b(it, "is_re_export") {
                        " *(re-export)*"
                    } else {
                        ""
                    },
                    caveat_cell_suffix(it),
                )
            },
        },
        SectionSpec {
            name: "Unused types",
            key: "unused_types",
            header: "Type exports with no known consumers.\n\n| File | Line | Type |\n|------|-----:|------|\n",
            row: |it| {
                format!(
                    "| {} | {} | {}{} |",
                    path_cell(it, "path"),
                    num(it, "line"),
                    code_cell(it, "export_name"),
                    caveat_cell_suffix(it),
                )
            },
        },
        SectionSpec {
            name: "Private type leaks",
            key: "private_type_leaks",
            header: "Exported signatures that reference same-file private types.\n\n| File | Line | Export | Private type |\n|------|-----:|--------|--------------|\n",
            row: |it| {
                format!(
                    "| {} | {} | {} | {} |",
                    path_cell(it, "path"),
                    num(it, "line"),
                    code_cell(it, "export_name"),
                    code_cell(it, "type_name"),
                )
            },
        },
        SectionSpec {
            name: "Deprecated exports in use",
            key: "deprecated_exports_in_use",
            header: "Exports marked `@deprecated` that still have consumers.\n\n| File | Line | Export | Consumers |\n|------|-----:|--------|----------:|\n",
            row: |it| {
                format!(
                    "| {} | {} | {} | {} |",
                    path_cell(it, "path"),
                    num(it, "line"),
                    code_cell(it, "export_name"),
                    num(it, "consumer_count"),
                )
            },
        },
        SectionSpec {
            name: "Unused dependencies",
            key: "unused_dependencies",
            header: "Listed in `dependencies` but never imported by the declaring workspace.\n\n| Package | Imported elsewhere |\n|---------|--------------------|\n",
            row: |it| {
                format!(
                    "| {}{} | {} |",
                    code_cell(it, "package_name"),
                    caveat_cell_suffix(it),
                    check_workspace_context(it),
                )
            },
        },
        SectionSpec {
            name: "Unused devDependencies",
            key: "unused_dev_dependencies",
            header: "Listed in `devDependencies` but never imported or referenced by the declaring workspace.\n\n| Package | Imported elsewhere |\n|---------|--------------------|\n",
            row: |it| {
                format!(
                    "| {}{} | {} |",
                    code_cell(it, "package_name"),
                    caveat_cell_suffix(it),
                    check_workspace_context(it),
                )
            },
        },
        SectionSpec {
            name: "Unused optionalDependencies",
            key: "unused_optional_dependencies",
            header: "Listed in `optionalDependencies` but never imported by the declaring workspace.\n\n| Package | Imported elsewhere |\n|---------|--------------------|\n",
            row: |it| {
                format!(
                    "| {}{} | {} |",
                    code_cell(it, "package_name"),
                    caveat_cell_suffix(it),
                    check_workspace_context(it),
                )
            },
        },
        SectionSpec {
            name: "Unused enum members",
            key: "unused_enum_members",
            header: "Enum members never referenced outside their declaration.\n\n| File | Line | Enum | Member |\n|------|-----:|------|--------|\n",
            row: member_row,
        },
        SectionSpec {
            name: "Unused class members",
            key: "unused_class_members",
            header: "Class methods or properties that no code uses, also not through `this`.\n\n| File | Line | Class | Member |\n|------|-----:|-------|--------|\n",
            row: member_row,
        },
        SectionSpec {
            name: "Unused store members",
            key: "unused_store_members",
            header: "Pinia store members (state, getter, action) never accessed by any consumer.\n\n| File | Line | Store | Member |\n|------|-----:|-------|--------|\n",
            row: member_row,
        },
        SectionSpec {
            name: "Unused protected class members",
            key: "unused_protected_class_members",
            header: "Protected class members that neither the class nor a subclass reads.\n\n| File | Line | Class | Member |\n|------|-----:|-------|--------|\n",
            row: member_row,
        },
        SectionSpec {
            name: "Unused frozen object members",
            key: "unused_frozen_object_members",
            header: "Static keys of internal `Object.freeze` literal maps that no code reads.\n\n| File | Line | Object | Key |\n|------|-----:|--------|-----|\n",
            row: member_row,
        },
        SectionSpec {
            name: "Namespace escapes",
            key: "namespace_escapes",
            header: "Namespace imports used as a whole value, so fallow does not check the exports of the module.\n\n| File | Line | Binding | Module | Hidden exports |\n|------|-----:|---------|--------|---------------:|\n",
            row: |it| {
                format!(
                    "| {} | {} | {} | {} | {} |",
                    path_cell(it, "path"),
                    num(it, "line"),
                    code_cell(it, "local_name"),
                    code_cell(it, "module"),
                    num(it, "hidden_exports"),
                )
            },
        },
        SectionSpec {
            name: "Test-only exports",
            key: "test_only_exports",
            header: "Exports that only test-side files use. Production code does not use them.\n\n| File | Line | Export | Colocated |\n|------|-----:|--------|-----------|\n",
            row: |it| {
                format!(
                    "| {} | {} | {} | {} |",
                    path_cell(it, "path"),
                    num(it, "line"),
                    code_cell(it, "export_name"),
                    if it["colocated_only"].as_bool() == Some(true) {
                        "yes"
                    } else {
                        "no"
                    },
                )
            },
        },
        SectionSpec {
            name: "Test-only files",
            key: "test_only_files",
            header: "Non-test source files reachable only from test-side files.\n\n| File | Colocated |\n|------|-----------|\n",
            row: |it| {
                format!(
                    "| {} | {} |",
                    path_cell(it, "path"),
                    if it["colocated_only"].as_bool() == Some(true) {
                        "yes"
                    } else {
                        "no"
                    },
                )
            },
        },
        SectionSpec {
            name: "Unconsumed workspace exports",
            key: "unconsumed_workspace_exports",
            header: "Private workspace `package.json#exports` subpaths not imported by any other workspace.\n\n| File | Line | Package | Subpath | Target |\n|------|-----:|---------|---------|--------|\n",
            row: |it| {
                format!(
                    "| {} | {} | {} | {} | {} |",
                    path_cell(it, "path"),
                    num(it, "line"),
                    code_cell(it, "package_name"),
                    code_cell(it, "subpath"),
                    code_cell(it, "target"),
                )
            },
        },
        SectionSpec {
            name: "Unused package imports",
            key: "unused_package_imports",
            header: "Unused `#...` keys in `package.json#imports`.\n\n| File | Line | Package | Specifier | Target |\n|------|-----:|---------|-----------|--------|\n",
            row: |it| {
                format!(
                    "| {} | {} | {} | {} | {} |",
                    path_cell(it, "path"),
                    num(it, "line"),
                    code_cell(it, "package_name"),
                    code_cell(it, "specifier"),
                    code_cell(it, "target"),
                )
            },
        },
        SectionSpec {
            name: "Missing package targets",
            key: "missing_package_targets",
            header: "Missing local target files referenced by `package.json#imports` or `package.json#exports`.\n\n| File | Line | Field | Specifier | Target |\n|------|-----:|-------|-----------|--------|\n",
            row: |it| {
                format!(
                    "| {} | {} | {} | {} | {} |",
                    path_cell(it, "path"),
                    num(it, "line"),
                    code_cell(it, "field"),
                    code_cell(it, "specifier"),
                    code_cell(it, "target"),
                )
            },
        },
        SectionSpec {
            name: "Low-signal tests",
            key: "low_signal_tests",
            header: "Tests that provide weak or noisy verification signal.\n\n| File | Line | Category | Evidence |\n|------|-----:|----------|----------|\n",
            row: |it| {
                format!(
                    "| {} | {} | {} | {} |",
                    path_cell(it, "path"),
                    num(it, "line"),
                    code_cell(it, "category"),
                    code_cell(it, "evidence"),
                )
            },
        },
        SectionSpec {
            name: "Missing unique constraints",
            key: "missing_unique_constraints",
            header: "Creates that check for an existing row, while no unique constraint covers the checked fields.\n\n| File | Line | Model | Fields | Schema |\n|------|-----:|-------|--------|--------|\n",
            row: |it| {
                format!(
                    "| {} | {} | {} | {} | {} |",
                    path_cell(it, "path"),
                    num(it, "line"),
                    code_cell(it, "model"),
                    backtick_join(it, "fields"),
                    path_cell(it, "schema_path"),
                )
            },
        },
        SectionSpec {
            name: "Unused namespace members",
            key: "unused_namespace_members",
            header: "Exported members of an exported TypeScript namespace that no code reads.\n\n| File | Line | Namespace | Member |\n|------|-----:|-----------|--------|\n",
            row: member_row,
        },
        SectionSpec {
            name: "Unresolved imports",
            key: "unresolved_imports",
            header: "Import paths that could not be resolved - check for missing packages or broken paths.\n\n| File | Line | Import |\n|------|-----:|--------|\n",
            row: |it| {
                format!(
                    "| {} | {} | {} |",
                    path_cell(it, "path"),
                    num(it, "line"),
                    code_cell(it, "specifier"),
                )
            },
        },
        SectionSpec {
            name: "Unlisted dependencies",
            key: "unlisted_dependencies",
            header: "Packages imported in code but missing from `package.json`.\n\n| Package | Used in |\n|---------|--------|\n",
            row: |it| {
                let sites: Vec<&Value> = arr(it, "imported_from").collect();
                let cell = if sites.is_empty() {
                    String::new()
                } else {
                    let shown = sites
                        .iter()
                        .take(3)
                        .map(|site| rel_path_line_cell(site, "path"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let more = if sites.len() > 3 {
                        format!(" *+{} more*", sites.len() - 3)
                    } else {
                        String::new()
                    };
                    format!("{shown}{more}")
                };
                format!("| {} | {cell} |", code_cell(it, "package_name"))
            },
        },
        SectionSpec {
            name: "Unlisted binaries",
            key: "unlisted_binaries",
            header: "Binaries that scripts or process calls run, but that no installed package provides.\n\n| Binary | Used in |\n|--------|--------|\n",
            row: |it| {
                let sites: Vec<&Value> = arr(it, "used_in").collect();
                let shown = sites
                    .iter()
                    .take(3)
                    .map(|site| rel_path_line_cell(site, "path"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let more = if sites.len() > 3 {
                    format!(" *+{} more*", sites.len() - 3)
                } else {
                    String::new()
                };
                format!("| {} | {shown}{more} |", code_cell(it, "binary_name"))
            },
        },
        SectionSpec {
            name: "Duplicate exports",
            key: "duplicate_exports",
            header: "Same export name defined in multiple files - barrel re-exports may resolve ambiguously.\n\n| Export | Locations |\n|--------|-----------|\n",
            row: |it| {
                let locations: Vec<&Value> = arr(it, "locations").collect();
                let shown = locations
                    .iter()
                    .take(3)
                    .map(|location| rel_path_line_cell(location, "path"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let more = if locations.len() > 3 {
                    format!(" *+{} more*", locations.len() - 3)
                } else {
                    String::new()
                };
                format!("| {} | {shown}{more} |", code_cell(it, "export_name"))
            },
        },
        SectionSpec {
            name: "Circular dependencies",
            key: "circular_dependencies",
            header: "Import cycles that can cause initialization failures and prevent tree-shaking.\n\n| Cycle | Length |\n|-------|-------:|\n",
            row: |it| {
                let cycle = arr(it, "files")
                    .filter_map(Value::as_str)
                    .map(|file| markdown_table_code_span(&display_summary_path(file)))
                    .collect::<Vec<_>>()
                    .join(" \u{2192} ");
                format!("| {cycle} | {} |", num(it, "length"))
            },
        },
    ]
}

pub(super) fn stale_suppression_description(it: &Value) -> String {
    let origin = &it["origin"];
    if s(origin, "type") == "jsdoc_tag" {
        return format!("`@expected-unused` on {}", code_cell(origin, "export_name"));
    }
    let Some(kind) = origin["finding_kind"].as_str() else {
        return "blanket".to_owned();
    };
    let cell = markdown_table_code_span(kind);
    if origin["kind_known"] != false {
        return cell;
    }
    match fallow_types::suppress::suppression_suggestion(kind) {
        Some(hint) => format!(
            "unknown kind {cell}. Did you mean {}?",
            markdown_table_code_span(&hint)
        ),
        None => format!("unknown kind {cell}"),
    }
}

// Dead-code category table (shared by check summary and combined breakdown).
// Labels, result keys, and finding codes come from the finding registry.

pub(super) const DEAD_CODE_CATEGORIES: &[(&str, &str, &str)] = &[
    ("Prop drilling", "prop_drilling_chains", "prop-drilling"),
    ("Thin wrappers", "thin_wrappers", "thin-wrapper"),
    (
        "Duplicate prop shapes",
        "duplicate_prop_shapes",
        "duplicate-prop-shape",
    ),
    ("Unused files", "unused_files", "unused-file"),
    ("Unused exports", "unused_exports", "unused-export"),
    ("Unused types", "unused_types", "unused-type"),
    (
        "Private type leaks",
        "private_type_leaks",
        "private-type-leak",
    ),
    (
        "Deprecated exports in use",
        "deprecated_exports_in_use",
        "deprecated-export-in-use",
    ),
    (
        "Unused dependencies",
        "unused_dependencies",
        "unused-dependency",
    ),
    (
        "Unused devDependencies",
        "unused_dev_dependencies",
        "unused-dev-dependency",
    ),
    (
        "Unused optionalDependencies",
        "unused_optional_dependencies",
        "unused-optional-dependency",
    ),
    (
        "Unused enum members",
        "unused_enum_members",
        "unused-enum-member",
    ),
    (
        "Unused class members",
        "unused_class_members",
        "unused-class-member",
    ),
    (
        "Unused store members",
        "unused_store_members",
        "unused-store-member",
    ),
    (
        "Unused namespace members",
        "unused_namespace_members",
        "unused-namespace-member",
    ),
    (
        "Unused protected class members",
        "unused_protected_class_members",
        "unused-protected-class-member",
    ),
    (
        "Unused frozen object members",
        "unused_frozen_object_members",
        "unused-frozen-object-member",
    ),
    ("Namespace escapes", "namespace_escapes", "namespace-escape"),
    ("Test-only exports", "test_only_exports", "test-only-export"),
    ("Test-only files", "test_only_files", "test-only-file"),
    (
        "Unconsumed workspace exports",
        "unconsumed_workspace_exports",
        "unconsumed-workspace-export",
    ),
    (
        "Unused package imports",
        "unused_package_imports",
        "unused-package-import",
    ),
    (
        "Missing package targets",
        "missing_package_targets",
        "missing-package-target",
    ),
    ("Low-signal tests", "low_signal_tests", "low-signal-test"),
    (
        "Missing unique constraints",
        "missing_unique_constraints",
        "missing-unique-constraint",
    ),
    (
        "Unresolved imports",
        "unresolved_imports",
        "unresolved-import",
    ),
    (
        "Unlisted dependencies",
        "unlisted_dependencies",
        "unlisted-dependency",
    ),
    ("Unlisted binaries", "unlisted_binaries", "unlisted-binary"),
    ("Duplicate exports", "duplicate_exports", "duplicate-export"),
    (
        "Duplicate export aliases",
        "duplicate_export_aliases",
        "duplicate-export-alias",
    ),
    (
        "Circular dependencies",
        "circular_dependencies",
        "circular-dependency",
    ),
    ("Re-export cycles", "re_export_cycles", "re-export-cycle"),
    ("Package cycles", "package_cycles", "package-cycle"),
    (
        "Boundary violations",
        "boundary_violations",
        "boundary-violation",
    ),
    (
        "Boundary coverage",
        "boundary_coverage_violations",
        "boundary-coverage",
    ),
    (
        "Boundary calls",
        "boundary_call_violations",
        "boundary-call-violation",
    ),
    ("Policy violations", "policy_violations", "policy-violation"),
    (
        "Invalid client exports",
        "invalid_client_exports",
        "invalid-client-export",
    ),
    (
        "Mixed client/server barrels",
        "mixed_client_server_barrels",
        "mixed-client-server-barrel",
    ),
    (
        "Misplaced directives",
        "misplaced_directives",
        "misplaced-directive",
    ),
    (
        "Unused server actions",
        "unused_server_actions",
        "unused-server-action",
    ),
    ("Route collisions", "route_collisions", "route-collision"),
    (
        "Dynamic segment conflicts",
        "dynamic_segment_name_conflicts",
        "dynamic-segment-name-conflict",
    ),
    (
        "Unrendered components",
        "unrendered_components",
        "unrendered-component",
    ),
    (
        "Unused component props",
        "unused_component_props",
        "unused-component-prop",
    ),
    (
        "Absent optional component props",
        "absent_component_props",
        "absent-component-prop",
    ),
    (
        "Constant parameters",
        "constant_parameters",
        "constant-parameter",
    ),
    (
        "Unused return keys",
        "unused_return_keys",
        "unused-return-key",
    ),
    (
        "Unused argument keys",
        "unused_argument_keys",
        "unused-argument-key",
    ),
    (
        "Absent component slots",
        "absent_component_slots",
        "absent-component-slot",
    ),
    (
        "Absent component listeners",
        "absent_component_listeners",
        "absent-component-listener",
    ),
    (
        "Unused component emits",
        "unused_component_emits",
        "unused-component-emit",
    ),
    (
        "Unused component inputs",
        "unused_component_inputs",
        "unused-component-input",
    ),
    (
        "Unused component outputs",
        "unused_component_outputs",
        "unused-component-output",
    ),
    (
        "Unused Svelte events",
        "unused_svelte_events",
        "unused-svelte-event",
    ),
    (
        "Unused Effect layers",
        "unused_effect_layers",
        "unused-effect-layer",
    ),
    (
        "Unused tagged errors",
        "unused_tagged_errors",
        "unused-tagged-error",
    ),
    (
        "Unproduced catch tags",
        "unproduced_catch_tags",
        "unproduced-catch-tag",
    ),
    (
        "Unprovided injects",
        "unprovided_injects",
        "unprovided-inject",
    ),
    (
        "Writes outside a transaction",
        "writes_outside_transaction",
        "write-outside-transaction",
    ),
    (
        "Unused load data keys",
        "unused_load_data_keys",
        "unused-load-data-key",
    ),
    (
        "Type-only dependencies",
        "type_only_dependencies",
        "type-only-dependency",
    ),
    (
        "Test-only dependencies",
        "test_only_dependencies",
        "test-only-dependency",
    ),
    (
        "Dev dependencies used in production",
        "dev_dependencies_in_production",
        "dev-dependency-in-production",
    ),
    (
        "Stale suppressions",
        "stale_suppressions",
        "stale-suppression",
    ),
    (
        "Unused catalog entries",
        "unused_catalog_entries",
        "unused-catalog-entry",
    ),
    (
        "Empty catalog groups",
        "empty_catalog_groups",
        "empty-catalog-group",
    ),
    (
        "Unresolved catalog references",
        "unresolved_catalog_references",
        "unresolved-catalog-reference",
    ),
    (
        "Unused dependency overrides",
        "unused_dependency_overrides",
        "unused-dependency-override",
    ),
    (
        "Misconfigured dependency overrides",
        "misconfigured_dependency_overrides",
        "misconfigured-dependency-override",
    ),
];
