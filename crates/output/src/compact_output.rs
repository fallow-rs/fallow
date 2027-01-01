//! Compact text reports with one line per finding.

use std::path::Path;

use fallow_types::duplication::{CloneGroup, DuplicationReport};
use fallow_types::output_dead_code::ReachabilityCaveat;
use fallow_types::results::{AnalysisResults, UnusedExport, UnusedMember};

use crate::{ResultGroup, normalize_uri};

fn relative_path<'a>(path: &'a Path, root: &Path) -> &'a Path {
    path.strip_prefix(root).unwrap_or(path)
}

fn compact_path(path: &Path, root: &Path) -> String {
    normalize_uri(&relative_path(path, root).display().to_string())
}

/// The trailing `,caveat=<tokens>` field a compact record carries when the
/// verdict behind it rests on a file this run never fully analyzed, or an empty
/// string when it does not.
///
/// Compact records are not fixed at four colon-separated fields: duplication
/// already appends `,fingerprint=...,group=...,tokens=...` after its location,
/// so a trailing `,key=value` is the format's existing extension point and a
/// parser that splits on the leading `:` fields is unaffected. Wire tokens are
/// used rather than the prose labels the human report shows, because compact is
/// consumed by scripts: `caveat=incomplete-import-graph` greps exactly.
/// Multiple caveats join with `+`, since `,` already separates fields.
fn compact_caveat_field(caveats: &[ReachabilityCaveat]) -> String {
    if caveats.is_empty() {
        return String::new();
    }
    let tokens: Vec<&str> = caveats
        .iter()
        .map(|caveat| ReachabilityCaveat::token(*caveat))
        .collect();
    format!(",caveat={}", tokens.join("+"))
}

fn compact_circular_dependency_line(
    cycle: &fallow_types::output_dead_code::CircularDependencyFinding,
    root: &Path,
) -> String {
    let mut display_chain: Vec<String> = cycle
        .cycle
        .files
        .iter()
        .map(|path| compact_path(path, root))
        .collect();
    if let Some(first) = display_chain.first() {
        display_chain.push(first.clone());
    }
    let first_file = display_chain.first().map_or("", String::as_str);
    let cross_pkg_tag = if cycle.cycle.is_cross_package {
        " (cross-package)"
    } else {
        ""
    };
    format!(
        "circular-dependency:{}:{}:{}{}",
        first_file,
        cycle.cycle.line,
        display_chain.join(" \u{2192} "),
        cross_pkg_tag
    )
}

fn compact_re_export_cycle_line(
    cycle: &fallow_types::output_dead_code::ReExportCycleFinding,
    root: &Path,
) -> String {
    let chain: Vec<String> = cycle
        .cycle
        .files
        .iter()
        .map(|path| compact_path(path, root))
        .collect();
    let first_file = chain.first().map_or("", String::as_str);
    let kind_tag = match cycle.cycle.kind {
        fallow_types::results::ReExportCycleKind::SelfLoop => " (self-loop)",
        fallow_types::results::ReExportCycleKind::MultiNode => "",
    };
    format!(
        "re-export-cycle:{}:{}:{}{}",
        first_file,
        cycle.cycle.line,
        chain.join(" <-> "),
        kind_tag
    )
}

fn compact_package_cycle_line(
    cycle: &fallow_types::output_dead_code::PackageCycleFinding,
    root: &Path,
) -> String {
    let (anchor, line) = cycle.cycle.edges.first().map_or_else(
        || (String::new(), 0),
        |edge| (compact_path(&edge.path, root), edge.line),
    );
    let chain = cycle.cycle.chain(" \u{2192} ");
    let note = if cycle.cycle.group_truncated {
        format!(
            " ({})",
            fallow_types::results::PackageCycle::GROUP_TRUNCATED_NOTE
        )
    } else {
        String::new()
    };
    format!("package-cycle:{anchor}:{line}:{chain}{note}")
}

fn compact_boundary_violation_line(
    item: &fallow_types::output_dead_code::BoundaryViolationFinding,
    root: &Path,
) -> String {
    format!(
        "boundary-violation:{}:{}:{} -> {} ({} -> {})",
        compact_path(&item.violation.from_path, root),
        item.violation.line,
        compact_path(&item.violation.from_path, root),
        compact_path(&item.violation.to_path, root),
        item.violation.from_zone,
        item.violation.to_zone,
    )
}

fn compact_boundary_coverage_line(
    item: &fallow_types::output_dead_code::BoundaryCoverageViolationFinding,
    root: &Path,
) -> String {
    format!(
        "boundary-coverage:{}:{}:no matching boundary zone",
        compact_path(&item.violation.path, root),
        item.violation.line,
    )
}

fn compact_boundary_call_line(
    item: &fallow_types::output_dead_code::BoundaryCallViolationFinding,
    root: &Path,
) -> String {
    format!(
        "boundary-call:{}:{}:{} forbidden in zone {} (pattern {})",
        compact_path(&item.violation.path, root),
        item.violation.line,
        item.violation.callee,
        item.violation.zone,
        item.violation.pattern,
    )
}

fn compact_stale_suppression_line(
    item: &fallow_types::results::StaleSuppression,
    root: &Path,
) -> String {
    format!(
        "stale-suppression:{}:{}:{}",
        compact_path(&item.path, root),
        item.line,
        item.display_message(),
    )
}

fn compact_catalog_reference_line(
    item: &fallow_types::output_dead_code::UnresolvedCatalogReferenceFinding,
    root: &Path,
) -> String {
    format!(
        "unresolved-catalog-reference:{}:{}:{}:{}",
        compact_path(&item.reference.path, root),
        item.reference.line,
        item.reference.catalog_name,
        item.reference.entry_name,
    )
}

fn compact_unused_override_line(
    item: &fallow_types::output_dead_code::UnusedDependencyOverrideFinding,
    root: &Path,
) -> String {
    format!(
        "unused-dependency-override:{}:{}:{}:{}",
        compact_path(&item.entry.path, root),
        item.entry.line,
        item.entry.source.as_label(),
        item.entry.raw_key,
    )
}

