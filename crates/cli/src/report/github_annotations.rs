//! `--format github-annotations`: GitHub Actions workflow-command
//! annotations (`::error` / `::warning` / `::notice` lines on stdout).
//!
//! Escape messages at the render boundary as specified in [`super::github`].
//!
//! The renderer is value-driven: it consumes the same JSON envelope that
//! `--format json` serializes, which is what makes `fallow report --from
//! <results.json>` byte-identical to the direct format run.

use std::path::Path;
use std::process::ExitCode;

use fallow_output::{CodeClimateFinding, MutationCiView, PrDecisionAnnotationLevel};
use fallow_types::finding_meta::rule_for_result_key;
use fallow_types::output_dead_code::caveat_labels_for_tokens;
use fallow_types::rules::Rule;
use fallow_types::suppress::RangeMarkerProblemKind;
use serde::Deserialize;
use serde_json::Value;

use crate::report::ci::pr_comment::MutationSurface;

use super::github::{
    Annotation, AnnotationLevel, PackageManager, RenderOptions, arr, b, budget_notice, fmt_num,
    num, one_based_col, render_annotation, resolve_render_options, s, sort_annotations, u,
};
use crate::report::sink::outln;

#[path = "github_annotation_rules.rs"]
mod rules;
pub(crate) use rules::validate_saved_rules;

#[path = "github_annotations_members.rs"]
mod members;
use members::{collect_check_members, collect_component_shapes, collect_prop_drilling};

/// Which JSON envelope family is being rendered. Mirrors the `kind` field on
/// the `--format json` root plus the two aggregate shapes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EnvelopeKind {
    DeadCode,
    /// `fallow architecture`: the dead-code body with its own `kind` and
    /// `schema_version`.
    Architecture,
    Duplication,
    Health,
    Audit,
    Combined,
    Security,
    Fix,
}

impl EnvelopeKind {
    /// Whether the envelope has the dead-code body at its root:
    /// `dead-code` or `architecture`.
    pub(crate) const fn is_dead_code_family(self) -> bool {
        matches!(self, Self::DeadCode | Self::Architecture)
    }
}

impl From<fallow_output::CheckEnvelope> for EnvelopeKind {
    fn from(envelope: fallow_output::CheckEnvelope) -> Self {
        match envelope {
            fallow_output::CheckEnvelope::DeadCode => Self::DeadCode,
            fallow_output::CheckEnvelope::Architecture => Self::Architecture,
        }
    }
}

/// Render and print the annotation stream for one envelope, resolving the
/// ambient path-rebase and package-manager options at this boundary.
pub(crate) fn print_annotations(kind: EnvelopeKind, envelope: &Value, root: &Path) -> ExitCode {
    print_annotations_with_mutation(kind, envelope, root, None)
}

/// [`print_annotations`] with the mutation evidence of a saved render: the
/// run-state line after the verdict lines, and the survivor warnings after
/// the analysis annotations.
pub(crate) fn print_annotations_with_mutation(
    kind: EnvelopeKind,
    envelope: &Value,
    root: &Path,
    mutation: Option<MutationSurface<'_>>,
) -> ExitCode {
    let options = resolve_render_options(root);
    let survivors = mutation.map_or(&[][..], |mutation| mutation.survivors);
    let rendered = render_annotations_with_survivors(kind, envelope, &options, survivors);
    // Before the findings, because the consumer caps this stream: the action
    // pipes it through `head -n "$MAX"` (`action/scripts/annotate.sh`), so a
    // verdict appended after the findings is the first thing a noisy run drops.
    if let Some(line) = crate::report::gate_outcome_text::annotation_line(envelope) {
        outln!("{line}");
    }
    if let Some(line) = crate::report::request_outcome_text::annotation_line(envelope) {
        outln!("{line}");
    }
    if let Some(line) = mutation.and_then(|mutation| mutation_run_notice_line(mutation.view)) {
        outln!("{line}");
    }
    if !rendered.is_empty() {
        outln!("{rendered}");
    }
    crate::report::sink::mark_rendered();
    ExitCode::SUCCESS
}

/// The workflow command that states the mutation run state: `::error` for a
/// failed, stopped or unreadable run, and `::notice` for a partial run.
/// `None` for a complete run and for a run that the job did not start.
fn mutation_run_notice_line(view: &MutationCiView) -> Option<String> {
    let notice = fallow_output::mutation_run_notice(view)?;
    let command = match notice.level {
        PrDecisionAnnotationLevel::Failure => "error",
        PrDecisionAnnotationLevel::Warning => "warning",
        PrDecisionAnnotationLevel::Notice => "notice",
    };
    Some(format!(
        "::{command} title={}::{}",
        escape_workflow_property(notice.title),
        escape_workflow_message(&notice.message)
    ))
}

