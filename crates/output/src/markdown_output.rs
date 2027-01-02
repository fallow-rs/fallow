#[path = "markdown_caller_review.rs"]
mod caller_review;

use std::fmt::Write;
use std::path::Path;

use fallow_types::duplication::DuplicationReport;
use fallow_types::output_dead_code::*;
use fallow_types::results::{AnalysisResults, UnusedExport, UnusedMember};

use crate::{ResultGroup, markdown_code_span, markdown_table_code_span, normalize_uri};

fn relative_path<'a>(path: &'a Path, root: &Path) -> &'a Path {
    path.strip_prefix(root).unwrap_or(path)
}

fn plural(count: usize) -> &'static str {
    if count == 1 { "" } else { "s" }
}

/// Escape text that can hold a name, a path or an owner of the analyzed
/// project, so none of it becomes a link, an image, HTML or a mention.
fn escape_markdown_prose(s: &str) -> String {
    crate::markdown_table_prose(s)
}

/// Escape every character that inline markdown treats as syntax, so free
/// text from a source comment renders as plain text. A code host also makes
/// no mention and no issue link of it.
fn escape_markdown_inline(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let text = crate::display_text(s);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if matches!(
            c,
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '|' | '#' | '&'
        ) {
            out.push('\\');
        }
        out.push(c);
        if crate::markdown_prose::starts_reference(c, chars.peek().copied()) {
            out.push_str(crate::markdown_prose::REFERENCE_BREAK);
        }
    }
    out
}

#[path = "markdown_members.rs"]
mod members;
use members::push_markdown_member_sections;
#[path = "markdown_architecture.rs"]
mod architecture;
pub use architecture::build_markdown;

#[path = "markdown_output_boundary.rs"]
mod boundary_render;
use boundary_render::format_markdown_boundary_violation;

/// One line that names the findings the cascade filter hid. Markdown has no
/// entry for a hidden finding, so this line is the only sign of them.
fn push_cascade_note(out: &mut String, hidden: usize) {
    if hidden == 0 {
        return;
    }
    if !out.ends_with("\n\n") {
        out.push('\n');
    }
    let verb = if hidden == 1 { "is" } else { "are" };
    let _ = writeln!(
        out,
        "_{hidden} finding{} in unused files {verb} hidden; use `--show-cascade` to list them._",
        plural(hidden)
    );
}

/// The number of advisory component health signals in `results`. These do not
/// count toward `total_findings`, but the report lists them.
fn health_signal_count(results: &AnalysisResults) -> usize {
    results.prop_drilling_chains.len() - results.enforced_prop_drilling_count()
        + results.thin_wrappers.len()
        + results.duplicate_prop_shapes.len()
}

fn push_markdown_sections(out: &mut String, results: &AnalysisResults, root: &Path) {
    let report = crate::ReportFindings::new(results, root);
    let results = report.details();
    push_markdown_primary_sections(out, results, root);
    push_markdown_import_sections(out, results, root);
    push_markdown_dependency_detail_sections(out, results, root);
    push_markdown_graph_sections(out, results, &|path| markdown_relative_path(path, root));
    push_markdown_catalog_sections(out, results, &|path| markdown_relative_path(path, root));
    if !report.generated.is_empty() {
        out.push_str("### Generated files\n\n");
        for (path, counts) in report.generated {
            let _ = writeln!(out, "- {} ({counts})", markdown_code_span(&path));
        }
        out.push_str("\nUse `--format json` for individual findings.\n\n");
    }
}

fn markdown_relative_path(path: &Path, root: &Path) -> String {
    normalize_uri(&relative_path(path, root).display().to_string())
}

fn push_markdown_primary_sections(out: &mut String, results: &AnalysisResults, root: &Path) {
    markdown_section(out, &results.unused_files, "Unused files", |file| {
        vec![format!(
            "- {}{}",
            markdown_code_span(&markdown_relative_path(&file.file.path, root)),
            markdown_caveat_suffix(&file.reachability_caveats)
        )]
    });

    markdown_grouped_section(
        out,
        &results.unused_exports,
        "Unused exports",
        root,
        |e| e.export.path.as_path(),
        |e: &UnusedExportFinding| format_export(&e.export, &e.reachability_caveats),
    );

    markdown_grouped_section(
        out,
        &results.unused_types,
        "Unused type exports",
        root,
        |e| e.export.path.as_path(),
        |e: &UnusedTypeFinding| format_export(&e.export, &e.reachability_caveats),
    );

    markdown_grouped_section(
        out,
        &results.private_type_leaks,
        "Private type leaks",
        root,
        |e| e.leak.path.as_path(),
        format_private_type_leak,
    );

    markdown_grouped_section(
        out,
        &results.deprecated_exports_in_use,
        "Deprecated exports in use",
        root,
        |e| e.export.path.as_path(),
        format_deprecated_export_in_use,
    );

    push_markdown_dependency_sections(out, results, root);
    push_markdown_member_sections(out, results, root);
}

fn push_markdown_import_sections(out: &mut String, results: &AnalysisResults, root: &Path) {
    markdown_grouped_section(
        out,
        &results.unresolved_imports,
        "Unresolved imports",
        root,
        |i| i.import.path.as_path(),
        |i| {
            format!(
                ":{} {}",
                i.import.line,
                markdown_code_span(&i.import.specifier)
            )
        },
    );

    markdown_section(
        out,
        &results.unlisted_dependencies,
        "Unlisted dependencies",
        |dep| vec![format!("- {}", markdown_code_span(&dep.dep.package_name))],
    );

    markdown_section(
        out,
        &results.unlisted_binaries,
        "Unlisted binaries",
        |binary| {
            let sites: Vec<String> = binary
                .binary
                .used_in
                .iter()
                .map(|site| {
                    markdown_code_span(&format!(
                        "{}:{}",
                        markdown_relative_path(&site.path, root),
                        site.line
                    ))
                })
                .collect();
            vec![format!(
                "- {} used in {}",
                markdown_code_span(&binary.binary.binary_name),
                sites.join(", ")
            )]
        },
    );

    markdown_section(
        out,
        &results.duplicate_export_aliases,
        "Duplicate export aliases",
        |f| {
            vec![format!(
                "- {}:{} {} is exported as {}",
                markdown_code_span(&markdown_relative_path(&f.alias.path, root)),
                f.alias.line,
                markdown_code_span(&f.alias.local_name),
                f.alias
                    .export_names
                    .iter()
                    .map(|name| markdown_code_span(name))
                    .collect::<Vec<_>>()
                    .join(", "),
            )]
        },
    );

    markdown_section(
        out,
        &results.duplicate_exports,
        "Duplicate exports",
        |dup| {
            let locations: Vec<String> = dup
                .export
                .locations
                .iter()
                .map(|loc| markdown_code_span(&markdown_relative_path(&loc.path, root)))
                .collect();
            vec![format!(
                "- {} in {}",
                markdown_code_span(&dup.export.export_name),
                locations.join(", ")
            )]
        },
    );
}