fn compact_misconfigured_override_line(
    item: &fallow_types::output_dead_code::MisconfiguredDependencyOverrideFinding,
    root: &Path,
) -> String {
    format!(
        "misconfigured-dependency-override:{}:{}:{}:{}",
        compact_path(&item.entry.path, root),
        item.entry.line,
        item.entry.source.as_label(),
        item.entry.raw_key,
    )
}

/// Build compact output lines for analysis results.
/// Each finding is represented as a single `prefix:details` line.
pub fn build_compact_lines(results: &AnalysisResults, root: &Path) -> Vec<String> {
    CompactLineBuilder::new(results, root).build()
}

struct CompactLineBuilder<'a> {
    lines: Vec<String>,
    results: &'a AnalysisResults,
    root: &'a Path,
}

impl<'a> CompactLineBuilder<'a> {
    fn new(results: &'a AnalysisResults, root: &'a Path) -> Self {
        Self {
            lines: Vec::new(),
            results,
            root,
        }
    }

    fn build(mut self) -> Vec<String> {
        self.push_core_lines();
        self.push_unused_dependency_lines();
        self.push_member_lines();
        self.push_secondary_dependency_lines();
        self.push_graph_lines();
        self.push_workspace_lines();
        self.lines
    }

    fn rel(&self, path: &Path) -> String {
        compact_path(path, self.root)
    }

    fn unused_export_line(&self, export: &UnusedExport, caveats: &[ReachabilityCaveat]) -> String {
        let tag = if export.is_re_export {
            "unused-re-export"
        } else {
            "unused-export"
        };
        format!(
            "{}:{}:{}:{}{}",
            tag,
            self.rel(&export.path),
            export.line,
            export.export_name,
            compact_caveat_field(caveats)
        )
    }

    fn unused_type_line(&self, export: &UnusedExport, caveats: &[ReachabilityCaveat]) -> String {
        let tag = if export.is_re_export {
            "unused-re-export-type"
        } else {
            "unused-type"
        };
        format!(
            "{}:{}:{}:{}{}",
            tag,
            self.rel(&export.path),
            export.line,
            export.export_name,
            compact_caveat_field(caveats)
        )
    }

    fn compact_member(
        &self,
        member: &UnusedMember,
        kind: &str,
        caveats: &[ReachabilityCaveat],
    ) -> String {
        format!(
            "{}:{}:{}:{}.{}{}",
            kind,
            self.rel(&member.path),
            member.line,
            member.parent_name,
            member.member_name,
            compact_caveat_field(caveats)
        )
    }

    fn push_core_lines(&mut self) {
        for file in &self.results.unused_files {
            self.lines.push(format!(
                "unused-file:{}{}",
                self.rel(&file.file.path),
                compact_caveat_field(&file.reachability_caveats)
            ));
        }
        for export in &self.results.unused_exports {
            self.lines
                .push(self.unused_export_line(&export.export, &export.reachability_caveats));
        }
        for export in &self.results.unused_types {
            self.lines
                .push(self.unused_type_line(&export.export, &export.reachability_caveats));
        }
        for leak in &self.results.private_type_leaks {
            self.lines.push(format!(
                "private-type-leak:{}:{}:{}->{}",
                self.rel(&leak.leak.path),
                leak.leak.line,
                leak.leak.export_name,
                leak.leak.type_name
            ));
        }
        for finding in &self.results.deprecated_exports_in_use {
            self.lines.push(format!(
                "deprecated-export-in-use:{}:{}:{}",
                self.rel(&finding.export.path),
                finding.export.line,
                finding.export.export_name
            ));
        }
    }

    fn push_unused_dependency_lines(&mut self) {
        for dep in &self.results.unused_dependencies {
            self.lines.push(format!(
                "unused-dep:{}:{}:{}{}",
                self.rel(&dep.dep.path),
                dep.dep.line,
                dep.dep.package_name,
                compact_caveat_field(&dep.reachability_caveats)
            ));
        }
        for dep in &self.results.unused_dev_dependencies {
            self.lines.push(format!(
                "unused-devdep:{}:{}:{}{}",
                self.rel(&dep.dep.path),
                dep.dep.line,
                dep.dep.package_name,
                compact_caveat_field(&dep.reachability_caveats)
            ));
        }
        for dep in &self.results.unused_optional_dependencies {
            self.lines.push(format!(
                "unused-optionaldep:{}:{}:{}{}",
                self.rel(&dep.dep.path),
                dep.dep.line,
                dep.dep.package_name,
                compact_caveat_field(&dep.reachability_caveats)
            ));
        }
    }