/// The message escaping of [`super::github`]: `%`, CR and LF. A line break
/// in an untrusted message must not start a second workflow command.
fn escape_workflow_message(text: &str) -> String {
    text.replace('%', "%25")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

/// The property escaping of [`super::github`]: the message escaping, plus `,`
/// and `:`.
fn escape_workflow_property(text: &str) -> String {
    escape_workflow_message(text)
        .replace(',', "%2C")
        .replace(':', "%3A")
}

/// Pure renderer: collect per-kind annotations, sort most-severe-first
/// (severity, then path, then line), rebase paths onto the repo root, and
/// append the trailing budget notice.
#[must_use]
pub fn render_annotations(kind: EnvelopeKind, envelope: &Value, options: &RenderOptions) -> String {
    render_annotations_with_survivors(kind, envelope, options, &[])
}

/// [`render_annotations`] with the survivor findings of a mutation report
/// after the sorted analysis annotations. The budget notice counts both.
fn render_annotations_with_survivors(
    kind: EnvelopeKind,
    envelope: &Value,
    options: &RenderOptions,
    survivors: &[CodeClimateFinding],
) -> String {
    let mut annotations = collect_annotations(kind, envelope, options.pm);
    if kind == EnvelopeKind::Security {
        // GitHub shows unverified candidates as notices.
        for annotation in &mut annotations {
            annotation.level = AnnotationLevel::Notice;
        }
    }
    sort_annotations(&mut annotations);
    if kind == EnvelopeKind::Audit && envelope["attribution"]["gate"] == "new-only" {
        annotations
            .sort_by_key(|annotation| (annotation.level, annotation.introduced != Some(true)));
    }
    annotations.extend(survivors.iter().map(survivor_annotation));
    let mut lines: Vec<String> = Vec::with_capacity(annotations.len() + 1);
    for annotation in &mut annotations {
        annotation.path = options.rebase.apply(&annotation.path);
        lines.push(render_annotation(annotation));
    }
    if let Some(notice) = budget_notice(annotations.len()) {
        lines.push(notice);
    }
    lines.join("\n")
}

/// The warning of one survived mutant. The finding has no column, so the
/// annotation names the line only.
fn survivor_annotation(finding: &CodeClimateFinding) -> Annotation {
    Annotation {
        level: AnnotationLevel::Warning,
        path: finding.location.path.clone(),
        line: Some(u64::from(finding.location.lines.begin)),
        end_line: None,
        col: None,
        rule_id: crate::report::mutation_evidence::MUTATION_SURVIVED_RULE,
        title: "Survived mutant".to_owned(),
        message: fallow_output::unwrap_code_spans(&finding.description),
        introduced: None,
    }
}

pub(crate) fn collect_annotations(
    kind: EnvelopeKind,
    envelope: &Value,
    pm: PackageManager,
) -> Vec<Annotation> {
    let mut out = Vec::new();
    match kind {
        EnvelopeKind::DeadCode | EnvelopeKind::Architecture => {
            collect_check(envelope, pm, &mut out);
        }
        EnvelopeKind::Duplication => collect_duplication(envelope, &mut out),
        EnvelopeKind::Health => collect_health(envelope, &mut out),
        EnvelopeKind::Security => collect_security(envelope, &mut out),
        EnvelopeKind::Audit => {
            collect_section(envelope, "dead_code", pm, &mut out, collect_check);
            collect_value_section(envelope, "complexity", &mut out, collect_health);
            collect_value_section(envelope, "complexity", &mut out, collect_audit_styling);
            collect_audit_duplication(envelope, &mut out);
            collect_value_section(envelope, "diff_risk", &mut out, collect_diff_risk);
        }
        EnvelopeKind::Combined => {
            collect_section(envelope, "check", pm, &mut out, collect_check);
            collect_value_section(envelope, "health", &mut out, collect_health);
            collect_value_section(envelope, "duplication", &mut out, collect_duplication);
        }
        // The bundled action no-ops annotations for the fix command
        // (`action/scripts/annotate.sh` skips fix), so the native renderer
        // matches by emitting nothing.
        EnvelopeKind::Fix => {}
    }
    out
}

fn collect_section(
    envelope: &Value,
    key: &str,
    pm: PackageManager,
    out: &mut Vec<Annotation>,
    collect: fn(&Value, PackageManager, &mut Vec<Annotation>),
) {
    if let Some(section) = envelope.get(key).filter(|section| !section.is_null()) {
        collect(section, pm, out);
    }
}

fn collect_value_section(
    envelope: &Value,
    key: &str,
    out: &mut Vec<Annotation>,
    collect: fn(&Value, &mut Vec<Annotation>),
) {
    if let Some(section) = envelope.get(key).filter(|section| !section.is_null()) {
        collect(section, out);
    }
}

/// Location and source-finding provenance for one annotation.
#[derive(Clone, Copy, Default)]
struct Anchor {
    line: Option<u64>,
    col: Option<u64>,
    introduced: Option<bool>,
}

impl Anchor {
    fn with_introduced(mut self, finding: &Value) -> Self {
        self.introduced = finding.get("introduced").and_then(Value::as_bool);
        self
    }

    /// Include the line and a one-based column.
    fn line_col(item: &Value) -> Self {
        Self {
            line: Some(u(item, "line")),
            col: Some(one_based_col(u(item, "col"))),
            ..Self::default().with_introduced(item)
        }
    }

    /// Include the line only.
    fn line_only(item: &Value) -> Self {
        Self {
            line: Some(u(item, "line")),
            col: None,
            ..Self::default().with_introduced(item)
        }
    }

    /// Include the line and column when the line is positive.
    fn gated_line_col(item: &Value) -> Self {
        if u(item, "line") > 0 {
            Self::line_col(item)
        } else {
            Self::default().with_introduced(item)
        }
    }

    /// Include only a positive line number for a dependency.
    fn gated_line(item: &Value) -> Self {
        let line = u(item, "line");
        Self {
            line: (line > 0).then_some(line),
            col: None,
            ..Self::default().with_introduced(item)
        }
    }
}

fn push(
    out: &mut Vec<Annotation>,
    rule_id: &'static str,
    level: AnnotationLevel,
    (path, anchor): (&str, Anchor),
    title: String,
    message: String,
) {
    out.push(Annotation {
        rule_id,
        level,
        path: path.to_owned(),
        line: anchor.line,
        end_line: None,
        col: anchor.col,
        title,
        message,
        introduced: anchor.introduced,
    });
}

/// The annotation level for a dead-code finding.
///
/// The level follows the `effective_severity` field of the finding: `error`
/// gives `::error` and `warn` gives `::warning`. A finding without the field
/// (a saved report from an older version) or with an unknown value keeps
/// `fallback`, which is the level those versions used.
fn gate_level(item: &Value, fallback: AnnotationLevel) -> AnnotationLevel {
    match item.get("effective_severity").and_then(Value::as_str) {
        Some("error") => AnnotationLevel::Error,
        Some("warn") => AnnotationLevel::Warning,
        _ => fallback,
    }
}

/// Emit one annotation per item of `env[key]`, with the level from
/// [`gate_level`], the anchor style chosen by `anchor` and the message built
/// by `message`.
fn push_each(
    out: &mut Vec<Annotation>,
    env: &Value,
    key: &str,
    title: &str,
    anchor: fn(&Value) -> Anchor,
    message: impl Fn(&Value) -> String,
) {
    let rule = rule_for_result_key(key).unwrap_or_else(|| panic!("no rule for {key}"));
    for item in arr(env, key) {
        push(
            out,
            rule.report_id(),
            gate_level(item, AnnotationLevel::Warning),
            (s(item, "path"), anchor(item)),
            title.to_owned(),
            message(item),
        );
    }
}

fn no_anchor(item: &Value) -> Anchor {
    Anchor::default().with_introduced(item)
}

fn joined_strs(item: &Value, key: &str, separator: &str) -> String {
    arr(item, key)
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join(separator)
}

/// The qualifier appended to a dead-code annotation whose reachability
/// verdict rests on a file this run never fully read. Empty when the finding
/// carries no `reachability_caveats[]`, so a clean run's annotation stream is
/// byte-identical to what it was before this hedge existed.
///
/// An annotation is the surface that suggests the mutation ("Run: npm
/// uninstall x", "remove the export keyword"), so the qualifier has to travel
/// with it: a suggestion that reads as confident while the evidence behind it
/// is incomplete is the exact failure this mechanism exists to prevent.
fn caveat_note(item: &Value) -> String {
    caveat_labels_for_tokens(arr(item, "reachability_caveats").filter_map(Value::as_str)).map_or_else(
        String::new,
        |labels| {
            format!(
                "\n\nCaveat: {labels}. A file this run did not fully read can hide the reference that would credit this, so verify before removing."
            )
        },
    )
}

fn workspace_context(item: &Value) -> String {
    let workspaces = joined_strs(item, "used_in_workspaces", ", ");
    if !workspaces.is_empty() {
        return format!("\n\nImported in other workspaces: {workspaces}");
    }
    let declaring = joined_strs(item, "declared_and_imported_in", ", ");
    if declaring.is_empty() {
        String::new()
    } else {
        format!("\n\nDeclared and imported in other workspaces: {declaring}")
    }
}

fn dependency_action(item: &Value, pm: PackageManager) -> String {
    if arr(item, "used_in_workspaces").next().is_some() {
        "Move this dependency to the consuming workspace package.json.".to_owned()
    } else {
        format!("Run: {}", pm.remove_command(s(item, "package_name")))
    }
}

fn unused_dependency_message(item: &Value, section: &str, pm: PackageManager) -> String {
    format!(
        "Package '{}' is listed in {section} but never imported by this package.{}\n\n{}{}",
        s(item, "package_name"),
        workspace_context(item),
        dependency_action(item, pm),
        caveat_note(item),
    )
}

fn collect_check(env: &Value, pm: PackageManager, out: &mut Vec<Annotation>) {
    collect_check_files_and_exports(env, out);
    collect_check_dependencies(env, pm, out);
    collect_check_members(env, out);
    collect_check_graph(env, out);
    collect_check_boundaries(env, out);
    collect_check_frameworks(env, out);
    collect_check_components(env, out);
    collect_check_suppressions(env, out);
    collect_check_catalog(env, out);
    collect_prop_drilling(env, out);
    collect_component_shapes(env, out);
}

fn collect_check_files_and_exports(env: &Value, out: &mut Vec<Annotation>) {
    push_each(out, env, "unused_files", "Unused file", no_anchor, |it| {
        format!(
            "No module imports this file, and no entry point reaches it.\nRemove the file, or import it where it is needed.{}",
            caveat_note(it),
        )
    });
    push_each(
        out,
        env,
        "unused_exports",
        "Unused export",
        Anchor::line_col,
        |it| {
            format!(
                "{} {} '{}' is never imported by other modules.\n\nRemove the export keyword or the declaration. If the export is public API, add its file to the entry configuration.{}",
                if b(it, "is_re_export") {
                    "Re-exported"
                } else {
                    "Exported"
                },
                if b(it, "is_type_only") {
                    "type"
                } else {
                    "value"
                },
                s(it, "export_name"),
                caveat_note(it),
            )
        },
    );
    push_each(
        out,
        env,
        "unused_types",
        "Unused type",
        Anchor::line_col,
        |it| {
            format!(
                "{} type '{}' is never imported by other modules.\n\nRemove the export keyword when only this module uses the type.{}",
                if b(it, "is_re_export") {
                    "Re-exported"
                } else {
                    "Exported"
                },
                s(it, "export_name"),
                caveat_note(it),
            )
        },
    );
    push_each(
        out,
        env,
        "private_type_leaks",
        "Private type leak",
        Anchor::line_col,
        |it| {
            format!(
                "Export '{}' references private type '{}'.\n\nExport the referenced type or remove it from the public signature.",
                s(it, "export_name"),
                s(it, "type_name"),
            )
        },
    );
    push_each(
        out,
        env,
        "deprecated_exports_in_use",
        "Deprecated export in use",
        Anchor::line_col,
        deprecated_export_message,
    );
}

fn deprecated_export_message(item: &Value) -> String {
    let count = u(item, "consumer_count");
    let reason = item
        .get("deprecated_reason")
        .and_then(Value::as_str)
        .map_or_else(String::new, |reason| {
            format!("\n\nDeprecation message: {reason}")
        });
    format!(
        "Deprecated export '{}' is still used by {count} consumer{}.{reason}\n\nMove the consumers to the replacement, then remove the export.",
        s(item, "export_name"),
        if count == 1 { "" } else { "s" },
    )
}

fn collect_check_dependencies(env: &Value, pm: PackageManager, out: &mut Vec<Annotation>) {
    push_each(
        out,
        env,
        "unused_dependencies",
        "Unused dependency",
        Anchor::gated_line,
        |it| unused_dependency_message(it, "dependencies", pm),
    );
    push_each(
        out,
        env,
        "unused_dev_dependencies",
        "Unused devDependency",
        Anchor::gated_line,
        |it| unused_dependency_message(it, "devDependencies", pm),
    );
    push_each(
        out,
        env,
        "unused_optional_dependencies",
        "Unused optionalDependency",
        Anchor::gated_line,
        |it| unused_dependency_message(it, "optionalDependencies", pm),
    );
    for dependency in arr(env, "unlisted_dependencies") {
        let package = s(dependency, "package_name");
        for site in arr(dependency, "imported_from") {
            push(
                out,
                Rule::UnlistedDependency.report_id(),
                gate_level(dependency, AnnotationLevel::Warning),
                (
                    s(site, "path"),
                    Anchor::line_col(site).with_introduced(dependency),
                ),
                "Unlisted dependency".to_owned(),
                format!(
                    "Package '{package}' is imported here but not listed in package.json.\n\nRun: {}",
                    pm.add_command(package),
                ),
            );
        }
    }
    for binary in arr(env, "unlisted_binaries") {
        let name = s(binary, "binary_name");
        for site in arr(binary, "used_in") {
            push(
                out,
                Rule::UnlistedBinary.report_id(),
                gate_level(binary, AnnotationLevel::Warning),
                (
                    s(site, "path"),
                    Anchor::line_col(site).with_introduced(binary),
                ),
                "Unlisted binary".to_owned(),
                format!(
                    "Binary '{name}' runs here, but no installed or listed package provides it.\n\nAdd the package that provides it to devDependencies, or add '{name}' to ignoreBinaries when the system provides it.",
                ),
            );
        }
    }
    push_each(
        out,
        env,
        "type_only_dependencies",
        "Type-only dependency",
        Anchor::gated_line,
        |it| {
            format!(
                "Package '{}' is only used via type imports.\n\nMove it from dependencies to devDependencies.",
                s(it, "package_name"),
            )
        },
    );
    push_each(
        out,
        env,
        "test_only_dependencies",
        "Test-only dependency",
        Anchor::gated_line,
        |it| {
            format!(
                "Package '{}' is only imported from test or config files.\n\nMove it from dependencies to devDependencies.",
                s(it, "package_name"),
            )
        },
    );
    push_each(
        out,
        env,
        "dev_dependencies_in_production",
        "Dev dependency in production",
        Anchor::gated_line,
        |it| {
            format!(
                "Package '{}' is a devDependency imported by production code at runtime.\n\nMove it from devDependencies to dependencies so a production-only install does not break at runtime.",
                s(it, "package_name"),
            )
        },
    );
}

fn collect_check_graph(env: &Value, out: &mut Vec<Annotation>) {
    push_each(
        out,
        env,
        "unresolved_imports",
        "Unresolved import",
        Anchor::line_col,
        |it| {
            format!(
                "Import '{}' could not be resolved to a file or package.\n\nFix the import path or the path alias, or install the missing package.",
                s(it, "specifier"),
            )
        },
    );
    for duplicate in arr(env, "duplicate_exports") {
        let name = s(duplicate, "export_name");
        let locations: Vec<&Value> = arr(duplicate, "locations").collect();
        let listing = locations
            .iter()
            .map(|location| format!("- {}:{}", s(location, "path"), num(location, "line")))
            .collect::<Vec<_>>()
            .join("\n");
        for location in &locations {
            push(
                out,
                Rule::DuplicateExport.report_id(),
                gate_level(duplicate, AnnotationLevel::Warning),
                (
                    s(location, "path"),
                    Anchor::line_col(location).with_introduced(duplicate),
                ),
                "Duplicate export".to_owned(),
                format!(
                    "Export '{name}' is defined in {} modules:\n{listing}\n\nKeep the export in one module.",
                    locations.len(),
                ),
            );
        }
    }
    for cycle in arr(env, "circular_dependencies") {
        let files: Vec<&str> = arr(cycle, "files").filter_map(Value::as_str).collect();
        let first = files.first().copied().unwrap_or_default();
        push(
            out,
            Rule::CircularDependency.report_id(),
            gate_level(cycle, AnnotationLevel::Warning),
            (first, Anchor::gated_line_col(cycle)),
            "Circular dependency".to_owned(),
            format!(
                "Circular import: {} -> {first}\n\nMove the shared code to a new module that each file imports.",
                files.join(" -> "),
            ),
        );
    }
    for cycle in arr(env, "re_export_cycles") {
        let files: Vec<&str> = arr(cycle, "files").filter_map(Value::as_str).collect();
        let kind = s(cycle, "kind");
        let headline = if kind == "self-loop" {
            "Self-loop: this file re-exports from itself.".to_owned()
        } else {
            format!(
                "Re-export cycle ({} files): {}.",
                files.len(),
                files.join(" <-> "),
            )
        };
        let remedy = if kind == "self-loop" {
            "Remove the `export * from './'` (or equivalent) inside this file."
        } else {
            "Remove one `export * from` statement on any one member file to break the cycle."
        };
        push(
            out,
            Rule::ReExportCycle.report_id(),
            gate_level(cycle, AnnotationLevel::Warning),
            (
                files.first().copied().unwrap_or_default(),
                Anchor::gated_line_col(cycle),
            ),
            "Re-export cycle".to_owned(),
            format!(
                "{headline}\n\nAn import through a member of the loop can resolve to nothing.\n{remedy}",
            ),
        );
    }
    collect_check_package_cycles(env, out);
}

fn collect_check_package_cycles(env: &Value, out: &mut Vec<Annotation>) {
    for cycle in arr(env, "package_cycles") {
        let packages: Vec<&str> = arr(cycle, "packages").filter_map(Value::as_str).collect();
        let Some(anchor) = arr(cycle, "edges").next() else {
            continue;
        };
        let first = packages.first().copied().unwrap_or_default();
        let hops = arr(cycle, "edges")
            .map(|edge| {
                let type_tag = if edge.get("type_only").and_then(Value::as_bool) == Some(true) {
                    " (type-only)"
                } else {
                    ""
                };
                format!(
                    "- {} -> {}: {}:{}{type_tag}",
                    s(edge, "from_package"),
                    s(edge, "to_package"),
                    s(edge, "path"),
                    num(edge, "line"),
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        let note = if cycle.get("group_truncated").and_then(Value::as_bool) == Some(true) {
            format!(
                "\nNote: {}. Break this cycle and run again to see the rest.",
                fallow_types::results::PackageCycle::GROUP_TRUNCATED_NOTE
            )
        } else {
            String::new()
        };
        push(
            out,
            Rule::PackageCycle.report_id(),
            gate_level(cycle, AnnotationLevel::Warning),
            (
                s(anchor, "path"),
                Anchor::line_col(anchor).with_introduced(cycle),
            ),
            "Package cycle".to_owned(),
            format!(
                "Workspace packages import each other in a loop: {} -> {first}\n{hops}\n\nRemove the imports on one hop. A package cycle has no build order.{note}",
                packages.join(" -> "),
            ),
        );
    }
}

/// The annotation text of one boundary violation. An `internal_file` finding
/// names the public entry files of the target zone.
fn boundary_annotation_message(violation: &Value) -> String {
    let edge = format!(
        "{} -> {}",
        s(violation, "from_path"),
        s(violation, "to_path")
    );
    if s(violation, "reason") != "internal_file" {
        return format!(
            "Import from zone '{}' to zone '{}' is not allowed.\n{edge}\n\nImport through an allowed zone, or move the code.",
            s(violation, "from_zone"),
            s(violation, "to_zone"),
        );
    }
    let entries: Vec<&str> = arr(violation, "public_files")
        .filter_map(Value::as_str)
        .collect();
    let fix = if entries.is_empty() {
        "No file of the zone matches its publicFiles globs.".to_owned()
    } else {
        format!("Import it through {}.", entries.join(", "))
    };
    format!(
        "{} is not a public entry file of zone '{}'.\n{edge}\n\n{fix}",
        s(violation, "to_path"),
        s(violation, "to_zone"),
    )
}

fn collect_check_boundaries(env: &Value, out: &mut Vec<Annotation>) {
    for violation in arr(env, "boundary_violations") {
        push(
            out,
            Rule::BoundaryViolation.report_id(),
            gate_level(violation, AnnotationLevel::Warning),
            (s(violation, "from_path"), Anchor::gated_line_col(violation)),
            "Boundary violation".to_owned(),
            boundary_annotation_message(violation),
        );
    }
    push_each(
        out,
        env,
        "boundary_coverage_violations",
        "Boundary coverage",
        Anchor::gated_line_col,
        |_| {
            "File does not match any configured architecture boundary zone.\n\nAdd the file to a zone pattern or allow-list it with boundaries.coverage.allowUnmatched.".to_owned()
        },
    );
    push_each(
        out,
        env,
        "boundary_call_violations",
        "Boundary call violation",
        Anchor::gated_line_col,
        |it| {
            format!(
                "Call to '{}' matches forbidden pattern '{}' in zone '{}'.\n\nMove the call to an allowed zone, or change boundaries.calls.forbidden.",
                s(it, "callee"),
                s(it, "pattern"),
                s(it, "zone"),
            )
        },
    );
    for violation in arr(env, "policy_violations") {
        let level = if s(violation, "severity") == "error" {
            AnnotationLevel::Error
        } else {
            AnnotationLevel::Warning
        };
        let message_suffix = violation
            .get("message")
            .and_then(Value::as_str)
            .map(|message| format!("\n\n{message}"))
            .unwrap_or_default();
        push(
            out,
            Rule::PolicyViolation.report_id(),
            level,
            (s(violation, "path"), Anchor::gated_line_col(violation)),
            "Policy violation".to_owned(),
            format!(
                "'{}' is banned by rule '{}/{}'.{message_suffix}",
                s(violation, "matched"),
                s(violation, "pack"),
                s(violation, "rule_id"),
            ),
        );
    }
}

fn collect_check_frameworks(env: &Value, out: &mut Vec<Annotation>) {
    push_each(
        out,
        env,
        "invalid_client_exports",
        "Invalid client export",
        Anchor::line_col,
        |it| {
            format!(
                "Export '{}' is not allowed in a \"{directive}\" file (Next.js server-only / route-config name).\n\nMove the server-only export to a non-client module, or remove the \"{directive}\" directive.",
                s(it, "export_name"),
                directive = s(it, "directive"),
            )
        },
    );
    push_each(
        out,
        env,
        "mixed_client_server_barrels",
        "Mixed client/server barrel",
        Anchor::line_col,
        |it| {
            format!(
                "This barrel re-exports both a \"use client\" module ('{}') and a server-only module ('{}'); one import drags the other's directive across the boundary.\n\nSplit the barrel so client and server-only modules are re-exported from separate entry points.",
                s(it, "client_origin"),
                s(it, "server_origin"),
            )
        },
    );
    push_each(
        out,
        env,
        "misplaced_directives",
        "Misplaced directive",
        Anchor::line_col,
        |it| {
            format!(
                "Directive \"{}\" is not in the leading position, so the RSC bundler ignores it.\n\nMove the directive to the very top of the file, above every import.",
                s(it, "directive"),
            )
        },
    );
    push_each(
        out,
        env,
        "unused_server_actions",
        "Unused server action",
        Anchor::line_col,
        |it| {
            format!(
                "Server Action '{}' in this \"use server\" file is referenced by no project code.\n\nThe action stays POST-able, but nothing calls it. Remove it to shrink the action surface, or wire it up to a consumer.",
                s(it, "action_name"),
            )
        },
    );
    push_each(
        out,
        env,
        "route_collisions",
        "Route collision",
        no_anchor,
        |it| {
            format!(
                "This route file resolves to '{}', also owned by {} other file(s). Next.js fails the build because a URL can have only one owner.\n\nMove or merge one of the colliding files; route groups and parallel slots do not change the URL.",
                s(it, "url"),
                arr(it, "conflicting_paths").count(),
            )
        },
    );
    push_each(
        out,
        env,
        "dynamic_segment_name_conflicts",
        "Dynamic segment conflict",
        no_anchor,
        |it| {
            format!(
                "Dynamic segments at '{}' use different slug names ({}). Next.js requires one consistent name per dynamic path.\n\nRename the dynamic segments at this position to a single slug name.",
                s(it, "position"),
                joined_strs(it, "conflicting_segments", ", "),
            )
        },
    );
}

fn collect_constant_parameters(env: &Value, out: &mut Vec<Annotation>) {
    push_each(
        out,
        env,
        "constant_parameters",
        "Constant parameter",
        Anchor::line_col,
        |it| {
            format!(
                "Parameter '{}' of '{}' is passed in one way by each visible call ({}). {}",
                crate::report::github::constant_parameter_label(it),
                s(it, "function_name"),
                s(it, "reason"),
                s(it, "explanation")
            )
        },
    );
}

fn collect_check_components(env: &Value, out: &mut Vec<Annotation>) {
    push_each(
        out,
        env,
        "unrendered_components",
        "Unrendered component",
        Anchor::line_col,
        |it| {
            format!(
                "{} component '{}' is reachable but rendered nowhere: no tag, no dynamic binding, no registration.\n\nRender it where it is needed, or remove the component and the re-export keeping it reachable.",
                s(it, "framework"),
                s(it, "component_name"),
            )
        },
    );
    collect_constant_parameters(env, out);
    push_each(
        out,
        env,
        "absent_component_props",
        "Absent optional component prop",
        Anchor::line_col,
        |it| {
            format!(
                "Optional prop '{}.{}' is absent from inspected callers. {}",
                s(it, "component_name"),
                s(it, "prop_name"),
                s(it, "explanation")
            )
        },
    );
    push_each(
        out,
        env,
        "unused_component_props",
        "Unused component prop",
        Anchor::line_col,
        |it| {
            format!(
                "Prop '{}' on component '{}' is referenced nowhere in its own component (neither script nor template).\n\nRemove the prop, or use it. If it is part of a deliberately-stable public API, suppress this finding.",
                s(it, "prop_name"),
                s(it, "component_name"),
            )
        },
    );
    push_each(
        out,
        env,
        "unused_component_emits",
        "Unused component emit",
        Anchor::line_col,
        |it| {
            format!(
                "Emit '{}' on component '{}' is emitted nowhere in its own component.\n\nRemove the emit, or emit it. If it is part of a deliberately-stable public API, suppress this finding.",
                s(it, "emit_name"),
                s(it, "component_name"),
            )
        },
    );
    push_each(
        out,
        env,
        "unused_component_inputs",
        "Unused component input",
        Anchor::line_col,
        |it| {
            format!(
                "Input '{}' on component '{}' is read nowhere in its own component (neither class body nor template).\n\nRemove the input, or use it. If it is part of a deliberately-stable public API, suppress this finding.",
                s(it, "input_name"),
                s(it, "component_name"),
            )
        },
    );
    push_each(
        out,
        env,
        "unused_component_outputs",
        "Unused component output",
        Anchor::line_col,
        |it| {
            format!(
                "Output '{}' on component '{}' is emitted nowhere in its own component.\n\nRemove the output, or emit it. If it is part of a deliberately-stable public API, suppress this finding.",
                s(it, "output_name"),
                s(it, "component_name"),
            )
        },
    );
    collect_check_component_wiring(env, out);
}

fn collect_check_component_wiring(env: &Value, out: &mut Vec<Annotation>) {
    push_each(
        out,
        env,
        "unused_svelte_events",
        "Unused Svelte event",
        Anchor::line_col,
        |it| {
            format!(
                "Event '{}' dispatched by component '{}' is listened to nowhere in the project.\n\nRemove the dispatched event, or listen for it. If it is part of a deliberately-stable public API, suppress this finding.",
                s(it, "event_name"),
                s(it, "component_name"),
            )
        },
    );
    push_each(
        out,
        env,
        "duplicate_export_aliases",
        "Duplicate export alias",
        Anchor::line_col,
        |it| {
            let names = arr(it, "export_names")
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "'{}' is exported under several names: {names}.\n\nKeep one export name, or add the names to ignoreExports when they are an intentional public API.",
                s(it, "local_name"),
            )
        },
    );
    push_each(
        out,
        env,
        "unused_effect_layers",
        "Unused Effect layer",
        Anchor::line_col,
        |it| {
            format!(
                "Layer '{}' is composed only into layers that nothing uses.\n\nRemove the unused consumer layers first, then this layer, or compose it into a layer that reaches a runtime.",
                s(it, "name"),
            )
        },
    );
    push_each(
        out,
        env,
        "unused_tagged_errors",
        "Unused tagged error",
        Anchor::line_col,
        |it| {
            format!(
                "Tagged error '{}' (tag '{}') is never constructed or failed with in the project.\n\nFail with it where the condition occurs, or remove the class and its catchTag handlers.",
                s(it, "name"),
                s(it, "tag"),
            )
        },
    );
    push_each(
        out,
        env,
        "unproduced_catch_tags",
        "Unproduced catch tag",
        Anchor::line_col,
        |it| {
            format!(
                "No code in the project produces tag '{}', so this catchTag handler never runs.\n\nRemove the handler, or fail with the error where the condition occurs.",
                s(it, "tag"),
            )
        },
    );
    push_each(
        out,
        env,
        "unprovided_injects",
        "Unprovided inject",
        Anchor::line_col,
        |it| {
            format!(
                "{} inject for key '{}' has no matching provider in the project.\n\nAdd a provide/setContext for this key, or remove the dead inject.",
                s(it, "framework"),
                s(it, "key_name"),
            )
        },
    );
    push_each(
        out,
        env,
        "unused_load_data_keys",
        "Unused load data key",
        Anchor::line_only,
        |it| {
            format!(
                "Route data return key '{}' is read by no consumer (no read in the route component, page.data or useLoaderData()).\n\nThe key runs a real server fetch / DB cost per request for data nothing renders. Remove the key, or use it.",
                s(it, "key_name"),
            )
        },
    );
}

fn stale_suppression_message(item: &Value) -> (String, String) {
    let origin = item.get("origin").cloned().unwrap_or(Value::Null);
    let comment_form = if b(&origin, "is_range") {
        "fallow-ignore-start"
    } else if b(&origin, "is_file_level") {
        "fallow-ignore-file"
    } else {
        "fallow-ignore-next-line"
    };
    if s(&origin, "type") == "jsdoc_tag" {
        return (
            "Stale @expected-unused".to_owned(),
            format!(
                "The @expected-unused tag on '{}' is stale because the export is now used.\n\nRemove the @expected-unused tag.",
                s(&origin, "export_name"),
            ),
        );
    }
    if origin.get("kind_known").and_then(Value::as_bool) == Some(false) {
        return (
            "Unknown suppression kind".to_owned(),
            fallow_types::suppress::unknown_suppression_message(s(&origin, "finding_kind")),
        );
    }
    let kind_clause = origin
        .get("finding_kind")
        .and_then(Value::as_str)
        .map(|kind| format!(" for '{kind}'"))
        .unwrap_or_default();
    (
        "Stale suppression".to_owned(),
        format!(
            "This '{comment_form}' comment{kind_clause} no longer matches any active finding.\n\nRemove the suppression comment.",
        ),
    )
}

fn collect_check_suppressions(env: &Value, out: &mut Vec<Annotation>) {
    for item in arr(env, "stale_suppressions") {
        let (title, message) = stale_suppression_message(item);
        push(
            out,
            if b(item, "missing_reason") {
                Rule::MissingSuppressionReason
            } else {
                Rule::StaleSuppression
            }
            .report_id(),
            gate_level(item, AnnotationLevel::Warning),
            (s(item, "path"), Anchor::line_col(item)),
            title,
            message,
        );
    }
}

fn unresolved_catalog_reference_message(item: &Value) -> String {
    let catalog = s(item, "catalog_name");
    let (reference, described) = if catalog == "default" {
        (String::new(), "the default catalog".to_owned())
    } else {
        (catalog.to_owned(), format!("catalog '{catalog}'"))
    };
    let available = joined_strs(item, "available_in_catalogs", ", ");
    let remedy = if available.is_empty() {
        "Add this package to the named catalog in pnpm-workspace.yaml, or remove the reference and pin a hardcoded version.".to_owned()
    } else {
        format!(
            "Available in: {available}.\nSwitch the reference to a catalog that declares this package, or add it to the named catalog.",
        )
    };
    format!(
        "Package '{}' is referenced via `catalog:{reference}` but {described} does not declare it. `pnpm install` will fail.\n\n{remedy}",
        s(item, "entry_name"),
    )
}

fn collect_check_catalog(env: &Value, out: &mut Vec<Annotation>) {
    push_each(
        out,
        env,
        "unused_catalog_entries",
        "Unused catalog entry",
        Anchor::line_only,
        |it| {
            let consumers = joined_strs(it, "hardcoded_consumers", ", ");
            let remedy = if consumers.is_empty() {
                "Remove the entry from pnpm-workspace.yaml.".to_owned()
            } else {
                format!(
                    "Hardcoded consumers: {consumers}.\nSwitch them to catalog: before removing."
                )
            };
            format!(
                "Catalog entry '{}' (catalog '{}') is not referenced by any workspace package via the catalog: protocol.\n\n{remedy}",
                s(it, "entry_name"),
                s(it, "catalog_name"),
            )
        },
    );
    push_each(
        out,
        env,
        "empty_catalog_groups",
        "Empty catalog group",
        Anchor::line_only,
        |it| {
            format!(
                "Catalog group '{}' has no entries.\n\nRemove the empty group header from pnpm-workspace.yaml.",
                s(it, "catalog_name"),
            )
        },
    );
    for item in arr(env, "unresolved_catalog_references") {
        push(
            out,
            Rule::UnresolvedCatalogReference.report_id(),
            gate_level(item, AnnotationLevel::Error),
            (s(item, "path"), Anchor::line_only(item)),
            "Unresolved catalog reference".to_owned(),
            unresolved_catalog_reference_message(item),
        );
    }
    push_each(
        out,
        env,
        "unused_dependency_overrides",
        "Unused dependency override",
        Anchor::line_only,
        |it| {
            let target = s(it, "target_package");
            let hint = it
                .get("hint")
                .and_then(Value::as_str)
                .map(|hint| format!("{hint}.\n"))
                .unwrap_or_default();
            format!(
                "Override `{}` forces `{target}` to `{}` but no workspace package depends on `{target}`.\n\n{hint}Delete the entry, or scope it under a real parent (`pkg>{target}`) if it pins a transitive.",
                s(it, "raw_key"),
                s(it, "version_range"),
            )
        },
    );
    for item in arr(env, "misconfigured_dependency_overrides") {
        let reason = item
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or("unparsable");
        push(
            out,
            Rule::MisconfiguredDependencyOverride.report_id(),
            gate_level(item, AnnotationLevel::Error),
            (s(item, "path"), Anchor::line_only(item)),
            "Misconfigured dependency override".to_owned(),
            format!(
                "Override `{}` -> `{}` is malformed ({reason}). The active package manager will reject or ignore this entry.\n\nFix the key or value to match its override grammar, or remove the entry.",
                s(item, "raw_key"),
                s(item, "raw_value"),
            ),
        );
    }
}

fn short_path(path: &str) -> String {
    let segments: Vec<&str> = path.split('/').collect();
    if segments.len() > 3 {
        segments[segments.len() - 3..].join("/")
    } else {
        segments.join("/")
    }
}

fn collect_duplication(env: &Value, out: &mut Vec<Annotation>) {
    collect_clone_groups(env, &[], out);
    collect_range_marker_problems(env, out);
    collect_check_suppressions(env, out);
}

/// The duplication section of an audit. Each clone instance takes the level
/// of the audit grade, the same grade as the audit SARIF output: `error`,
/// `warning` or `notice`.
fn collect_audit_duplication(envelope: &Value, out: &mut Vec<Annotation>) {
    let Some(section) = envelope
        .get("duplication")
        .filter(|section| !section.is_null())
    else {
        return;
    };
    let grades = super::sarif::audit_clone_sarif_grades_of(envelope);
    collect_clone_groups(section, &grades, out);
    collect_range_marker_problems(section, out);
    collect_check_suppressions(section, out);
}

/// One annotation per clone instance. `grades` holds the audit grade of each
/// clone group. Without a grade of this report, each instance is a warning.
fn collect_clone_groups(
    env: &Value,
    grades: &[fallow_output::CloneGroupSarifGrade],
    out: &mut Vec<Annotation>,
) {
    let groups: Vec<&Value> = arr(env, "clone_groups").collect();
    let grades = (grades.len() == groups.len()).then_some(grades);
    for (group_index, group) in groups.into_iter().enumerate() {
        let instances: Vec<&Value> = arr(group, "instances").collect();
        let levels = grades.and_then(|grades| grades.get(group_index));
        for (position, instance) in instances.iter().enumerate() {
            // Exclude identical instances from the "Also in" list.
            let others = instances
                .iter()
                .filter(|other| ***other != **instance)
                .fold(String::new(), |mut acc, other| {
                    use std::fmt::Write as _;
                    let _ = write!(
                        acc,
                        "\n- {}:{}-{}",
                        short_path(s(other, "file")),
                        num(other, "start_line"),
                        num(other, "end_line"),
                    );
                    acc
                });
            let level = match levels.and_then(|grade| grade.levels.get(position)) {
                Some(&"error") => AnnotationLevel::Error,
                Some(&"note") => AnnotationLevel::Notice,
                None if s(group, "effective_severity") == "error" => AnnotationLevel::Error,
                _ => AnnotationLevel::Warning,
            };
            out.push(Annotation {
                level,
                path: s(instance, "file").to_owned(),
                line: Some(u(instance, "start_line")),
                end_line: Some(u(instance, "end_line")),
                col: Some(one_based_col(u(instance, "start_col"))),
                rule_id: Rule::CodeDuplication.report_id(),
                title: "Code duplication".to_owned(),
                message: format!(
                    "{} duplicated lines ({} tokens)\n\n{} copies. Also in:{others}\n\nMove the duplicate code to one shared function.",
                    num(group, "line_count"),
                    num(group, "token_count"),
                    instances.len(),
                ),
                introduced: group.get("introduced").and_then(Value::as_bool),
            });
        }
    }
}

/// One annotation per `fallow-ignore-start` / `fallow-ignore-end` marker with
/// a problem. Such a marker suppresses nothing.
fn collect_range_marker_problems(env: &Value, out: &mut Vec<Annotation>) {
    for problem in arr(env, "range_marker_problems") {
        let Some(kind) = problem
            .get("problem")
            .cloned()
            .and_then(|kind| serde_json::from_value::<RangeMarkerProblemKind>(kind).ok())
        else {
            continue;
        };
        let token = problem
            .get("token")
            .and_then(Value::as_str)
            .map(|token| format!(" (`{token}`)"))
            .unwrap_or_default();
        out.push(Annotation {
            rule_id: Rule::InvalidSuppressionMarker.report_id(),
            level: gate_level(problem, AnnotationLevel::Warning),
            path: s(problem, "path").to_owned(),
            line: Some(u(problem, "line")),
            end_line: None,
            col: None,
            title: "Invalid suppression marker".to_owned(),
            message: format!(
                "{}{token}.\n\nFix the marker: a range needs `// fallow-ignore-start code-duplication` and `// fallow-ignore-end code-duplication`, each on its own line.",
                kind.description(),
            ),
            introduced: problem.get("introduced").and_then(Value::as_bool),
        });
    }
}

fn threshold(env: &Value, key: &str, default: &str) -> String {
    env.get("summary")
        .and_then(|summary| summary.get(key))
        .filter(|value| !value.is_null())
        .map_or_else(|| default.to_owned(), fmt_num)
}

/// Workflow-command level of a complexity finding.
///
/// The gate severity from the `complexity-*` rules sets the level: `error`
/// gives `::error` and `warn` gives `::warning`, whatever the band. The band
/// stays in the title and the message. A saved report without
/// `effective_severity` (from an older version) keeps the old band mapping:
/// `critical` and `high` give `::error`, `moderate` gives `::warning`.
fn complexity_level(finding: &Value, band: &str) -> AnnotationLevel {
    let band_level = if matches!(band, "critical" | "high") {
        AnnotationLevel::Error
    } else {
        AnnotationLevel::Warning
    };
    gate_level(finding, band_level)
}

struct ComplexityThresholds {
    cyclomatic: String,
    cognitive: String,
    crap: String,
}

/// Ceilings a single finding was evaluated against: its `effective_thresholds`
/// when a `thresholdOverrides` entry moved them, otherwise the run's global
/// summary ceilings. The `Value`-side mirror of
/// `ComplexityViolation::resolved_thresholds`, which this renderer cannot call
/// because it works over the serialized envelope (issue #2163).
fn finding_thresholds(finding: &Value, run: &ComplexityThresholds) -> ComplexityThresholds {
    let effective = finding.get("effective_thresholds");
    let pick = |key: &str, fallback: &str| {
        effective
            .and_then(|thresholds| thresholds.get(key))
            .filter(|value| !value.is_null())
            .map_or_else(|| fallback.to_owned(), fmt_num)
    };
    ComplexityThresholds {
        cyclomatic: pick("max_cyclomatic", &run.cyclomatic),
        cognitive: pick("max_cognitive", &run.cognitive),
        crap: pick("max_crap", &run.crap),
    }
}

/// The advice line of a cyclomatic or cognitive annotation. It names no
/// split: advice to move code to helper functions gives single-use helpers
/// that pass the threshold and are harder to read (issue #5246).
const READABILITY_ADVICE: &str = "Make the function easier to read: use guard clauses, a named predicate or a lookup table. Do not move code to a helper only to pass the threshold.";

/// The advice line of a CRAP annotation. At full coverage the CRAP score is
/// the cyclomatic complexity, so tests alone cannot clear a function whose
/// cyclomatic complexity is at or above the CRAP threshold.
fn crap_advice(finding: &Value, ctx: &ComplexityThresholds) -> String {
    let cyclomatic = finding.get("cyclomatic").and_then(Value::as_f64);
    let threshold = ctx.crap.parse::<f64>().ok();
    let tests_can_clear = match (cyclomatic, threshold) {
        (Some(cyclomatic), Some(threshold)) => cyclomatic < threshold,
        _ => true,
    };
    if tests_can_clear {
        "Add tests for the function first. CRAP grows with complexity and falls with test coverage."
            .to_owned()
    } else {
        format!(
            "Add tests for the function first. Tests alone cannot bring the score under the threshold, because the score at full coverage is the cyclomatic complexity. {READABILITY_ADVICE}"
        )
    }
}

fn complexity_annotation(finding: &Value, ctx: &ComplexityThresholds) -> (String, String) {
    let severity = finding
        .get("severity")
        .and_then(Value::as_str)
        .unwrap_or("moderate");
    let name = s(finding, "name");
    let cyclomatic = num(finding, "cyclomatic");
    let cognitive = num(finding, "cognitive");
    let lines = num(finding, "line_count");
    let crap_line = finding
        .get("crap")
        .filter(|crap| !crap.is_null())
        .map(|crap| format!("- CRAP: {} (threshold: {})\n", fmt_num(crap), ctx.crap))
        .unwrap_or_default();
    match s(finding, "exceeded") {
        "file_lines" => (
            "Long file".to_owned(),
            format!(
                "File has {lines} lines (threshold: {}).\n\nMove groups of related exports to their own modules.",
                num(finding, "max_file_lines"),
            ),
        ),
        "crap" | "cyclomatic_crap" | "cognitive_crap" | "all" => (
            format!("High CRAP score ({severity})"),
            format!(
                "Function '{name}' has a CRAP score of {} (threshold: {}).\n\n- Severity: {severity}\n- Cyclomatic: {cyclomatic}\n- Cognitive: {cognitive}\n{crap_line}- Lines: {lines}\n\n{}",
                num(finding, "crap"),
                ctx.crap,
                crap_advice(finding, ctx),
            ),
        ),
        "both" => (
            format!("High complexity ({severity})"),
            format!(
                "Function '{name}' exceeds both complexity thresholds:\n\n- Severity: {severity}\n- Cyclomatic: {cyclomatic} (threshold: {})\n- Cognitive: {cognitive} (threshold: {})\n{crap_line}- Lines: {lines}\n\n{READABILITY_ADVICE}",
                ctx.cyclomatic, ctx.cognitive,
            ),
        ),
        "cyclomatic" => (
            format!("High cyclomatic complexity ({severity})"),
            format!(
                "Function '{name}' has {cyclomatic} code paths (threshold: {}).\n\n- Severity: {severity}\n- Cyclomatic: {cyclomatic}\n- Cognitive: {cognitive}\n{crap_line}- Lines: {lines}\n\n{READABILITY_ADVICE}",
                ctx.cyclomatic,
            ),
        ),
        _ => (
            format!("High cognitive complexity ({severity})"),
            format!(
                "Function '{name}' is hard to understand (cognitive: {cognitive}, threshold: {}).\n\n- Severity: {severity}\n- Cyclomatic: {cyclomatic}\n- Cognitive: {cognitive}\n{crap_line}- Lines: {lines}\n\n{READABILITY_ADVICE}",
                ctx.cognitive,
            ),
        ),
    }
}

fn collect_health(env: &Value, out: &mut Vec<Annotation>) {
    let ctx = ComplexityThresholds {
        cyclomatic: threshold(env, "max_cyclomatic_threshold", "20"),
        cognitive: threshold(env, "max_cognitive_threshold", "15"),
        crap: threshold(env, "max_crap_threshold", "30"),
    };
    for finding in arr(env, "findings") {
        let severity = finding
            .get("severity")
            .and_then(Value::as_str)
            .unwrap_or("moderate");
        let Some(rule_id) = rules::complexity(finding) else {
            continue;
        };
        let (title, message) = complexity_annotation(finding, &finding_thresholds(finding, &ctx));
        push(
            out,
            rule_id,
            complexity_level(finding, severity),
            (s(finding, "path"), Anchor::line_col(finding)),
            title,
            super::github::with_audit_growth(finding, message),
        );
    }
    for row in arr(env, "threshold_findings") {
        if let Ok(finding) = fallow_output::InvalidThresholdOverrideFinding::deserialize(row) {
            push(
                out,
                Rule::InvalidThresholdOverride.report_id(),
                gate_level(row, AnnotationLevel::Warning),
                (s(row, "path"), Anchor::line_only(row)),
                "Invalid threshold override".to_owned(),
                finding.description(),
            );
        }
    }
    collect_runtime_coverage(env, out);
    collect_coverage_intelligence(env, out);
    collect_targets(env, out);
}

fn collect_audit_styling(env: &Value, out: &mut Vec<Annotation>) {
    for finding in arr(env, "styling_findings") {
        let Some(rule) = rules::styling(finding) else {
            continue;
        };
        push(
            out,
            rule.report_id(),
            gate_level(finding, AnnotationLevel::Warning),
            (s(finding, "path"), Anchor::line_only(finding)),
            format!("fallow/{}", s(finding, "code")),
            format!(
                "[{}] {}: {}",
                s(finding, "code"),
                s(finding, "sub_kind"),
                s(finding, "value"),
            ),
        );
    }
}

fn collect_runtime_coverage(env: &Value, out: &mut Vec<Annotation>) {
    let Some(runtime) = env.get("runtime_coverage") else {
        return;
    };
    for finding in arr(runtime, "findings") {
        let verdict = s(finding, "verdict");
        let Some(rule_id) = rules::runtime(finding) else {
            continue;
        };
        let level = if verdict == "coverage_unavailable" {
            AnnotationLevel::Notice
        } else {
            AnnotationLevel::Warning
        };
        let invocations = finding
            .get("invocations")
            .filter(|value| !value.is_null())
            .map_or_else(|| "-".to_owned(), fmt_num);
        let evidence = finding.get("evidence").cloned().unwrap_or(Value::Null);
        let tracking = evidence
            .get("untracked_reason")
            .and_then(Value::as_str)
            .map_or_else(
                || s(&evidence, "v8_tracking").to_owned(),
                |reason| format!("{} ({reason})", s(&evidence, "v8_tracking")),
            );
        // A statically-unused function whose only remaining references live in
        // test files is not dead code, so the annotation says so next to the
        // static verdict rather than leaving a bare "unused".
        let static_status = if evidence
            .get("test_only_reference")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            format!(
                "{} (referenced only from tests)",
                s(&evidence, "static_status")
            )
        } else {
            s(&evidence, "static_status").to_owned()
        };
        let advice = arr(finding, "actions")
            .next()
            .and_then(|action| action.get("description"))
            .and_then(Value::as_str)
            .unwrap_or("Review the runtime evidence before changing this path.");
        push(
            out,
            rule_id,
            level,
            (s(finding, "path"), Anchor::line_only(finding)),
            format!("Runtime coverage ({verdict})"),
            format!(
                "Function '{}' is flagged by runtime coverage.\n\n- Verdict: {verdict}\n- Invocations: {invocations}\n- Confidence: {}\n- Static: {static_status}\n- Tests: {}\n- V8: {tracking}\n\n{advice}",
                s(finding, "function"),
                s(finding, "confidence"),
                s(&evidence, "test_coverage"),
            ),
        );
    }
}

fn collect_coverage_intelligence(env: &Value, out: &mut Vec<Annotation>) {
    let Some(intelligence) = env.get("coverage_intelligence") else {
        return;
    };
    for finding in arr(intelligence, "findings") {
        let verdict = s(finding, "verdict");
        if matches!(verdict, "clean" | "unknown") {
            continue;
        }
        let recommendation = s(finding, "recommendation");
        let Some(rule_id) = rules::recommendation(finding) else {
            continue;
        };
        let level = if matches!(verdict, "risky-change-detected" | "high-confidence-delete") {
            AnnotationLevel::Error
        } else {
            AnnotationLevel::Warning
        };
        let identity = finding
            .get("identity")
            .and_then(Value::as_str)
            .unwrap_or("code");
        push(
            out,
            rule_id,
            level,
            (s(finding, "path"), Anchor::line_only(finding)),
            format!("Coverage intelligence ({recommendation})"),
            format!("'{identity}' coverage intelligence verdict: {verdict} ({recommendation})"),
        );
    }
}

fn collect_targets(env: &Value, out: &mut Vec<Annotation>) {
    let targets = env
        .get("targets")
        .filter(|value| !value.is_null())
        .or_else(|| env.get("refactoring_targets"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    // Annotate only the first five targets.
    for target in targets.iter().take(5) {
        let factors = target
            .get("factors")
            .and_then(Value::as_array)
            .map(|factors| {
                factors
                    .iter()
                    .map(|factor| {
                        let detail = factor
                            .get("detail")
                            .and_then(Value::as_str)
                            .map_or_else(|| num(factor, "value"), str::to_owned);
                        format!("- {}: {detail}", s(factor, "metric"))
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        push(
            out,
            "fallow/refactoring-target",
            AnnotationLevel::Notice,
            (s(target, "path"), Anchor::default()),
            format!("Refactoring target ({} effort)", s(target, "effort")),
            format!(
                "Priority: {}. Confidence: {}.\n\n{}\n\n{factors}",
                num(target, "priority"),
                s(target, "confidence"),
                s(target, "recommendation"),
            ),
        );
    }
}

/// Keep the rule level separate from the verification priority of the candidate.
fn collect_security(env: &Value, out: &mut Vec<Annotation>) {
    for finding in arr(env, "security_findings") {
        let kind = s(finding, "kind");
        let Some(rule) = fallow_output::wire::security_rule(finding) else {
            continue;
        };
        let severity = finding
            .get("severity")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let callee = finding
            .get("candidate")
            .and_then(|candidate| candidate.get("sink"))
            .and_then(|sink| sink.get("callee"))
            .and_then(Value::as_str)
            .filter(|callee| !callee.is_empty())
            .unwrap_or("-");
        let config = &env["config"];
        let level = config["severity_overrides"][s(finding, "finding_id")]
            .as_str()
            .or_else(|| config["rules"][rule.descriptor().code]["effective"].as_str());
        push(
            out,
            rule.report_id(),
            match level {
                Some("error") => AnnotationLevel::Error,
                Some("warn") => AnnotationLevel::Warning,
                _ => AnnotationLevel::Notice,
            },
            (s(finding, "path"), Anchor::line_col(finding)),
            format!("Security candidate ({kind})"),
            format!(
                "Local security candidate (severity: {severity}).\n\n- Sink: {callee}\n- Evidence: {}\n\nThis is a candidate. Verify it before you treat it as a vulnerability.",
                s(finding, "evidence"),
            ),
        );
    }
}

/// Audit diff-risk findings. Each finding changes the audit verdict, so its
/// level comes from its `severity`: `error` gives `::error`, any other value
/// gives `::warning`.
fn collect_diff_risk(env: &Value, out: &mut Vec<Annotation>) {
    for finding in arr(env, "findings") {
        let Some(rule) = rules::diff_risk(finding) else {
            continue;
        };
        let level = if s(finding, "severity") == "error" {
            AnnotationLevel::Error
        } else {
            AnnotationLevel::Warning
        };
        push(
            out,
            rule.report_id(),
            level,
            (s(finding, "path"), Anchor::gated_line(finding)),
            format!("fallow/{}", s(finding, "rule")),
            format!("{} ({})", s(finding, "message"), s(finding, "evidence")),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::github::PathRebase;
    use fallow_output::{
        CodeClimateFindingInput, CodeClimateSeverity, MutationCiState, MutationCiView,
        MutationCompletion, MutationCompletionStatus, MutationIncompleteReason,
        MutationNotRunReason, build_codeclimate_finding,
    };

    fn survivor(path: &str, line: u32) -> CodeClimateFinding {
        build_codeclimate_finding(CodeClimateFindingInput {
            check_name: crate::report::mutation_evidence::MUTATION_SURVIVED_RULE,
            description: "Changing >= to > in isAdult made no test fail. Mutant 9f3c2a1b.",
            severity: CodeClimateSeverity::Minor,
            category: "Bug Risk",
            path,
            begin_line: Some(line),
            fingerprint: "fp",
        })
    }

    fn options() -> RenderOptions {
        RenderOptions {
            rebase: PathRebase::Prefix("pkg".to_owned()),
            ..RenderOptions::default()
        }
    }

    fn envelope() -> Value {
        serde_json::json!({
            "kind": "dead-code",
            "unused_files": [{ "path": "src/zz-dead.ts" }]
        })
    }

    #[test]
    fn range_markers_get_their_own_annotations_and_directive() {
        let duplication = serde_json::json!({
            "kind": "duplication",
            "clone_groups": [],
            "range_marker_problems": [
                { "path": "src/a.ts", "line": 4, "problem": "not_own_line" },
                { "path": "src/a.ts", "line": 9, "problem": "unsupported_kind", "token": "unused-export" },
            ]
        });
        let annotations =
            collect_annotations(EnvelopeKind::Duplication, &duplication, PackageManager::Npm);
        let lines: Vec<(&str, Option<u64>, &str)> = annotations
            .iter()
            .map(|a| (a.path.as_str(), a.line, a.title.as_str()))
            .collect();
        assert_eq!(
            lines,
            vec![
                ("src/a.ts", Some(4), "Invalid suppression marker"),
                ("src/a.ts", Some(9), "Invalid suppression marker"),
            ]
        );
        assert!(annotations[0].message.contains("put it on its own line"));
        assert!(annotations[1].message.contains("(`unused-export`)"));

        let stale = serde_json::json!({
            "origin": { "type": "comment", "finding_kind": "code-duplication", "is_file_level": false, "is_range": true }
        });
        assert!(
            stale_suppression_message(&stale)
                .1
                .contains("'fallow-ignore-start'")
        );
    }

    #[test]
    fn survivors_follow_the_analysis_annotations_inside_the_budget_notice() {
        let rendered = render_annotations_with_survivors(
            EnvelopeKind::DeadCode,
            &envelope(),
            &options(),
            &[survivor("src/age.ts", 14)],
        );
        let lines: Vec<&str> = rendered.lines().collect();
        assert_eq!(lines.len(), 3, "{rendered}");
        assert!(
            lines[0].starts_with("::warning file=pkg/src/zz-dead.ts,title=Unused file::"),
            "{rendered}"
        );
        assert_eq!(
            lines[1],
            "::warning file=pkg/src/age.ts,line=14,title=Survived mutant::Changing >= to > in isAdult made no test fail. Mutant 9f3c2a1b."
        );
        assert_eq!(
            lines[2],
            "::notice::Fallow wrote 2 annotations. GitHub shows at most 10 of each level for each step."
        );
    }

    #[test]
    fn no_survivor_keeps_the_plain_render() {
        assert_eq!(
            render_annotations_with_survivors(EnvelopeKind::DeadCode, &envelope(), &options(), &[]),
            render_annotations(EnvelopeKind::DeadCode, &envelope(), &options()),
        );
    }

    #[test]
    fn a_failed_run_gives_one_escaped_error_line() {
        let view = MutationCiView::new(MutationCiState::Failed {
            exit_code: 2,
            code: "FALLOW_X".to_owned(),
            message: "100% broken\n::add-mask::secret".to_owned(),
            help: None,
        });
        let line = mutation_run_notice_line(&view).expect("a failed run has a line");
        assert!(
            line.starts_with(
                "::error title=Mutation testing::Mutation testing failed (exit code 2, FALLOW_X): 100%25 broken%0A::add-mask::secret"
            ),
            "{line}"
        );
        assert_eq!(line.lines().count(), 1, "{line}");
    }

    #[test]
    fn a_partial_run_gives_a_notice_and_a_skipped_run_gives_nothing() {
        let partial = MutationCiView {
            completion: Some(MutationCompletion {
                status: MutationCompletionStatus::Partial,
                reasons: vec![MutationIncompleteReason::TimeBudget],
            }),
            ..MutationCiView::new(MutationCiState::Ran)
        };
        assert_eq!(
            mutation_run_notice_line(&partial).as_deref(),
            Some(
                "::notice title=Mutation testing::Partial run: the run reached its time budget. The annotations cover only the mutants that ran."
            )
        );
        let skipped =
            MutationCiView::new(MutationCiState::NotRun(MutationNotRunReason::EventRefused));
        assert_eq!(mutation_run_notice_line(&skipped), None);
        assert_eq!(
            mutation_run_notice_line(&MutationCiView::new(MutationCiState::Ran)),
            None
        );
    }
    #[test]
    fn crap_annotation_names_a_refactor_only_when_tests_cannot_clear_the_score() {
        let ctx = ComplexityThresholds {
            cyclomatic: "20".to_owned(),
            cognitive: "15".to_owned(),
            crap: "30".to_owned(),
        };
        let finding = |cyclomatic: u16| {
            serde_json::json!({
                "name": "f", "exceeded": "crap", "severity": "high",
                "cyclomatic": cyclomatic, "cognitive": 4, "crap": 72.0, "line_count": 30
            })
        };

        let (_, clearable) = complexity_annotation(&finding(8), &ctx);
        assert!(clearable.contains("Add tests for the function first."));
        assert!(!clearable.contains("easier to read"), "{clearable}");

        let (_, stuck) = complexity_annotation(&finding(30), &ctx);
        assert!(stuck.contains("Add tests for the function first."));
        assert!(stuck.contains("Tests alone cannot"), "{stuck}");
        assert!(stuck.contains("easier to read"), "{stuck}");
        assert!(!stuck.to_lowercase().contains("split"), "{stuck}");
    }
}