fn push_markdown_dependency_sections(out: &mut String, results: &AnalysisResults, root: &Path) {
    markdown_section(
        out,
        &results.unused_dependencies,
        "Unused dependencies",
        |dep| {
            format_dependency(
                &dep.dep.package_name,
                &dep.dep.path,
                &dep.dep.used_in_workspaces,
                root,
                &dep.reachability_caveats,
            )
        },
    );
    markdown_section(
        out,
        &results.unused_dev_dependencies,
        "Unused devDependencies",
        |dep| {
            format_dependency(
                &dep.dep.package_name,
                &dep.dep.path,
                &dep.dep.used_in_workspaces,
                root,
                &dep.reachability_caveats,
            )
        },
    );
    markdown_section(
        out,
        &results.unused_optional_dependencies,
        "Unused optionalDependencies",
        |dep| {
            format_dependency(
                &dep.dep.package_name,
                &dep.dep.path,
                &dep.dep.used_in_workspaces,
                root,
                &dep.reachability_caveats,
            )
        },
    );
}

fn push_markdown_dependency_detail_sections(
    out: &mut String,
    results: &AnalysisResults,
    root: &Path,
) {
    markdown_section(
        out,
        &results.type_only_dependencies,
        "Type-only dependencies (consider moving to devDependencies)",
        |dep| format_dependency(&dep.dep.package_name, &dep.dep.path, &[], root, &[]),
    );
    markdown_section(
        out,
        &results.test_only_dependencies,
        "Test-only production dependencies (consider moving to devDependencies)",
        |dep| format_dependency(&dep.dep.package_name, &dep.dep.path, &[], root, &[]),
    );
    markdown_section(
        out,
        &results.dev_dependencies_in_production,
        "Dev dependencies used in production (consider moving to dependencies)",
        |dep| format_dependency(&dep.dep.package_name, &dep.dep.path, &[], root, &[]),
    );
}

fn push_markdown_graph_sections(
    out: &mut String,
    results: &AnalysisResults,
    rel: &dyn Fn(&Path) -> String,
) {
    push_markdown_structure_sections(out, results, rel);
    push_markdown_framework_sections(out, results, rel);
    push_markdown_component_sections(out, results, rel);
    push_markdown_component_health_sections(out, results, rel);
    push_markdown_suppression_sections(out, &results.stale_suppressions, rel);
}

/// The opt-in React/Preact component health signals. Advisory findings do not count
/// toward `total_findings`, but the other full reports list them.
fn push_markdown_component_health_sections(
    out: &mut String,
    results: &AnalysisResults,
    rel: &dyn Fn(&Path) -> String,
) {
    markdown_section(out, &results.prop_drilling_chains, "Prop drilling", |c| {
        format_markdown_prop_drilling_chain(c, rel)
    });
    markdown_section(out, &results.thin_wrappers, "Thin wrappers", |w| {
        let w = &w.wrapper;
        vec![format!(
            "- {}:{} {} is a thin wrapper around {} (candidate for inlining at call sites or deleting)",
            markdown_code_span(&rel(&w.file)),
            w.line,
            markdown_code_span(&w.component),
            markdown_code_span(&w.child_component),
        )]
    });
    markdown_section(
        out,
        &results.duplicate_prop_shapes,
        "Duplicate prop shapes",
        |d| {
            let d = &d.shape;
            vec![format!(
                "- {}:{} {} shares an identical prop shape {} with {} other component(s) (extract a shared Props type)",
                markdown_code_span(&rel(&d.file)),
                d.line,
                markdown_code_span(&d.component),
                markdown_code_span(&format!("{{{}}}", d.shape.join(", "))),
                d.group_size.saturating_sub(1),
            )]
        },
    );
}

fn format_markdown_prop_drilling_chain(
    entry: &PropDrillingChainFinding,
    rel: &dyn Fn(&Path) -> String,
) -> Vec<String> {
    let c = &entry.chain;
    let (path, line) = c
        .hops
        .first()
        .map_or((String::new(), 0), |hop| (rel(&hop.file), hop.line));
    let trail = c
        .hops
        .iter()
        .map(|hop| escape_markdown_prose(&hop.component))
        .collect::<Vec<_>>()
        .join(" \u{2192} ");
    vec![format!(
        "- {}:{line} {} is forwarded unused through {trail} (depth {}); colocate the consumer or lift it to a context at a mid-chain hop",
        markdown_code_span(&path),
        markdown_code_span(&c.prop),
        c.depth,
    )]
}

fn push_markdown_structure_sections(
    out: &mut String,
    results: &AnalysisResults,
    rel: &dyn Fn(&Path) -> String,
) {
    markdown_section(
        out,
        &results.circular_dependencies,
        "Circular dependencies",
        |cycle| format_markdown_circular_dependency(cycle, rel),
    );
    markdown_section(
        out,
        &results.re_export_cycles,
        "Re-export cycles",
        |cycle| format_markdown_re_export_cycle(cycle, rel),
    );
    markdown_section(out, &results.package_cycles, "Package cycles", |cycle| {
        format_markdown_package_cycle(cycle, rel)
    });
    markdown_section(
        out,
        &results.boundary_violations,
        "Boundary violations",
        |v| format_markdown_boundary_violation(v, rel),
    );
    markdown_section(
        out,
        &results.boundary_coverage_violations,
        "Boundary coverage",
        |v| format_markdown_boundary_coverage(v, rel),
    );
    markdown_section(
        out,
        &results.boundary_call_violations,
        "Boundary calls",
        |v| format_markdown_boundary_call(v, rel),
    );
    markdown_section(out, &results.policy_violations, "Policy violations", |v| {
        format_markdown_policy_violation(v, rel)
    });
}

fn push_markdown_framework_sections(
    out: &mut String,
    results: &AnalysisResults,
    rel: &dyn Fn(&Path) -> String,
) {
    markdown_section(
        out,
        &results.invalid_client_exports,
        "Invalid client exports",
        |e| format_markdown_invalid_client_export(e, rel),
    );
    markdown_section(
        out,
        &results.mixed_client_server_barrels,
        "Mixed client/server barrels",
        |b| format_markdown_mixed_client_server_barrel(b, rel),
    );
    markdown_section(
        out,
        &results.misplaced_directives,
        "Misplaced directives",
        |d| format_markdown_misplaced_directive(d, rel),
    );
    markdown_section(out, &results.route_collisions, "Route collisions", |c| {
        format_markdown_route_collision(c, rel)
    });
    markdown_section(
        out,
        &results.dynamic_segment_name_conflicts,
        "Dynamic segment conflicts",
        |c| format_markdown_dynamic_segment_name_conflict(c, rel),
    );
    markdown_section(
        out,
        &results.unprovided_injects,
        "Unprovided injects",
        |i| format_markdown_unprovided_inject(i, rel),
    );
    markdown_section(
        out,
        &results.writes_outside_transaction,
        "Writes outside a transaction",
        |w| format_markdown_write_outside_transaction(w, rel),
    );
}