    fn push_member_lines(&mut self) {
        for member in &self.results.unused_enum_members {
            self.lines.push(self.compact_member(
                &member.member,
                "unused-enum-member",
                &member.reachability_caveats,
            ));
        }
        for member in &self.results.unused_class_members {
            self.lines.push(self.compact_member(
                &member.member,
                "unused-class-member",
                &member.reachability_caveats,
            ));
        }
        for member in &self.results.unused_store_members {
            self.lines.push(self.compact_member(
                &member.member,
                "unused-store-member",
                &member.reachability_caveats,
            ));
        }
        for member in &self.results.unused_namespace_members {
            self.lines.push(self.compact_member(
                &member.member,
                "unused-namespace-member",
                &member.reachability_caveats,
            ));
        }
        for member in &self.results.unused_protected_class_members {
            self.lines.push(self.compact_member(
                &member.member,
                "unused-protected-class-member",
                &member.reachability_caveats,
            ));
        }
        for member in &self.results.unused_frozen_object_members {
            self.lines.push(self.compact_member(
                &member.member,
                "unused-frozen-object-member",
                &member.reachability_caveats,
            ));
        }
        for finding in &self.results.namespace_escapes {
            let escape = &finding.escape;
            self.lines.push(format!(
                "namespace-escape:{}:{}:{}",
                self.rel(&escape.path),
                escape.line,
                escape.local_name
            ));
        }
        for finding in &self.results.test_only_exports {
            let export = &finding.export;
            self.lines.push(format!(
                "test-only-export:{}:{}:{}",
                self.rel(&export.path),
                export.line,
                export.export_name
            ));
        }
        for finding in &self.results.test_only_files {
            let file = &finding.file;
            self.lines
                .push(format!("test-only-file:{}", self.rel(&file.path)));
        }
        self.push_package_map_lines();
        for finding in &self.results.low_signal_tests {
            let test = &finding.test;
            self.lines.push(format!(
                "low-signal-test:{}:{}:{}:{}",
                self.rel(&test.path),
                test.line,
                test.category,
                test.evidence
            ));
        }
        for finding in &self.results.missing_unique_constraints {
            let create = &finding.create;
            self.lines.push(format!(
                "missing-unique-constraint:{}:{}:{}:{}",
                self.rel(&create.path),
                create.line,
                create.model,
                create.fields.join(",")
            ));
        }
        for import in &self.results.unresolved_imports {
            self.lines.push(format!(
                "unresolved-import:{}:{}:{}",
                self.rel(&import.import.path),
                import.import.line,
                import.import.specifier
            ));
        }
    }

    fn push_package_map_lines(&mut self) {
        for finding in &self.results.unconsumed_workspace_exports {
            let export = &finding.export;
            self.lines.push(format!(
                "unconsumed-workspace-export:{}:{}:{}:{}",
                self.rel(&export.path),
                export.line,
                export.package_name,
                export.subpath
            ));
        }
        for finding in &self.results.unused_package_imports {
            let import = &finding.import;
            self.lines.push(format!(
                "unused-package-import:{}:{}:{}:{}",
                self.rel(&import.path),
                import.line,
                import.package_name,
                import.specifier
            ));
        }
        for finding in &self.results.missing_package_targets {
            let target = &finding.target;
            self.lines.push(format!(
                "missing-package-target:{}:{}:{}:{}:{}",
                self.rel(&target.path),
                target.line,
                target.field,
                target.specifier,
                target.target
            ));
        }
    }

    fn push_secondary_dependency_lines(&mut self) {
        for dep in &self.results.unlisted_dependencies {
            for site in &dep.dep.imported_from {
                self.lines.push(format!(
                    "unlisted-dep:{}:{}:{}",
                    self.rel(&site.path),
                    site.line,
                    dep.dep.package_name
                ));
            }
        }
        for binary in &self.results.unlisted_binaries {
            for site in &binary.binary.used_in {
                self.lines.push(format!(
                    "unlisted-binary:{}:{}:{}",
                    self.rel(&site.path),
                    site.line,
                    binary.binary.binary_name
                ));
            }
        }
        for dup in &self.results.duplicate_exports {
            for loc in &dup.export.locations {
                self.lines.push(format!(
                    "duplicate-export:{}:{}:{}",
                    self.rel(&loc.path),
                    loc.line,
                    dup.export.export_name
                ));
            }
        }
        for dep in &self.results.type_only_dependencies {
            self.lines.push(format!(
                "type-only-dep:{}:{}:{}",
                self.rel(&dep.dep.path),
                dep.dep.line,
                dep.dep.package_name
            ));
        }
        for dep in &self.results.test_only_dependencies {
            self.lines.push(format!(
                "test-only-dep:{}:{}:{}",
                self.rel(&dep.dep.path),
                dep.dep.line,
                dep.dep.package_name
            ));
        }
        for dep in &self.results.dev_dependencies_in_production {
            self.lines.push(format!(
                "dev-dep-in-prod:{}:{}:{}",
                self.rel(&dep.dep.path),
                dep.dep.line,
                dep.dep.package_name
            ));
        }
    }

    fn push_graph_lines(&mut self) {
        self.push_structure_lines();
        self.push_framework_lines();
        self.push_component_lines();
        self.push_route_lines();
        self.push_suppression_lines();
    }

    fn push_structure_lines(&mut self) {
        for cycle in &self.results.circular_dependencies {
            self.lines
                .push(compact_circular_dependency_line(cycle, self.root));
        }
        for cycle in &self.results.re_export_cycles {
            self.lines
                .push(compact_re_export_cycle_line(cycle, self.root));
        }
        for cycle in &self.results.package_cycles {
            self.lines
                .push(compact_package_cycle_line(cycle, self.root));
        }
        for violation in &self.results.boundary_violations {
            self.lines
                .push(compact_boundary_violation_line(violation, self.root));
        }
        for violation in &self.results.boundary_coverage_violations {
            self.lines
                .push(compact_boundary_coverage_line(violation, self.root));
        }
        for violation in &self.results.boundary_call_violations {
            self.lines
                .push(compact_boundary_call_line(violation, self.root));
        }
        for violation in &self.results.policy_violations {
            self.lines.push(format!(
                "policy-violation:{}:{}:{} banned by {}/{}",
                self.rel(&violation.violation.path),
                violation.violation.line,
                violation.violation.matched,
                violation.violation.pack,
                violation.violation.rule_id,
            ));
        }
    }