/// Push the Effect sections: unused layers, unused tagged errors and
/// unproduced catch tags.
fn push_markdown_effect_sections(
    out: &mut String,
    results: &AnalysisResults,
    rel: &dyn Fn(&Path) -> String,
) {
    markdown_section(
        out,
        &results.unused_effect_layers,
        "Unused Effect layers",
        |f| {
            vec![format!(
                "- {}:{} {} is composed only into layers that nothing uses ({})",
                markdown_code_span(&rel(&f.layer.path)),
                f.layer.line,
                markdown_code_span(&f.layer.name),
                f.layer.dead_consumers.join(", "),
            )]
        },
    );
    markdown_section(
        out,
        &results.unused_tagged_errors,
        "Unused tagged errors",
        |f| {
            vec![format!(
                "- {}:{} {} is never constructed or failed with (remove it or fail with it)",
                markdown_code_span(&rel(&f.error.path)),
                f.error.line,
                markdown_code_span(&f.error.name),
            )]
        },
    );
    markdown_section(
        out,
        &results.unproduced_catch_tags,
        "Unproduced catch tags",
        |f| {
            vec![format!(
                "- {}:{} catchTag {} handles a tag that no code produces",
                markdown_code_span(&rel(&f.catch_tag.path)),
                f.catch_tag.line,
                markdown_code_span(&f.catch_tag.tag),
            )]
        },
    );
}

fn push_markdown_component_sections(
    out: &mut String,
    results: &AnalysisResults,
    rel: &dyn Fn(&Path) -> String,
) {
    markdown_section(
        out,
        &results.unrendered_components,
        "Unrendered components",
        |c| format_markdown_unrendered_component(c, rel),
    );
    caller_review::push_markdown_caller_review_sections(out, results, rel);
    markdown_section(
        out,
        &results.unused_component_props,
        "Unused component props",
        |p| format_markdown_unused_component_prop(p, rel),
    );
    markdown_section(
        out,
        &results.unused_component_emits,
        "Unused component emits",
        |e| format_markdown_unused_component_emit(e, rel),
    );
    markdown_section(
        out,
        &results.unused_component_inputs,
        "Unused component inputs",
        |i| format_markdown_unused_component_input(i, rel),
    );
    markdown_section(
        out,
        &results.unused_component_outputs,
        "Unused component outputs",
        |o| format_markdown_unused_component_output(o, rel),
    );
    markdown_section(
        out,
        &results.unused_svelte_events,
        "Unused Svelte events",
        |e| format_markdown_unused_svelte_event(e, rel),
    );
    push_markdown_effect_sections(out, results, rel);
    markdown_section(
        out,
        &results.unused_server_actions,
        "Unused server actions",
        |a| format_markdown_unused_server_action(a, rel),
    );
    markdown_section(
        out,
        &results.unused_load_data_keys,
        "Unused load data keys",
        |k| format_markdown_unused_load_data_key(k, rel),
    );
}

fn push_markdown_suppression_sections(
    out: &mut String,
    stale_suppressions: &[fallow_types::results::StaleSuppression],
    rel: &dyn Fn(&Path) -> String,
) {
    markdown_section(out, stale_suppressions, "Stale suppressions", |s| {
        vec![format!(
            "- {}:{} {} ({})",
            markdown_code_span(&rel(&s.path)),
            s.line,
            markdown_code_span(&s.description()),
            escape_markdown_prose(&s.explanation()),
        )]
    });
}

fn format_markdown_circular_dependency(
    cycle: &fallow_types::output_dead_code::CircularDependencyFinding,
    rel: &dyn Fn(&Path) -> String,
) -> Vec<String> {
    let chain: Vec<String> = cycle.cycle.files.iter().map(|p| rel(p)).collect();
    let mut display_chain = chain.clone();
    if let Some(first) = chain.first() {
        display_chain.push(first.clone());
    }
    let cross_pkg_tag = if cycle.cycle.is_cross_package {
        " *(cross-package)*"
    } else {
        ""
    };
    vec![format!(
        "- {}{}",
        display_chain
            .iter()
            .map(|s| markdown_code_span(s))
            .collect::<Vec<_>>()
            .join(" \u{2192} "),
        cross_pkg_tag
    )]
}

fn format_markdown_re_export_cycle(
    cycle: &fallow_types::output_dead_code::ReExportCycleFinding,
    rel: &dyn Fn(&Path) -> String,
) -> Vec<String> {
    let chain: Vec<String> = cycle.cycle.files.iter().map(|p| rel(p)).collect();
    let kind_tag = match cycle.cycle.kind {
        fallow_types::results::ReExportCycleKind::SelfLoop => " *(self-loop)*",
        fallow_types::results::ReExportCycleKind::MultiNode => "",
    };
    vec![format!(
        "- {}{}",
        chain
            .iter()
            .map(|s| markdown_code_span(s))
            .collect::<Vec<_>>()
            .join(" <-> "),
        kind_tag
    )]
}

fn format_markdown_package_cycle(
    cycle: &fallow_types::output_dead_code::PackageCycleFinding,
    rel: &dyn Fn(&Path) -> String,
) -> Vec<String> {
    let mut chain: Vec<String> = cycle
        .cycle
        .packages
        .iter()
        .map(|name| markdown_code_span(name))
        .collect();
    if let Some(first) = chain.first().cloned() {
        chain.push(first);
    }
    let note = if cycle.cycle.group_truncated {
        format!(
            " *({})*",
            fallow_types::results::PackageCycle::GROUP_TRUNCATED_NOTE
        )
    } else {
        String::new()
    };
    let mut lines = vec![format!("- {}{note}", chain.join(" \u{2192} "))];
    for edge in &cycle.cycle.edges {
        let type_tag = if edge.type_only { " *(type-only)*" } else { "" };
        lines.push(format!(
            "  - {} imports {}{}",
            markdown_code_span(&format!("{}:{}", rel(&edge.path), edge.line)),
            markdown_code_span(&rel(&edge.target_path)),
            type_tag
        ));
    }
    lines
}

fn format_markdown_boundary_coverage(
    v: &fallow_types::output_dead_code::BoundaryCoverageViolationFinding,
    rel: &dyn Fn(&Path) -> String,
) -> Vec<String> {
    vec![format!(
        "- {}:{} no matching boundary zone",
        markdown_code_span(&rel(&v.violation.path)),
        v.violation.line,
    )]
}