    fn push_framework_lines(&mut self) {
        for finding in &self.results.invalid_client_exports {
            self.lines.push(format!(
                "invalid-client-export:{}:{}:{} (from \"{}\")",
                self.rel(&finding.export.path),
                finding.export.line,
                finding.export.export_name,
                finding.export.directive,
            ));
        }
        for finding in &self.results.mixed_client_server_barrels {
            self.lines.push(format!(
                "mixed-client-server-barrel:{}:{}:{} (server-only \"{}\")",
                self.rel(&finding.barrel.path),
                finding.barrel.line,
                finding.barrel.client_origin,
                finding.barrel.server_origin,
            ));
        }
        for finding in &self.results.misplaced_directives {
            self.lines.push(format!(
                "misplaced-directive:{}:{}:{}",
                self.rel(&finding.directive_site.path),
                finding.directive_site.line,
                finding.directive_site.directive,
            ));
        }
        for finding in &self.results.unprovided_injects {
            self.lines.push(format!(
                "unprovided-inject:{}:{}:{}",
                self.rel(&finding.inject.path),
                finding.inject.line,
                finding.inject.key_name,
            ));
        }
        for finding in &self.results.writes_outside_transaction {
            let write = &finding.write;
            self.lines.push(format!(
                "write-outside-transaction:{}:{}:{}",
                self.rel(&write.path),
                write.line,
                write.callee,
            ));
        }
    }

    fn push_component_lines(&mut self) {
        self.push_component_member_lines();
        self.push_component_framework_lines();
        self.push_component_health_lines();
    }

    /// Push compact lines for component health findings. Advisory findings stay
    /// outside `total_findings`; explicit prop enforcement contributes to it.
    fn push_component_health_lines(&mut self) {
        for finding in &self.results.prop_drilling_chains {
            let chain = &finding.chain;
            let (path, line) = chain
                .hops
                .first()
                .map_or((String::new(), 0), |hop| (self.rel(&hop.file), hop.line));
            let trail = chain
                .hops
                .iter()
                .map(|hop| hop.component.as_str())
                .collect::<Vec<_>>()
                .join(" -> ");
            self.lines.push(format!(
                "prop-drilling:{path}:{line}:{} (through {trail}, depth {})",
                chain.prop, chain.depth,
            ));
        }
        for finding in &self.results.thin_wrappers {
            let wrapper = &finding.wrapper;
            self.lines.push(format!(
                "thin-wrapper:{}:{}:{} (wraps {})",
                self.rel(&wrapper.file),
                wrapper.line,
                wrapper.component,
                wrapper.child_component,
            ));
        }
        for finding in &self.results.duplicate_prop_shapes {
            let shape = &finding.shape;
            self.lines.push(format!(
                "duplicate-prop-shape:{}:{}:{} (shape {{{}}} shared with {} other components)",
                self.rel(&shape.file),
                shape.line,
                shape.component,
                shape.shape.join(", "),
                shape.group_size.saturating_sub(1),
            ));
        }
    }

    /// Push compact lines for unrendered components, props, emits, inputs, and outputs.
    fn push_component_member_lines(&mut self) {
        for finding in &self.results.unrendered_components {
            self.lines.push(format!(
                "unrendered-component:{}:{}:{}",
                self.rel(&finding.component.path),
                finding.component.line,
                finding.component.component_name,
            ));
        }
        for finding in &self.results.unused_return_keys {
            let key = &finding.key;
            self.lines.push(format!(
                "unused-return-key:{}:{}:{}().{}",
                self.rel(&key.path),
                key.line,
                key.function_name,
                key.key_name
            ));
        }
        for finding in &self.results.unused_argument_keys {
            let key = &finding.key;
            self.lines.push(format!(
                "unused-argument-key:{}:{}:{}",
                self.rel(&key.path),
                key.line,
                key.label()
            ));
        }
        for finding in &self.results.absent_component_slots {
            let slot = &finding.slot;
            self.lines.push(format!(
                "absent-component-slot:{}:{}:{}#{} (review candidate)",
                self.rel(&slot.path),
                slot.line,
                slot.component_name,
                slot.slot_name
            ));
        }
        for finding in &self.results.absent_component_listeners {
            let listener = &finding.listener;
            self.lines.push(format!(
                "absent-component-listener:{}:{}:{}.{} (review candidate)",
                self.rel(&listener.path),
                listener.line,
                listener.component_name,
                listener.emit_name
            ));
        }
        for finding in &self.results.constant_parameters {
            self.lines.push(format!(
                "constant-parameter:{}:{}:{}({}) {} (review candidate)",
                self.rel(&finding.parameter.path),
                finding.parameter.line,
                finding.parameter.function_name,
                finding.parameter.parameter_name,
                finding.parameter.reason.as_str(),
            ));
        }
        for finding in &self.results.absent_component_props {
            self.lines.push(format!(
                "absent-component-prop:{}:{}:{}.{} (review candidate)",
                self.rel(&finding.prop.path),
                finding.prop.line,
                finding.prop.component_name,
                finding.prop.prop_name
            ));
        }
        for finding in &self.results.unused_component_props {
            self.lines.push(format!(
                "unused-component-prop:{}:{}:{}",
                self.rel(&finding.prop.path),
                finding.prop.line,
                finding.prop.prop_name,
            ));
        }
        for finding in &self.results.unused_component_emits {
            self.lines.push(format!(
                "unused-component-emit:{}:{}:{}",
                self.rel(&finding.emit.path),
                finding.emit.line,
                finding.emit.emit_name,
            ));
        }
        for finding in &self.results.unused_component_inputs {
            self.lines.push(format!(
                "unused-component-input:{}:{}:{}",
                self.rel(&finding.input.path),
                finding.input.line,
                finding.input.input_name,
            ));
        }
        for finding in &self.results.unused_component_outputs {
            self.lines.push(format!(
                "unused-component-output:{}:{}:{}",
                self.rel(&finding.output.path),
                finding.output.line,
                finding.output.output_name,
            ));
        }
    }