fn format_markdown_boundary_call(
    v: &fallow_types::output_dead_code::BoundaryCallViolationFinding,
    rel: &dyn Fn(&Path) -> String,
) -> Vec<String> {
    vec![format!(
        "- {}:{} {} forbidden in zone {} (pattern {})",
        markdown_code_span(&rel(&v.violation.path)),
        v.violation.line,
        markdown_code_span(&v.violation.callee),
        markdown_code_span(&v.violation.zone),
        markdown_code_span(&v.violation.pattern),
    )]
}

fn format_markdown_policy_violation(
    v: &fallow_types::output_dead_code::PolicyViolationFinding,
    rel: &dyn Fn(&Path) -> String,
) -> Vec<String> {
    let policy = format!("{}/{}", v.violation.pack, v.violation.rule_id);
    vec![format!(
        "- {}:{} {} banned by {}{}",
        markdown_code_span(&rel(&v.violation.path)),
        v.violation.line,
        markdown_code_span(&v.violation.matched),
        markdown_code_span(&policy),
        v.violation
            .message
            .as_deref()
            .map_or_default(|m| format!(" ({})", escape_markdown_inline(m))),
    )]
}

fn format_markdown_invalid_client_export(
    e: &fallow_types::output_dead_code::InvalidClientExportFinding,
    rel: &dyn Fn(&Path) -> String,
) -> Vec<String> {
    let directive = format!("\"{}\"", e.export.directive);
    vec![format!(
        "- {}:{} {} (from {})",
        markdown_code_span(&rel(&e.export.path)),
        e.export.line,
        markdown_code_span(&e.export.export_name),
        markdown_code_span(&directive),
    )]
}

fn format_markdown_mixed_client_server_barrel(
    b: &fallow_types::output_dead_code::MixedClientServerBarrelFinding,
    rel: &dyn Fn(&Path) -> String,
) -> Vec<String> {
    vec![format!(
        "- {}:{} re-exports client {} and server-only {}",
        markdown_code_span(&rel(&b.barrel.path)),
        b.barrel.line,
        markdown_code_span(&b.barrel.client_origin),
        markdown_code_span(&b.barrel.server_origin),
    )]
}

fn format_markdown_misplaced_directive(
    d: &fallow_types::output_dead_code::MisplacedDirectiveFinding,
    rel: &dyn Fn(&Path) -> String,
) -> Vec<String> {
    let directive = format!("\"{}\"", d.directive_site.directive);
    vec![format!(
        "- {}:{} {} is not in the leading position and is ignored",
        markdown_code_span(&rel(&d.directive_site.path)),
        d.directive_site.line,
        markdown_code_span(&directive),
    )]
}

fn format_markdown_unprovided_inject(
    i: &fallow_types::output_dead_code::UnprovidedInjectFinding,
    rel: &dyn Fn(&Path) -> String,
) -> Vec<String> {
    vec![format!(
        "- {}:{} {} has no matching provide({}) in this project; at runtime it returns undefined",
        markdown_code_span(&rel(&i.inject.path)),
        i.inject.line,
        markdown_code_span(&i.inject.key_name),
        markdown_code_span(&i.inject.key_name),
    )]
}

fn format_markdown_write_outside_transaction(
    w: &fallow_types::output_dead_code::WriteOutsideTransactionFinding,
    rel: &dyn Fn(&Path) -> String,
) -> Vec<String> {
    let write = &w.write;
    let fix = write
        .replacement()
        .map_or_default(|replacement| format!(" (use {})", markdown_code_span(&replacement)));
    vec![format!(
        "- {}:{} {} runs outside the transaction from line {}{fix}",
        markdown_code_span(&rel(&write.path)),
        write.line,
        markdown_code_span(&write.callee),
        write.transaction_line,
    )]
}

fn format_markdown_unrendered_component(
    c: &fallow_types::output_dead_code::UnrenderedComponentFinding,
    rel: &dyn Fn(&Path) -> String,
) -> Vec<String> {
    // Lit: `component_name` is the registered TAG, so render it as a custom
    // element `<x-foo>` (mirrors the human formatter's `framework == "lit"`
    // branch so the two human-facing surfaces stay consistent).
    if c.component.framework == "lit" {
        let component = format!("<{}>", c.component.component_name);
        return vec![format!(
            "- {}:{} {} is a registered custom element but rendered in no template (render it or remove it)",
            markdown_code_span(&rel(&c.component.path)),
            c.component.line,
            markdown_code_span(&component),
        )];
    }
    vec![format!(
        "- {}:{} {} is reachable but rendered nowhere in this project (render it somewhere or remove it)",
        markdown_code_span(&rel(&c.component.path)),
        c.component.line,
        markdown_code_span(&c.component.component_name),
    )]
}

fn format_markdown_unused_component_prop(
    p: &fallow_types::output_dead_code::UnusedComponentPropFinding,
    rel: &dyn Fn(&Path) -> String,
) -> Vec<String> {
    vec![format!(
        "- {}:{} {} is declared but referenced nowhere in this component (remove it or use it)",
        markdown_code_span(&rel(&p.prop.path)),
        p.prop.line,
        markdown_code_span(&p.prop.prop_name),
    )]
}

fn format_markdown_unused_component_emit(
    e: &fallow_types::output_dead_code::UnusedComponentEmitFinding,
    rel: &dyn Fn(&Path) -> String,
) -> Vec<String> {
    vec![format!(
        "- {}:{} {} is declared but emitted nowhere in this component (remove it or emit it)",
        markdown_code_span(&rel(&e.emit.path)),
        e.emit.line,
        markdown_code_span(&e.emit.emit_name),
    )]
}

fn format_markdown_unused_svelte_event(
    e: &fallow_types::output_dead_code::UnusedSvelteEventFinding,
    rel: &dyn Fn(&Path) -> String,
) -> Vec<String> {
    vec![format!(
        "- {}:{} {} is dispatched but listened to nowhere in the project (remove it or listen for it)",
        markdown_code_span(&rel(&e.event.path)),
        e.event.line,
        markdown_code_span(&e.event.event_name),
    )]
}

fn format_markdown_unused_component_input(
    i: &fallow_types::output_dead_code::UnusedComponentInputFinding,
    rel: &dyn Fn(&Path) -> String,
) -> Vec<String> {
    vec![format!(
        "- {}:{} {} is declared but referenced nowhere in this component (remove it or use it)",
        markdown_code_span(&rel(&i.input.path)),
        i.input.line,
        markdown_code_span(&i.input.input_name),
    )]
}

fn format_markdown_unused_component_output(
    o: &fallow_types::output_dead_code::UnusedComponentOutputFinding,
    rel: &dyn Fn(&Path) -> String,
) -> Vec<String> {
    vec![format!(
        "- {}:{} {} is declared but emitted nowhere in this component (remove it or emit it)",
        markdown_code_span(&rel(&o.output.path)),
        o.output.line,
        markdown_code_span(&o.output.output_name),
    )]
}

fn format_markdown_unused_server_action(
    a: &fallow_types::output_dead_code::UnusedServerActionFinding,
    rel: &dyn Fn(&Path) -> String,
) -> Vec<String> {
    vec![format!(
        "- {}:{} {} is exported from a \"use server\" file but no code in this project references it",
        markdown_code_span(&rel(&a.action.path)),
        a.action.line,
        markdown_code_span(&a.action.action_name),
    )]
}

fn format_markdown_unused_load_data_key(
    k: &fallow_types::output_dead_code::UnusedLoadDataKeyFinding,
    rel: &dyn Fn(&Path) -> String,
) -> Vec<String> {
    vec![format!(
        "- {}:{} {} is returned from a route load() or loader but no consumer reads it",
        markdown_code_span(&rel(&k.key.path)),
        k.key.line,
        markdown_code_span(&k.key.key_name),
    )]
}

fn format_markdown_route_collision(
    c: &fallow_types::output_dead_code::RouteCollisionFinding,
    rel: &dyn Fn(&Path) -> String,
) -> Vec<String> {
    vec![format!(
        "- {} resolves to {} (shared with {} other route file(s))",
        markdown_code_span(&rel(&c.collision.path)),
        markdown_code_span(&c.collision.url),
        c.collision.conflicting_paths.len(),
    )]
}

fn format_markdown_dynamic_segment_name_conflict(
    c: &fallow_types::output_dead_code::DynamicSegmentNameConflictFinding,
    rel: &dyn Fn(&Path) -> String,
) -> Vec<String> {
    vec![format!(
        "- {} crashes at runtime: different slug names ({}) at the same dynamic path {}; \
         `next build` passes but the route fails on its first request (rename to one consistent slug)",
        markdown_code_span(&rel(&c.conflict.path)),
        c.conflict.conflicting_segments.join(" vs "),
        markdown_code_span(&c.conflict.position),
    )]
}

fn push_markdown_catalog_sections(
    out: &mut String,
    results: &AnalysisResults,
    rel: &dyn Fn(&Path) -> String,
) {
    markdown_section(
        out,
        &results.unused_catalog_entries,
        "Unused catalog entries",
        |entry| format_unused_catalog_entry(entry, rel),
    );
    markdown_section(
        out,
        &results.empty_catalog_groups,
        "Empty catalog groups",
        |group| {
            vec![format!(
                "- {} {}:{}",
                markdown_code_span(&group.group.catalog_name),
                markdown_code_span(&rel(&group.group.path)),
                group.group.line,
            )]
        },
    );
    markdown_section(
        out,
        &results.unresolved_catalog_references,
        "Unresolved catalog references",
        |finding| format_unresolved_catalog_reference(finding, rel),
    );
    markdown_section(
        out,
        &results.unused_dependency_overrides,
        "Unused dependency overrides",
        |finding| format_unused_dependency_override(finding, rel),
    );
    markdown_section(
        out,
        &results.misconfigured_dependency_overrides,
        "Misconfigured dependency overrides",
        |finding| {
            vec![format!(
                "- {} -> {} ({}) {}:{} ({})",
                markdown_code_span(&finding.entry.raw_key),
                markdown_code_span(&finding.entry.raw_value),
                markdown_code_span(finding.entry.source.as_label()),
                markdown_code_span(&rel(&finding.entry.path)),
                finding.entry.line,
                finding.entry.reason.describe(),
            )]
        },
    );
}

fn format_unused_catalog_entry(
    entry: &UnusedCatalogEntryFinding,
    rel: &dyn Fn(&Path) -> String,
) -> Vec<String> {
    let mut row = format!(
        "- {} ({}) {}:{}",
        markdown_code_span(&entry.entry.entry_name),
        markdown_code_span(&entry.entry.catalog_name),
        markdown_code_span(&rel(&entry.entry.path)),
        entry.entry.line,
    );
    if !entry.entry.hardcoded_consumers.is_empty() {
        let consumers = entry
            .entry
            .hardcoded_consumers
            .iter()
            .map(|p| markdown_code_span(&rel(p)))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = write!(row, " (hardcoded in {consumers})");
    }
    vec![row]
}

fn format_unresolved_catalog_reference(
    finding: &UnresolvedCatalogReferenceFinding,
    rel: &dyn Fn(&Path) -> String,
) -> Vec<String> {
    let mut row = format!(
        "- {} ({}) {}:{}",
        markdown_code_span(&finding.reference.entry_name),
        markdown_code_span(&finding.reference.catalog_name),
        markdown_code_span(&rel(&finding.reference.path)),
        finding.reference.line,
    );
    if !finding.reference.available_in_catalogs.is_empty() {
        let alts = finding
            .reference
            .available_in_catalogs
            .iter()
            .map(|c| markdown_code_span(c))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = write!(row, " (available in: {alts})");
    }
    vec![row]
}

fn format_unused_dependency_override(
    finding: &UnusedDependencyOverrideFinding,
    rel: &dyn Fn(&Path) -> String,
) -> Vec<String> {
    let mut row = format!(
        "- {} -> {} ({}) {}:{}",
        markdown_code_span(&finding.entry.raw_key),
        markdown_code_span(&finding.entry.version_range),
        markdown_code_span(finding.entry.source.as_label()),
        markdown_code_span(&rel(&finding.entry.path)),
        finding.entry.line,
    );
    if let Some(hint) = &finding.entry.hint {
        let _ = write!(row, " (hint: {})", escape_markdown_prose(hint));
    }
    vec![row]
}

/// Build grouped markdown output: each group gets a heading and finding sections.
///
/// `cascade_hidden` is the count of the whole run. The groups do not carry
/// it, so the report names it once, after the last group.
#[must_use]
pub fn build_grouped_markdown(
    groups: &[ResultGroup],
    root: &Path,
    cascade_hidden: usize,
) -> String {
    let total: usize = groups.iter().map(|g| g.results.total_findings()).sum();
    let signals: usize = groups.iter().map(|g| health_signal_count(&g.results)).sum();
    let mut out = String::new();

    if total == 0 && signals == 0 {
        out.push_str("## Fallow: no findings found\n");
        push_cascade_note(&mut out, cascade_hidden);
        return out;
    }

    if total == 0 {
        out.push_str("## Fallow: no findings found (grouped)\n\n");
    } else {
        let _ = writeln!(
            out,
            "## Fallow: {total} finding{} found (grouped)\n",
            plural(total)
        );
    }

    for group in groups {
        let count = group.results.total_findings();
        let group_signals = health_signal_count(&group.results);
        if count == 0 && group_signals == 0 {
            continue;
        }
        let signal_part = crate::grouped_output::health_signal_header_part(&group.results);
        let _ = writeln!(
            out,
            "## {} ({count} finding{}{signal_part})\n",
            escape_markdown_prose(&group.key),
            plural(count)
        );
        if let Some(ref owners) = group.owners
            && !owners.is_empty()
        {
            let joined = owners
                .iter()
                .map(|owner| escape_markdown_prose(owner))
                .collect::<Vec<_>>()
                .join(" ");
            let _ = writeln!(out, "Owners: {joined}\n");
        }
        push_markdown_sections(&mut out, &group.results, root);
    }

    push_cascade_note(&mut out, cascade_hidden);
    out
}