    /// Push compact lines for Svelte events, Effect findings, server actions,
    /// and load-data keys.
    fn push_component_framework_lines(&mut self) {
        for finding in &self.results.unused_svelte_events {
            self.lines.push(format!(
                "unused-svelte-event:{}:{}:{}",
                self.rel(&finding.event.path),
                finding.event.line,
                finding.event.event_name,
            ));
        }
        for finding in &self.results.duplicate_export_aliases {
            self.lines.push(format!(
                "duplicate-export-alias:{}:{}:{}:{}",
                self.rel(&finding.alias.path),
                finding.alias.line,
                finding.alias.local_name,
                finding.alias.export_names.join(","),
            ));
        }
        for finding in &self.results.unused_effect_layers {
            self.lines.push(format!(
                "unused-effect-layer:{}:{}:{}",
                self.rel(&finding.layer.path),
                finding.layer.line,
                finding.layer.name,
            ));
        }
        for finding in &self.results.unused_tagged_errors {
            self.lines.push(format!(
                "unused-tagged-error:{}:{}:{}",
                self.rel(&finding.error.path),
                finding.error.line,
                finding.error.name,
            ));
        }
        for finding in &self.results.unproduced_catch_tags {
            self.lines.push(format!(
                "unproduced-catch-tag:{}:{}:{}",
                self.rel(&finding.catch_tag.path),
                finding.catch_tag.line,
                finding.catch_tag.tag,
            ));
        }
        for finding in &self.results.unused_server_actions {
            self.lines.push(format!(
                "unused-server-action:{}:{}:{}",
                self.rel(&finding.action.path),
                finding.action.line,
                finding.action.action_name,
            ));
        }
        for finding in &self.results.unused_load_data_keys {
            self.lines.push(format!(
                "unused-load-data-key:{}:{}:{}",
                self.rel(&finding.key.path),
                finding.key.line,
                finding.key.key_name,
            ));
        }
    }

    fn push_route_lines(&mut self) {
        for finding in &self.results.route_collisions {
            self.lines.push(format!(
                "route-collision:{}:{} (url {})",
                self.rel(&finding.collision.path),
                finding.collision.line,
                finding.collision.url,
            ));
        }
        for finding in &self.results.dynamic_segment_name_conflicts {
            self.lines.push(format!(
                "dynamic-segment-name-conflict:{}:{} ({} at {})",
                self.rel(&finding.conflict.path),
                finding.conflict.line,
                finding.conflict.conflicting_segments.join(" vs "),
                finding.conflict.position,
            ));
        }
    }

    fn push_suppression_lines(&mut self) {
        for suppression in &self.results.stale_suppressions {
            self.lines
                .push(compact_stale_suppression_line(suppression, self.root));
        }
    }

    fn push_workspace_lines(&mut self) {
        for entry in &self.results.unused_catalog_entries {
            self.lines.push(format!(
                "unused-catalog-entry:{}:{}:{}:{}",
                self.rel(&entry.entry.path),
                entry.entry.line,
                entry.entry.catalog_name,
                entry.entry.entry_name,
            ));
        }
        for group in &self.results.empty_catalog_groups {
            self.lines.push(format!(
                "empty-catalog-group:{}:{}:{}",
                self.rel(&group.group.path),
                group.group.line,
                group.group.catalog_name,
            ));
        }
        for finding in &self.results.unresolved_catalog_references {
            self.lines
                .push(compact_catalog_reference_line(finding, self.root));
        }
        for finding in &self.results.unused_dependency_overrides {
            self.lines
                .push(compact_unused_override_line(finding, self.root));
        }
        for finding in &self.results.misconfigured_dependency_overrides {
            self.lines
                .push(compact_misconfigured_override_line(finding, self.root));
        }
    }
}

/// Build grouped compact output lines, each prefixed with the group key.
///
/// Format: `group-key\tissue-tag:details`
#[must_use]
pub fn build_grouped_compact_lines(groups: &[ResultGroup], root: &Path) -> Vec<String> {
    groups
        .iter()
        .flat_map(|group| {
            build_compact_lines(&group.results, root)
                .into_iter()
                .map(|line| format!("{}\t{line}", group.key))
        })
        .collect()
}

/// Build compact output lines for health results.
#[must_use]
pub fn build_health_compact_lines(report: &crate::HealthReport, root: &Path) -> Vec<String> {
    let mut lines = Vec::new();
    push_health_score_compact(&mut lines, report);
    push_vital_signs_compact(&mut lines, report);
    push_health_findings_compact(&mut lines, &report.findings, root);
    push_styling_findings_compact(&mut lines, &report.styling_findings, root);
    push_threshold_overrides_compact(&mut lines, &report.threshold_overrides, root);
    crate::threshold_override_output::push_inline_threshold_compact(&mut lines, report, |path| {
        compact_path(path, root)
    });
    push_file_scores_compact(&mut lines, &report.file_scores, root);
    push_coverage_gaps_compact(&mut lines, report, root);
    push_runtime_sections_compact(&mut lines, report, root);
    push_hotspots_compact(&mut lines, &report.hotspots, root);
    push_change_coupling_compact(&mut lines, report.change_coupling.as_ref(), root);
    push_shallow_directories_compact(&mut lines, report.shallow_directories.as_ref());
    push_health_trend_compact(&mut lines, report);
    push_refactoring_targets_compact(&mut lines, &report.targets, root);
    lines
}

fn push_styling_findings_compact(
    lines: &mut Vec<String>,
    findings: &[crate::StylingFinding],
    root: &Path,
) {
    for finding in findings {
        let relative = compact_path(Path::new(&finding.path), root);
        let severity = match finding.effective_severity {
            crate::StylingFindingSeverity::Error => "error",
            crate::StylingFindingSeverity::Warn => "warn",
        };
        let value = compact_field_value(&finding.value);
        lines.push(format!(
            "{}:{}:{}:{}:severity={},value={}",
            finding.code, relative, finding.line, finding.sub_kind, severity, value
        ));
    }
}

/// Compact records for the diff-risk findings of `fallow audit`.
///
/// Format: `<rule>:<path>:<line>:<evidence>,severity=<severity>[,kind=<kind>]`.
/// The paths are already root-relative. The line is `0` when the finding is
/// about the whole file.
#[must_use]
pub fn build_diff_risk_compact_lines(report: &crate::DiffRiskReport) -> Vec<String> {
    report
        .findings
        .iter()
        .map(|finding| {
            let kind = finding
                .kind
                .map_or_else(String::new, |kind| format!(",kind={}", kind.code()));
            format!(
                "{}:{}:{}:{},severity={}{kind}",
                finding.rule.code(),
                normalize_uri(&finding.path),
                finding.line.unwrap_or(0),
                compact_field_value(&finding.evidence),
                finding.severity.code(),
            )
        })
        .collect()
}