/// The italic caveat parenthetical a markdown finding line ends with, or an
/// empty string when the run analyzed every file it discovered.
///
/// Markdown is the PR-comment surface, so a reader acts on this listing. The
/// same words the human report and the SARIF message use, italicized so the
/// hedge is visible without competing with the finding itself.
fn markdown_caveat_suffix(caveats: &[ReachabilityCaveat]) -> String {
    caveat_labels(caveats).map_or_else(String::new, |labels| format!(" *(caveat: {labels})*"))
}

fn format_export(e: &UnusedExport, caveats: &[ReachabilityCaveat]) -> String {
    let re = if e.is_re_export { " (re-export)" } else { "" };
    let deprecated = if e.deprecated {
        " (marked @deprecated)"
    } else {
        ""
    };
    format!(
        ":{} {}{re}{deprecated}{}",
        e.line,
        markdown_code_span(&e.export_name),
        markdown_caveat_suffix(caveats)
    )
}

fn format_deprecated_export_in_use(
    entry: &fallow_types::output_dead_code::DeprecatedExportInUseFinding,
) -> String {
    let e = &entry.export;
    let consumers = format!("{} consumer{}", e.consumer_count, plural(e.consumer_count));
    let scope = if e.public_api { " (public API)" } else { "" };
    let reason = e
        .deprecated_reason
        .as_deref()
        .map_or_else(String::new, |reason| {
            format!(": {}", escape_markdown_inline(reason))
        });
    format!(
        ":{} {} still used by {consumers}{scope}{reason}",
        e.line,
        markdown_code_span(&e.export_name),
    )
}

fn format_private_type_leak(
    entry: &fallow_types::output_dead_code::PrivateTypeLeakFinding,
) -> String {
    let e = &entry.leak;
    format!(
        ":{} {} references private type {}",
        e.line,
        markdown_code_span(&e.export_name),
        markdown_code_span(&e.type_name)
    )
}

fn format_member(m: &UnusedMember, caveats: &[ReachabilityCaveat]) -> String {
    let member = format!("{}.{}", m.parent_name, m.member_name);
    format!(
        ":{} {}{}",
        m.line,
        markdown_code_span(&member),
        markdown_caveat_suffix(caveats)
    )
}

fn format_dependency(
    dep_name: &str,
    pkg_path: &Path,
    used_in_workspaces: &[std::path::PathBuf],
    root: &Path,
    caveats: &[ReachabilityCaveat],
) -> Vec<String> {
    let caveat = markdown_caveat_suffix(caveats);
    let name = markdown_code_span(dep_name);
    let pkg_label = relative_path(pkg_path, root).display().to_string();
    let workspace_context = if used_in_workspaces.is_empty() {
        String::new()
    } else {
        let workspaces = used_in_workspaces
            .iter()
            .map(|path| markdown_code_span(&relative_path(path, root).display().to_string()))
            .collect::<Vec<_>>()
            .join(", ");
        format!("; imported in {workspaces}")
    };
    if pkg_label == "package.json" && workspace_context.is_empty() {
        vec![format!("- {name}{caveat}")]
    } else {
        let label = if pkg_label == "package.json" {
            workspace_context.trim_start_matches("; ").to_string()
        } else {
            format!("{}{workspace_context}", markdown_code_span(&pkg_label))
        };
        vec![format!("- {name} ({label}){caveat}")]
    }
}

/// Emit a markdown section with a header and per-item lines. Skipped if empty.
fn markdown_section<T>(
    out: &mut String,
    items: &[T],
    title: &str,
    format_lines: impl Fn(&T) -> Vec<String>,
) {
    if items.is_empty() {
        return;
    }
    let _ = write!(out, "### {title} ({})\n\n", items.len());
    for item in items {
        for line in format_lines(item) {
            out.push_str(&line);
            out.push('\n');
        }
    }
    out.push('\n');
}

fn markdown_grouped_section<'a, T>(
    out: &mut String,
    items: &'a [T],
    title: &str,
    root: &Path,
    get_path: impl Fn(&'a T) -> &'a Path,
    format_detail: impl Fn(&T) -> String,
) {
    if items.is_empty() {
        return;
    }
    let _ = write!(out, "### {title} ({})\n\n", items.len());

    let mut rows: Vec<_> = items.iter().collect();
    fallow_types::sort_rows(&mut rows, |a, b| get_path(a).cmp(get_path(b)));

    let rel = |p: &Path| normalize_uri(&relative_path(p, root).display().to_string());
    let mut last_file = String::new();
    for item in rows {
        let file_str = rel(get_path(item));
        if file_str != last_file {
            let _ = writeln!(out, "- {}", markdown_code_span(&file_str));
            last_file = file_str;
        }
        let _ = writeln!(out, "  - {}", format_detail(item));
    }
    out.push('\n');
}

#[path = "markdown_output_duplication.rs"]
mod duplication;
pub use duplication::build_duplication_markdown;

#[path = "markdown_output_health.rs"]
mod health;
pub use health::{ComplexityListing, build_health_markdown};

/// Markdown table for scoped maintainer-approved guardrail config changes.
/// Empty when `approved` is empty.
#[must_use]
pub fn build_approved_rule_changes_markdown(approved: &[crate::ApprovedRuleChange]) -> String {
    if approved.is_empty() {
        return String::new();
    }
    let count = approved.len();
    let mut out = format!(
        "### Approved guardrail change{} ({count})\n\n",
        plural(count)
    );
    out.push_str("| Location | Change | Reason | Source |\n");
    out.push_str("|:---------|:-------|:-------|:-------|\n");
    for item in approved {
        let location = item
            .line
            .map_or_else(|| item.path.clone(), |line| format!("{}:{line}", item.path));
        let source = item.approver.as_deref().map_or_else(
            || markdown_table_code_span(item.source.code()),
            |approver| {
                format!(
                    "{} by {}",
                    markdown_table_code_span(item.source.code()),
                    markdown_table_code_span(&format!("@{approver}"))
                )
            },
        );
        let _ = writeln!(
            out,
            "| {} | {} | {} | {source} |",
            markdown_table_code_span(&location),
            markdown_table_code_span(&item.evidence),
            crate::markdown_table_prose(&item.reason),
        );
    }
    out
}

/// Markdown section for the diff-risk findings and approved guardrail changes
/// of `fallow audit`. Empty when there is neither a finding nor an approved
/// change.
#[must_use]
pub fn build_diff_risk_markdown(report: &crate::DiffRiskReport) -> String {
    if !report.has_content() {
        return String::new();
    }
    let mut out = String::new();
    if !report.findings.is_empty() {
        let count = report.findings.len();
        let _ = writeln!(
            out,
            "## Fallow: {count} diff-risk finding{}\n",
            plural(count)
        );
        out.push_str("| Location | Rule | Severity | Evidence |\n");
        out.push_str("|:---------|:-----|:---------|:---------|\n");
        for finding in &report.findings {
            let location = finding.line.map_or_else(
                || finding.path.clone(),
                |line| format!("{}:{line}", finding.path),
            );
            let rule = finding.kind.map_or_else(
                || markdown_table_code_span(finding.rule.code()),
                |kind| {
                    format!(
                        "{} / {}",
                        markdown_table_code_span(finding.rule.code()),
                        markdown_table_code_span(kind.code())
                    )
                },
            );
            let _ = writeln!(
                out,
                "| {} | {rule} | {} | {} |",
                markdown_table_code_span(&location),
                finding.severity.code(),
                markdown_table_code_span(&finding.evidence),
            );
        }
    }
    let approved_md = build_approved_rule_changes_markdown(&report.approved_changes);
    if !approved_md.is_empty() {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&approved_md);
    }
    out
}

/// Render the walkthrough guide as Markdown for a pull request.
///
/// The report shows the focus and groups the units by `concern_lens`.
/// Stage 1 covers code outside the pull request. Stage 2 covers self-contained changes.
/// The report uses inline code for badges and omits ANSI codes.
///
/// `viewed` contains the root-relative paths that the local ledger marks as viewed.
/// The Cleared panel lists these files and their count instead of their original stages.
#[must_use]
pub fn build_walkthrough_markdown(
    guide: &crate::StandardWalkthroughGuide,
    root: &Path,
    viewed: &[String],
) -> String {
    let mut out = String::new();
    out.push_str("## Fallow Review: Walkthrough\n\n");
    push_walkthrough_focus(&mut out, guide, viewed);

    let unstaged = crate::decisions_outside_units(guide);
    if guide.direction.order.is_empty() && unstaged.is_empty() {
        out.push_str("_No reviewable units in this change (orientation only)._\n");
        return out;
    }

    let (stage1, stage2) = partition_walkthrough_stages(guide, viewed);
    push_walkthrough_stage(
        &mut out,
        "Stage 1 \u{00b7} Affects code outside this PR",
        &stage1,
        guide,
        root,
    );
    push_walkthrough_stage(
        &mut out,
        "Stage 2 \u{00b7} Self-contained",
        &stage2,
        guide,
        root,
    );
    push_walkthrough_unstaged_decisions(&mut out, &unstaged, root);
    push_walkthrough_cleared(&mut out, guide, root, viewed);
    out
}

/// Decisions whose anchor is not a staged unit (a manifest), rendered as their
/// own section so a dependency-only change never reads as "nothing to review".
fn push_walkthrough_unstaged_decisions(
    out: &mut String,
    decisions: &[&crate::Decision],
    root: &Path,
) {
    if decisions.is_empty() {
        return;
    }
    let _ = writeln!(
        out,
        "### Decisions outside the staged files ({})\n",
        decisions.len()
    );
    for decision in decisions {
        let token = match decision.category {
            crate::DecisionCategory::CouplingBoundary => "COUPLING",
            crate::DecisionCategory::PublicApiContract => "PUBLIC-API",
            crate::DecisionCategory::Dependency => "DEPENDENCY",
        };
        let _ = writeln!(
            out,
            "- {} `{token}`  \n  {}",
            markdown_code_span(&markdown_relative_path_str(&decision.anchor_file, root)),
            crate::clean_decision_fact(
                &decision.question,
                &decision.anchor_file,
                crate::MAX_CONTRACT_MEMBERS
            )
        );
    }
    out.push('\n');
}

/// Push the `**Focus:**` line built from the guide's triage, with the reconciled
/// file accounting (staged + cleared + excluded) so the count matches the real
/// changed set and non-source files are surfaced, not silently dropped.
fn push_walkthrough_focus(
    out: &mut String,
    guide: &crate::StandardWalkthroughGuide,
    viewed: &[String],
) {
    let triage = &guide.digest.triage;
    let acc = crate::WalkthroughAccounting::compute(guide, viewed);
    let total = acc.header_total();
    let _ = write!(
        out,
        "**Focus:** {} risk \u{00b7} {} \u{00b7} {} file{}",
        walkthrough_risk_label(triage.risk_class),
        walkthrough_effort_label(triage.review_effort),
        total,
        plural(total),
    );
    let mut parts = vec![format!("{} in stages", acc.staged)];
    if acc.cleared > 0 {
        parts.push(format!("{} cleared", acc.cleared));
    }
    if acc.excluded > 0 {
        parts.push(format!("{} non-source not reviewed", acc.excluded));
    }
    if acc.cleared > 0 || acc.excluded > 0 {
        let _ = write!(out, " ({})", parts.join(" \u{00b7} "));
    }
    out.push_str("\n\n");
}

/// Partition the guide's VISIBLE stage units (de-prioritized AND viewed files
/// collapsed out into Cleared) into (contract-break, orientation), each in
/// `direction.order`.
fn partition_walkthrough_stages<'a>(
    guide: &'a crate::StandardWalkthroughGuide,
    viewed: &[String],
) -> (Vec<&'a crate::DirectionUnit>, Vec<&'a crate::DirectionUnit>) {
    let mut load_bearing = Vec::new();
    let mut mechanical = Vec::new();
    for unit in crate::visible_stage_units(guide, viewed) {
        if unit.concern_lens == "contract-break" {
            load_bearing.push(unit);
        } else {
            mechanical.push(unit);
        }
    }
    (load_bearing, mechanical)
}

/// Push one markdown stage section. Skipped when empty.
fn push_walkthrough_stage(
    out: &mut String,
    title: &str,
    units: &[&crate::DirectionUnit],
    guide: &crate::StandardWalkthroughGuide,
    root: &Path,
) {
    if units.is_empty() {
        return;
    }
    let _ = write!(out, "### {title}\n\n");
    for unit in units {
        let rel = markdown_relative_path_str(&unit.file, root);
        let badges = walkthrough_markdown_badges(unit, guide);
        let suffix = if badges.is_empty() {
            String::new()
        } else {
            format!("  {}", badges.join(" "))
        };
        // The raw composite "(score N)" is omitted: it is an opaque attention total
        // that did not explain the within-stage order. `walkthrough_fact` is the
        // concrete "why" each row carries (out-of-diff count, importer count), which
        // is also the number the within-stage order follows, so a row's position is
        // explained by the count it shows.
        let _ = writeln!(
            out,
            "- {}: {}{suffix}",
            markdown_code_span(&rel),
            walkthrough_fact(unit, guide)
        );
    }
    out.push('\n');
}