fn compact_field_value(value: &str) -> String {
    value
        .replace([':', ',', '\n', '\r'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn push_threshold_overrides_compact(
    lines: &mut Vec<String>,
    entries: &[crate::ThresholdOverrideState],
    root: &Path,
) {
    for entry in entries {
        let status = match entry.status {
            crate::ThresholdOverrideStatus::Active => "active",
            crate::ThresholdOverrideStatus::Stale => "stale",
            crate::ThresholdOverrideStatus::Insufficient => "insufficient",
            crate::ThresholdOverrideStatus::NoMatch => "no_match",
        };
        let target = entry.path.as_ref().map_or_else(
            || "no-match".to_string(),
            |path| entry.target_label(&compact_path(path, root)),
        );
        let dimension = threshold_override_dimension_label(entry.dimension);
        let metrics = entry.metrics.map_or(String::new(), |metrics| {
            let crap = metrics
                .crap
                .map_or(String::new(), |value| format!(",crap={value:.1}"));
            let line_count = metrics
                .line_count
                .map_or(String::new(), |value| format!(",lines={value}"));
            format!(
                ",cyclomatic={},cognitive={}{}{}",
                metrics.cyclomatic, metrics.cognitive, line_count, crap
            )
        });
        let outstanding = if entry.outstanding.is_empty() {
            String::new()
        } else {
            format!(
                ",outstanding={}",
                entry
                    .outstanding
                    .iter()
                    .map(|value| threshold_override_dimension_label(*value))
                    .collect::<Vec<_>>()
                    .join("|")
            )
        };
        lines.push(format!(
            "threshold-override:{}:{}:{}:{}{}{}",
            entry.override_index, dimension, status, target, metrics, outstanding
        ));
    }
}

fn threshold_override_dimension_label(
    dimension: crate::ThresholdOverrideDimension,
) -> &'static str {
    match dimension {
        crate::ThresholdOverrideDimension::Complexity => "complexity",
        crate::ThresholdOverrideDimension::Crap => "crap",
    }
}

fn push_health_score_compact(lines: &mut Vec<String>, report: &crate::HealthReport) {
    if let Some(ref hs) = report.health_score {
        lines.push(format!("health-score:{:.1}:{}", hs.score, hs.grade));
    }
}

fn push_vital_signs_compact(lines: &mut Vec<String>, report: &crate::HealthReport) {
    if let Some(ref vs) = report.vital_signs {
        let mut parts = Vec::new();
        if vs.total_loc > 0 {
            parts.push(format!("total_loc={}", vs.total_loc));
        }
        parts.push(format!("avg_cyclomatic={:.1}", vs.avg_cyclomatic));
        parts.push(format!("p90_cyclomatic={}", vs.p90_cyclomatic));
        if let Some(v) = vs.dead_file_pct {
            parts.push(format!("dead_file_pct={v:.1}"));
        }
        if let Some(v) = vs.dead_export_pct {
            parts.push(format!("dead_export_pct={v:.1}"));
        }
        if let Some(v) = vs.maintainability_avg {
            parts.push(format!("maintainability_avg={v:.1}"));
        }
        if let Some(v) = vs.hotspot_count {
            parts.push(format!("hotspot_count={v}"));
        }
        if let Some(v) = vs.circular_dep_count {
            parts.push(format!("circular_dep_count={v}"));
        }
        if let Some(v) = vs.unused_dep_count {
            parts.push(format!("unused_dep_count={v}"));
        }
        lines.push(format!("vital-signs:{}", parts.join(",")));
        push_cyclomatic_population_compact(lines, vs);
    }
}

fn push_cyclomatic_population_compact(lines: &mut Vec<String>, vs: &crate::VitalSigns) {
    let Some(population) = &vs.cyclomatic_population else {
        return;
    };
    for (kind, group) in [
        ("functions", &population.functions),
        ("modules", &population.modules),
        ("templates", &population.templates),
    ] {
        let max = group
            .max
            .map_or_else(|| "null".to_string(), |value| value.to_string());
        lines.push(format!(
            "cyclomatic-population:{kind}:count={},sum={},max={max}",
            group.count, group.sum
        ));
    }
}

/// Serde-name mirror of `ExceededThreshold` for the compact line grammar.
fn exceeded_compact_label(exceeded: crate::ExceededThreshold) -> &'static str {
    match exceeded {
        crate::ExceededThreshold::Cyclomatic => "cyclomatic",
        crate::ExceededThreshold::Cognitive => "cognitive",
        crate::ExceededThreshold::Both => "both",
        crate::ExceededThreshold::Crap => "crap",
        crate::ExceededThreshold::CyclomaticCrap => "cyclomatic_crap",
        crate::ExceededThreshold::CognitiveCrap => "cognitive_crap",
        crate::ExceededThreshold::All => "all",
        crate::ExceededThreshold::FileLines => "file_lines",
    }
}

fn push_health_findings_compact(
    lines: &mut Vec<String>,
    findings: &[crate::HealthFinding],
    root: &Path,
) {
    for finding in findings {
        let relative = compact_path(&finding.path, root);
        let severity = match finding.severity {
            crate::FindingSeverity::Critical => "critical",
            crate::FindingSeverity::High => "high",
            crate::FindingSeverity::Moderate => "moderate",
        };
        let crap_suffix = match finding.crap {
            Some(crap) => {
                let coverage = finding
                    .coverage_pct
                    .map_or_default(|pct| format!(",coverage_pct={pct:.1}"));
                format!(",crap={crap:.1}{coverage}")
            }
            None => String::new(),
        };
        let file_lines_suffix = finding.max_file_lines.map_or_default(|max| {
            format!(",line_count={},max_file_lines={max}", finding.line_count)
        });
        let code = finding.exceeded.rule_code().unwrap_or("complexity");
        lines.push(format!(
            "{code}:{}:{}:{}:cyclomatic={},cognitive={},severity={},exceeded={}{}{}",
            relative,
            finding.line,
            finding.name,
            finding.cyclomatic,
            finding.cognitive,
            severity,
            exceeded_compact_label(finding.exceeded),
            crap_suffix,
            file_lines_suffix,
        ));
    }
}

fn push_file_scores_compact(
    lines: &mut Vec<String>,
    scores: &[crate::FileHealthScore],
    root: &Path,
) {
    for score in scores {
        let relative = compact_path(&score.path, root);
        lines.push(format!(
            "file-score:{}:mi={:.1},fan_in={},fan_out={},dead={:.2},density={:.2},crap_max={:.1},crap_above={}",
            relative,
            score.maintainability_index,
            score.fan_in,
            score.fan_out,
            score.dead_code_ratio,
            score.complexity_density,
            score.crap_max,
            score.crap_above_threshold,
        ));
    }
}

fn push_coverage_gaps_compact(lines: &mut Vec<String>, report: &crate::HealthReport, root: &Path) {
    if let Some(ref gaps) = report.coverage_gaps {
        lines.push(format!(
            "coverage-gap-summary:runtime_files={},covered_files={},file_coverage_pct={:.1},untested_files={},untested_exports={}",
            gaps.summary.runtime_files,
            gaps.summary.covered_files,
            gaps.summary.file_coverage_pct,
            gaps.summary.untested_files,
            gaps.summary.untested_exports,
        ));
        for item in &gaps.files {
            let relative = compact_path(&item.file.path, root);
            lines.push(format!(
                "untested-file:{}:value_exports={}",
                relative, item.file.value_export_count,
            ));
        }
        for item in &gaps.exports {
            let relative = compact_path(&item.export.path, root);
            lines.push(format!(
                "untested-export:{}:{}:{}",
                relative, item.export.line, item.export.export_name,
            ));
        }
    }
}

fn push_runtime_sections_compact(
    lines: &mut Vec<String>,
    report: &crate::HealthReport,
    root: &Path,
) {
    if let Some(ref production) = report.runtime_coverage {
        lines.extend(build_runtime_coverage_compact_lines(production, root));
    }
    if let Some(ref intelligence) = report.coverage_intelligence {
        lines.extend(build_coverage_intelligence_compact_lines(
            intelligence,
            root,
        ));
    }
}

fn compact_ownership_suffix(ownership: Option<&crate::OwnershipMetrics>) -> String {
    ownership.map_or_else(String::new, |o| {
        let mut parts = vec![
            format!("bus={}", o.bus_factor),
            format!("contributors={}", o.contributor_count),
            format!("top={}", o.top_contributor.identifier),
            format!("top_share={:.3}", o.top_contributor.share),
        ];
        if let Some(owner) = &o.declared_owner {
            parts.push(format!("owner={owner}"));
        }
        if let Some(unowned) = o.unowned {
            parts.push(format!("unowned={unowned}"));
        }
        let state = match o.ownership_state {
            crate::OwnershipState::Active => "active",
            crate::OwnershipState::Unowned => "unowned",
            crate::OwnershipState::DeclaredInactive => "declared_inactive",
            crate::OwnershipState::Drifting => "drifting",
        };
        parts.push(format!("ownership_state={state}"));
        if o.drift {
            parts.push("drift=true".to_string());
        }
        format!(",{}", parts.join(","))
    })
}

fn push_hotspots_compact(lines: &mut Vec<String>, hotspots: &[crate::HotspotFinding], root: &Path) {
    for entry in hotspots {
        let relative = compact_path(&entry.path, root);
        let ownership_suffix = compact_ownership_suffix(entry.ownership.as_ref());
        lines.push(format!(
            "hotspot:{}:score={:.1},commits={},churn={},density={:.2},fan_in={},trend={}{}",
            relative,
            entry.score,
            entry.commits,
            entry.lines_added + entry.lines_deleted,
            entry.complexity_density,
            entry.fan_in,
            entry.trend,
            ownership_suffix,
        ));
    }
}

/// One line per hidden change-coupling pair:
/// `change-coupling:<path_a>:<path_b>:degree=..,shared=..,commits_a=..,commits_b=..,strong=..`.
fn push_change_coupling_compact(
    lines: &mut Vec<String>,
    coupling: Option<&crate::ChangeCouplingReport>,
    root: &Path,
) {
    let Some(coupling) = coupling else {
        return;
    };
    for pair in &coupling.pairs {
        lines.push(format!(
            "change-coupling:{}:{}:degree={:.2},shared={},commits_a={},commits_b={},strong={}",
            compact_path(&pair.path_a, root),
            compact_path(&pair.path_b, root),
            pair.degree,
            pair.shared_revisions,
            pair.revisions_a,
            pair.revisions_b,
            pair.strong,
        ));
    }
}

/// One line per shallow directory, on its anchor file:
/// `shallow-directory:<anchor_file>:dir=..,shown=..,hidden=..,files=..`. The
/// paths of the section are already relative to the root.
fn push_shallow_directories_compact(
    lines: &mut Vec<String>,
    section: Option<&crate::ShallowDirectoriesReport>,
) {
    let Some(section) = section else {
        return;
    };
    for dir in &section.directories {
        lines.push(format!(
            "shallow-directory:{}:dir={},shown={},hidden={},files={}",
            dir.anchor_file.display().to_string().replace('\\', "/"),
            dir.path.display().to_string().replace('\\', "/"),
            dir.shown_count,
            dir.hidden_count,
            dir.shown_files,
        ));
    }
}

fn push_health_trend_compact(lines: &mut Vec<String>, report: &crate::HealthReport) {
    if let Some(ref trend) = report.health_trend {
        if let Some(current) = report.health_score.as_ref()
            && trend.compared_to.score.is_some()
            && !trend.metrics.iter().any(|metric| metric.name == "score")
            && crate::health_score_comparison_note(
                trend.compared_to.score_formula_version,
                Some(current.formula_version),
            )
            .is_some()
        {
            let previous_formula = trend
                .compared_to
                .score_formula_version
                .map_or_else(|| "unknown".to_owned(), |version| version.to_string());
            lines.push(format!(
                "trend:score-omitted:previous_formula={previous_formula},current_formula={}",
                current.formula_version,
            ));
        }
        lines.push(format!(
            "trend:overall:direction={}",
            trend.overall_direction.label()
        ));
        for m in &trend.metrics {
            lines.push(format!(
                "trend:{}:previous={:.1},current={:.1},delta={:+.1},direction={}",
                m.name,
                m.previous,
                m.current,
                m.delta,
                m.direction.label(),
            ));
        }
    }
}

fn push_refactoring_targets_compact(
    lines: &mut Vec<String>,
    targets: &[crate::RefactoringTargetFinding],
    root: &Path,
) {
    for target in targets {
        let relative = compact_path(&target.path, root);
        let category = target.category.compact_label();
        let effort = target.effort.label();
        let confidence = target.confidence.label();
        lines.push(format!(
            "refactoring-target:{}:priority={:.1},efficiency={:.1},category={},effort={},confidence={}:{}",
            relative,
            target.priority,
            target.efficiency,
            category,
            effort,
            confidence,
            target.recommendation,
        ));
    }
}

fn build_runtime_coverage_compact_lines(
    production: &crate::RuntimeCoverageReport,
    root: &Path,
) -> Vec<String> {
    let summary = &production.summary;
    let null_or = |count: Option<usize>| count.map_or_else(|| "null".to_owned(), |n| n.to_string());
    let mut lines = vec![format!(
        "runtime-coverage-summary:functions_tracked={},functions_hit={},functions_unhit={},functions_untracked={},coverage_percent={},trace_count={},period_days={},deployments_seen={}",
        null_or(summary.functions_tracked),
        summary.functions_hit,
        null_or(summary.functions_unhit),
        summary.functions_untracked,
        summary
            .coverage_percent
            .map_or_else(|| "null".to_owned(), |percent| format!("{percent:.1}")),
        production.summary.trace_count,
        production.summary.period_days,
        production.summary.deployments_seen,
    )];
    for finding in &production.findings {
        let relative = compact_path(&finding.path, root);
        let invocations = finding
            .invocations
            .map_or_else(|| "null".to_owned(), |hits| hits.to_string());
        lines.push(format!(
            "runtime-coverage:{}:{}:{}:id={},verdict={},invocations={},confidence={}",
            relative,
            finding.line,
            finding.function,
            finding.id,
            finding.verdict,
            invocations,
            finding.confidence,
        ));
    }
    for entry in &production.hot_paths {
        let relative = compact_path(&entry.path, root);
        lines.push(format!(
            "production-hot-path:{}:{}:{}:id={},invocations={},percentile={}",
            relative, entry.line, entry.function, entry.id, entry.invocations, entry.percentile,
        ));
    }
    lines
}

fn build_coverage_intelligence_compact_lines(
    intelligence: &crate::CoverageIntelligenceReport,
    root: &Path,
) -> Vec<String> {
    let mut lines = vec![format!(
        "coverage-intelligence-summary:verdict={},findings={},risky_changes={},high_confidence_deletes={},review_required={},refactor_carefully={},skipped_ambiguous_matches={}",
        intelligence.verdict,
        intelligence.summary.findings,
        intelligence.summary.risky_changes,
        intelligence.summary.high_confidence_deletes,
        intelligence.summary.review_required,
        intelligence.summary.refactor_carefully,
        intelligence.summary.skipped_ambiguous_matches,
    )];
    for finding in &intelligence.findings {
        let relative = compact_path(&finding.path, root);
        let identity = finding.identity.as_deref().unwrap_or("-");
        let signals = finding
            .signals
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("+");
        lines.push(format!(
            "coverage-intelligence:{}:{}:{}:id={},verdict={},recommendation={},confidence={},signals={}",
            relative,
            finding.line,
            identity,
            finding.id,
            finding.verdict,
            finding.recommendation,
            finding.confidence,
            signals,
        ));
    }
    lines
}

/// Build compact output lines for duplication results.
#[must_use]
pub fn build_duplication_compact_lines(
    report: &DuplicationReport,
    root: &Path,
    fingerprint_for: impl Fn(&CloneGroup) -> String,
) -> Vec<String> {
    let mut lines = Vec::new();
    for (index, group) in report.clone_groups.iter().enumerate() {
        let fingerprint = fingerprint_for(group);
        let location = match group.location {
            fallow_types::duplication::CloneLocation::Source => String::new(),
            location => format!(",location={}", location.as_str()),
        };
        for instance in &group.instances {
            lines.push(format!(
                "code-duplication:{}:{}-{}:fingerprint={},group={},tokens={},lines={},instances={}{location}{}",
                compact_path(&instance.file, root),
                instance.start_line,
                instance.end_line,
                fingerprint,
                index + 1,
                group.token_count,
                group.line_count,
                group.instances.len(),
                if instance.is_symlink {
                    ",symlink=true"
                } else {
                    ""
                },
            ));
        }
    }
    for marker in &report.range_marker_problems {
        lines.push(format!(
            "invalid-suppression-marker:{}:{}:{}",
            compact_path(&marker.path, root),
            marker.problem.line,
            marker.problem.kind.description()
        ));
    }
    lines.extend(
        report
            .stale_suppressions
            .iter()
            .map(|stale| compact_stale_suppression_line(stale, root)),
    );
    lines
}

#[cfg(test)]
#[path = "compact_output_tests.rs"]
mod tests;