/// Synthesize the inline-code-span badges for a file in markdown (paste-safe).
fn walkthrough_markdown_badges(
    unit: &crate::DirectionUnit,
    guide: &crate::StandardWalkthroughGuide,
) -> Vec<String> {
    let mut badges: Vec<String> = Vec::new();
    for decision in &guide.digest.decisions.decisions {
        if decision.anchor_file != unit.file {
            continue;
        }
        let token = match decision.category {
            crate::DecisionCategory::CouplingBoundary => "COUPLING",
            crate::DecisionCategory::PublicApiContract => "PUBLIC-API",
            crate::DecisionCategory::Dependency => "DEPENDENCY",
        };
        let chip = format!("`{token}`");
        if !badges.contains(&chip) {
            badges.push(chip);
        }
    }
    if walkthrough_introduced(&unit.file, guide) {
        badges.push("`INTRODUCED`".to_string());
    }
    if unit.concern_lens == "contract-break" {
        badges.push("`OUT-OF-DIFF`".to_string());
    }
    if let Some(owner) = unit.expert.first() {
        badges.push(markdown_code_span(&format!("OWNER:{owner}")));
    }
    if walkthrough_bus_factor(&unit.file, guide) {
        badges.push("`BUS-FACTOR-1`".to_string());
    }
    if walkthrough_weakened(&unit.file, guide) {
        badges.push("`WEAKENED`".to_string());
    }
    if unit.test_adjacency == Some(crate::TestAdjacency::None) {
        badges.push("`NO-DIRECT-TEST`".to_string());
    }
    badges
}

/// The one-line "why" for a markdown file row. The cascade is decision question >
/// out-of-diff count > focus reason > orientation only. The concrete count it
/// carries (consumers, importers) is the same number the within-stage order
/// follows, so the order mirrors the human surface (the count it shows).
fn walkthrough_fact(
    unit: &crate::DirectionUnit,
    guide: &crate::StandardWalkthroughGuide,
) -> String {
    if let Some(decision) = guide
        .digest
        .decisions
        .decisions
        .iter()
        .find(|d| d.anchor_file == unit.file)
    {
        // Strip the redundant leading path (the bullet already shows it) and cap
        // the contract-member list, PRESERVING the trailing guidance question. The
        // result is plain prose with no backticks, so it never emits a
        // backslash-backtick sequence and never re-prints the path.
        return crate::clean_decision_fact(
            &decision.question,
            &unit.file,
            crate::MAX_CONTRACT_MEMBERS,
        );
    }
    if !unit.out_of_diff.is_empty() {
        return format!(
            "{} out-of-diff consumer{}",
            unit.out_of_diff.len(),
            plural(unit.out_of_diff.len())
        );
    }
    if let Some(fu) = guide
        .digest
        .focus
        .review_here
        .iter()
        .chain(guide.digest.focus.deprioritized.iter())
        .find(|fu| fu.file == unit.file)
    {
        return escape_markdown_prose(&fu.reason);
    }
    "orientation only".to_string()
}

fn walkthrough_introduced(file: &str, guide: &crate::StandardWalkthroughGuide) -> bool {
    guide.digest.deltas.introduces_file(file)
}

fn walkthrough_bus_factor(file: &str, guide: &crate::StandardWalkthroughGuide) -> bool {
    guide
        .digest
        .routing
        .units
        .iter()
        .any(|u| u.file == file && u.bus_factor_one)
}

fn walkthrough_weakened(file: &str, guide: &crate::StandardWalkthroughGuide) -> bool {
    guide.digest.weakening.iter().any(|w| w.file == file)
}

/// Push the collapsible Cleared `<details>` panel: de-prioritized files plus any
/// `--mark-viewed` files (collapsed out of their stage), with both counts in the
/// summary so the panel reports the same `N de-prioritized, M viewed` split the
/// human surface does.
fn push_walkthrough_cleared(
    out: &mut String,
    guide: &crate::StandardWalkthroughGuide,
    root: &Path,
    viewed: &[String],
) {
    let deprioritized = &guide.digest.focus.deprioritized;
    // Viewed files NOT already de-prioritized, so a viewed-and-de-prioritized file
    // lands in exactly one bucket (no double count), mirroring the human surface.
    let viewed_only: Vec<&String> = viewed
        .iter()
        .filter(|file| !deprioritized.iter().any(|u| &u.file == *file))
        .collect();
    if deprioritized.is_empty() && viewed_only.is_empty() {
        return;
    }
    let _ = write!(
        out,
        "<details><summary>Cleared ({} de-prioritized, {} viewed)</summary>\n\n",
        deprioritized.len(),
        viewed_only.len(),
    );
    for unit in deprioritized {
        let _ = writeln!(
            out,
            "- {}: {}",
            markdown_code_span(&markdown_relative_path_str(&unit.file, root)),
            escape_markdown_prose(&unit.reason),
        );
    }
    for file in viewed_only {
        let _ = writeln!(
            out,
            "- {}: \u{2713} viewed",
            markdown_code_span(&markdown_relative_path_str(file, root)),
        );
    }
    out.push_str("\n</details>\n");
}

/// A file-path string already relative to `root` (the guide stores root-relative
/// paths), normalized for a markdown code span.
fn markdown_relative_path_str(file: &str, root: &Path) -> String {
    let path = Path::new(file);
    if path.is_absolute() {
        return markdown_relative_path(path, root);
    }
    normalize_uri(file)
}

fn walkthrough_risk_label(risk: crate::RiskClass) -> &'static str {
    match risk {
        crate::RiskClass::Low => "low",
        crate::RiskClass::Medium => "medium",
        crate::RiskClass::High => "high",
    }
}

fn walkthrough_effort_label(effort: crate::ReviewEffort) -> &'static str {
    match effort {
        crate::ReviewEffort::Glance => "glance",
        crate::ReviewEffort::Review => "review",
        crate::ReviewEffort::DeepDive => "deep-dive",
    }
}

#[cfg(test)]
#[path = "markdown_output_duplication_markdown_tests.rs"]
mod duplication_markdown_tests;

#[cfg(test)]
#[path = "markdown_output_health_tests.rs"]
mod health_markdown_tests;

#[cfg(test)]
#[path = "markdown_output_caveat_tests.rs"]
mod caveat_markdown_tests;

#[cfg(test)]
#[path = "markdown_code_span_tests.rs"]
mod markdown_code_span_tests;

#[cfg(test)]
#[path = "markdown_walkthrough_tests.rs"]
mod walkthrough_markdown_tests;

#[cfg(test)]
#[path = "markdown_output_diff_risk_tests.rs"]
mod diff_risk_markdown_tests;
