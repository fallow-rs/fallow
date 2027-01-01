//! Deterministic sorting of [`AnalysisResults`] finding collections.
//!
//! Each non-empty finding vector is independent, so callers with a thread pool
//! can execute the sort tasks in parallel via [`AnalysisResults::sort_with`]
//! while preserving exact deterministic ordering.

use std::cmp::Ordering;

use super::{AnalysisResults, catalog_sort_key, sort_constant_parameters, sort_rows};
use crate::cmp_paths;

/// A boxed sort unit for one independent finding vector.
pub type SortTask<'a> = Box<dyn FnOnce() + Send + 'a>;

fn push_sort_if_needed<'a, T, F>(tasks: &mut Vec<SortTask<'a>>, rows: &'a mut [T], cmp: F)
where
    T: Send,
    F: FnMut(&T, &T) -> Ordering + Send + 'a,
{
    if rows.len() > 1 {
        tasks.push(Box::new(move || sort_rows(rows, cmp)));
    }
}

fn push_task_if_nonempty<'a, T, F>(tasks: &mut Vec<SortTask<'a>>, rows: &'a mut [T], run: F)
where
    T: Send,
    F: FnOnce(&'a mut [T]) + Send + 'a,
{
    if !rows.is_empty() {
        tasks.push(Box::new(move || run(rows)));
    }
}

impl AnalysisResults {
    /// Sort all result arrays for deterministic output ordering.
    ///
    /// Parallel collection (rayon, `FxHashMap` iteration) does not guarantee
    /// insertion order, so the same project can produce different orderings
    /// across runs. This method canonicalises every result list by sorting on
    /// (path, line, col, name) so that JSON/SARIF/human output is stable.
    pub fn sort(&mut self) {
        self.sort_with(|tasks| {
            for task in tasks {
                task();
            }
        });
    }

    /// Collect independent sort tasks for all non-empty result vectors and run
    /// them through `runner`.
    ///
    /// Callers with a worker pool (such as `rayon`) can execute `tasks` in
    /// parallel without adding a threading dependency to `fallow-types`.
    pub fn sort_with<'a>(&'a mut self, runner: impl FnOnce(Vec<SortTask<'a>>)) {
        let mut tasks = Vec::new();

        push_declaration_tasks(
            &mut tasks,
            &mut self.semantic_framework_contracts,
            &mut self.unused_files,
            &mut self.unused_exports,
            &mut self.unused_types,
            &mut self.private_type_leaks,
            &mut self.deprecated_exports_in_use,
            &mut self.unused_dependencies,
            &mut self.unused_dev_dependencies,
            &mut self.unused_optional_dependencies,
        );
        push_member_tasks(
            &mut tasks,
            &mut self.unused_enum_members,
            &mut self.unused_class_members,
            &mut self.namespace_escapes,
            &mut self.test_only_exports,
            &mut self.test_only_files,
            &mut self.unconsumed_workspace_exports,
            &mut self.unused_package_imports,
            &mut self.missing_package_targets,
            &mut self.low_signal_tests,
            &mut self.unused_protected_class_members,
            &mut self.unused_frozen_object_members,
            &mut self.unused_namespace_members,
            &mut self.unused_store_members,
            &mut self.unresolved_imports,
            &mut self.missing_unique_constraints,
        );
        push_framework_tasks(
            &mut tasks,
            &mut self.invalid_client_exports,
            &mut self.mixed_client_server_barrels,
            &mut self.misplaced_directives,
            &mut self.unprovided_injects,
            &mut self.writes_outside_transaction,
            &mut self.unrendered_components,
            &mut self.route_collisions,
            &mut self.dynamic_segment_name_conflicts,
        );
        push_component_tasks(
            &mut tasks,
            &mut self.constant_parameters,
            &mut self.unused_return_keys,
            &mut self.unused_argument_keys,
            &mut self.absent_component_slots,
            &mut self.absent_component_listeners,
            &mut self.absent_component_props,
            &mut self.unused_component_props,
            &mut self.unused_component_emits,
            &mut self.unused_svelte_events,
            &mut self.unused_effect_layers,
            &mut self.unused_tagged_errors,
            &mut self.unproduced_catch_tags,
            &mut self.unused_component_inputs,
            &mut self.unused_component_outputs,
            &mut self.unused_server_actions,
            &mut self.unused_load_data_keys,
        );
        push_dependency_tasks(
            &mut tasks,
            &mut self.unlisted_dependencies,
            &mut self.unlisted_binaries,
            &mut self.duplicate_exports,
            &mut self.duplicate_export_aliases,
            &mut self.type_only_dependencies,
            &mut self.test_only_dependencies,
            &mut self.dev_dependencies_in_production,
        );
        push_graph_tasks(
            &mut tasks,
            &mut self.circular_dependencies,
            &mut self.re_export_cycles,
            &mut self.package_cycles,
            &mut self.boundary_violations,
            &mut self.boundary_coverage_violations,
            &mut self.boundary_call_violations,
            &mut self.policy_violations,
        );
        push_catalog_tasks(
            &mut tasks,
            &mut self.stale_suppressions,
            &mut self.unused_catalog_entries,
            &mut self.empty_catalog_groups,
            &mut self.unresolved_catalog_references,
            &mut self.unused_dependency_overrides,
        );
        push_metadata_and_usage_tasks(
            &mut tasks,
            &mut self.prop_drilling_chains,
            &mut self.thin_wrappers,
            &mut self.duplicate_prop_shapes,
            &mut self.misconfigured_dependency_overrides,
            &mut self.feature_flags,
            &mut self.security_unresolved_callee_diagnostics,
            &mut self.export_usages,
        );

        runner(tasks);
    }

    /// Sort stale-suppression findings deterministically by path, line, and column.
    pub fn sort_stale_suppressions(&mut self) {
        sort_stale_suppressions_slice(&mut self.stale_suppressions);
    }
}

fn sort_stale_suppressions_slice(rows: &mut [super::StaleSuppression]) {
    sort_rows(rows, |a, b| {
        cmp_paths(&a.path, &b.path)
            .then(a.line.cmp(&b.line))
            .then(a.col.cmp(&b.col))
    });
}

#[expect(
    clippy::too_many_arguments,
    reason = "disjoint mutable field borrows for parallel sort task collection"
)]
fn push_declaration_tasks<'a>(
    tasks: &mut Vec<SortTask<'a>>,
    semantic_framework_contracts: &'a mut [crate::semantic::SemanticFrameworkContract],
    unused_files: &'a mut [super::UnusedFileFinding],
    unused_exports: &'a mut [super::UnusedExportFinding],
    unused_types: &'a mut [super::UnusedTypeFinding],
    private_type_leaks: &'a mut [super::PrivateTypeLeakFinding],
    deprecated_exports_in_use: &'a mut [super::DeprecatedExportInUseFinding],
    unused_dependencies: &'a mut [super::UnusedDependencyFinding],
    unused_dev_dependencies: &'a mut [super::UnusedDevDependencyFinding],
    unused_optional_dependencies: &'a mut [super::UnusedOptionalDependencyFinding],
) {
    push_task_if_nonempty(tasks, semantic_framework_contracts, |rows| rows.sort());
    push_sort_if_needed(tasks, unused_files, |a, b| {
        cmp_paths(&a.file.path, &b.file.path)
    });
    push_sort_if_needed(tasks, unused_exports, |a, b| {
        cmp_paths(&a.export.path, &b.export.path)
            .then(a.export.line.cmp(&b.export.line))
            .then(a.export.export_name.cmp(&b.export.export_name))
    });
    push_sort_if_needed(tasks, unused_types, |a, b| {
        cmp_paths(&a.export.path, &b.export.path)
            .then(a.export.line.cmp(&b.export.line))
            .then(a.export.export_name.cmp(&b.export.export_name))
    });
    push_sort_if_needed(tasks, private_type_leaks, |a, b| {
        cmp_paths(&a.leak.path, &b.leak.path)
            .then(a.leak.line.cmp(&b.leak.line))
            .then(a.leak.export_name.cmp(&b.leak.export_name))
            .then(a.leak.type_name.cmp(&b.leak.type_name))
    });
    push_sort_if_needed(tasks, deprecated_exports_in_use, |a, b| {
        cmp_paths(&a.export.path, &b.export.path)
            .then(a.export.line.cmp(&b.export.line))
            .then(a.export.export_name.cmp(&b.export.export_name))
    });
    push_sort_if_needed(tasks, unused_dependencies, |a, b| {
        cmp_paths(&a.dep.path, &b.dep.path)
            .then(a.dep.line.cmp(&b.dep.line))
            .then(a.dep.package_name.cmp(&b.dep.package_name))
    });
    push_sort_if_needed(tasks, unused_dev_dependencies, |a, b| {
        cmp_paths(&a.dep.path, &b.dep.path)
            .then(a.dep.line.cmp(&b.dep.line))
            .then(a.dep.package_name.cmp(&b.dep.package_name))
    });
    push_sort_if_needed(tasks, unused_optional_dependencies, |a, b| {
        cmp_paths(&a.dep.path, &b.dep.path)
            .then(a.dep.line.cmp(&b.dep.line))
            .then(a.dep.package_name.cmp(&b.dep.package_name))
    });
}

fn cmp_unused_member(a: &super::UnusedMember, b: &super::UnusedMember) -> std::cmp::Ordering {
    cmp_paths(&a.path, &b.path)
        .then(a.line.cmp(&b.line))
        .then(a.parent_name.cmp(&b.parent_name))
        .then(a.member_name.cmp(&b.member_name))
}

#[expect(
    clippy::too_many_arguments,
    reason = "disjoint mutable field borrows for parallel sort task collection"
)]
fn push_member_tasks<'a>(
    tasks: &mut Vec<SortTask<'a>>,
    unused_enum_members: &'a mut [super::UnusedEnumMemberFinding],
    unused_class_members: &'a mut [super::UnusedClassMemberFinding],
    namespace_escapes: &'a mut [super::NamespaceEscapeFinding],
    test_only_exports: &'a mut [super::TestOnlyExportFinding],
    test_only_files: &'a mut [super::TestOnlyFileFinding],
    unconsumed_workspace_exports: &'a mut [super::UnconsumedWorkspaceExportFinding],
    unused_package_imports: &'a mut [super::UnusedPackageImportFinding],
    missing_package_targets: &'a mut [super::MissingPackageTargetFinding],
    low_signal_tests: &'a mut [super::LowSignalTestFinding],
    unused_protected_class_members: &'a mut [super::UnusedProtectedClassMemberFinding],
    unused_frozen_object_members: &'a mut [super::UnusedFrozenObjectMemberFinding],
    unused_namespace_members: &'a mut [super::UnusedNamespaceMemberFinding],
    unused_store_members: &'a mut [super::UnusedStoreMemberFinding],
    unresolved_imports: &'a mut [super::UnresolvedImportFinding],
    missing_unique_constraints: &'a mut [super::MissingUniqueConstraintFinding],
) {
    push_sort_if_needed(tasks, unused_enum_members, |a, b| {
        cmp_unused_member(&a.member, &b.member)
    });
    push_sort_if_needed(tasks, unused_class_members, |a, b| {
        cmp_unused_member(&a.member, &b.member)
    });
    push_sort_if_needed(tasks, unused_protected_class_members, |a, b| {
        cmp_unused_member(&a.member, &b.member)
    });
    push_sort_if_needed(tasks, unused_frozen_object_members, |a, b| {
        cmp_unused_member(&a.member, &b.member)
    });
    push_sort_if_needed(tasks, unused_namespace_members, |a, b| {
        cmp_unused_member(&a.member, &b.member)
    });
    push_sort_if_needed(tasks, unused_store_members, |a, b| {
        cmp_unused_member(&a.member, &b.member)
    });
    push_missing_unique_constraint_task(tasks, missing_unique_constraints);
    push_sort_if_needed(tasks, namespace_escapes, |a, b| {
        (
            &a.escape.path,
            a.escape.line,
            a.escape.col,
            &a.escape.local_name,
        )
            .cmp(&(
                &b.escape.path,
                b.escape.line,
                b.escape.col,
                &b.escape.local_name,
            ))
    });
    push_sort_if_needed(tasks, test_only_exports, |a, b| {
        (
            &a.export.path,
            a.export.line,
            a.export.col,
            &a.export.export_name,
        )
            .cmp(&(
                &b.export.path,
                b.export.line,
                b.export.col,
                &b.export.export_name,
            ))
    });
    push_sort_if_needed(tasks, test_only_files, |a, b| {
        cmp_paths(&a.file.path, &b.file.path)
    });
    push_sort_if_needed(tasks, unconsumed_workspace_exports, |a, b| {
        cmp_paths(&a.export.path, &b.export.path)
            .then(a.export.line.cmp(&b.export.line))
            .then(a.export.subpath.cmp(&b.export.subpath))
    });
    push_sort_if_needed(tasks, unused_package_imports, |a, b| {
        cmp_paths(&a.import.path, &b.import.path)
            .then(a.import.line.cmp(&b.import.line))
            .then(a.import.specifier.cmp(&b.import.specifier))
    });
    push_sort_if_needed(tasks, missing_package_targets, |a, b| {
        cmp_paths(&a.target.path, &b.target.path)
            .then(a.target.line.cmp(&b.target.line))
            .then(a.target.field.cmp(&b.target.field))
            .then(a.target.specifier.cmp(&b.target.specifier))
            .then(a.target.target.cmp(&b.target.target))
    });
    push_sort_if_needed(tasks, low_signal_tests, |a, b| {
        (
            &a.test.path,
            a.test.line,
            a.test.col,
            a.test.category,
            &a.test.evidence,
        )
            .cmp(&(
                &b.test.path,
                b.test.line,
                b.test.col,
                b.test.category,
                &b.test.evidence,
            ))
    });
    push_sort_if_needed(tasks, unresolved_imports, |a, b| {
        cmp_paths(&a.import.path, &b.import.path)
            .then(a.import.line.cmp(&b.import.line))
            .then(a.import.col.cmp(&b.import.col))
            .then(a.import.specifier.cmp(&b.import.specifier))
    });
}

fn push_missing_unique_constraint_task<'a>(
    tasks: &mut Vec<SortTask<'a>>,
    missing_unique_constraints: &'a mut [super::MissingUniqueConstraintFinding],
) {
    push_sort_if_needed(tasks, missing_unique_constraints, |a, b| {
        (
            &a.create.path,
            a.create.line,
            a.create.col,
            &a.create.fields,
        )
            .cmp(&(
                &b.create.path,
                b.create.line,
                b.create.col,
                &b.create.fields,
            ))
    });
}

#[expect(
    clippy::too_many_arguments,
    reason = "disjoint mutable field borrows for parallel sort task collection"
)]
fn push_framework_tasks<'a>(
    tasks: &mut Vec<SortTask<'a>>,
    invalid_client_exports: &'a mut [super::InvalidClientExportFinding],
    mixed_client_server_barrels: &'a mut [super::MixedClientServerBarrelFinding],
    misplaced_directives: &'a mut [super::MisplacedDirectiveFinding],
    unprovided_injects: &'a mut [super::UnprovidedInjectFinding],
    writes_outside_transaction: &'a mut [super::WriteOutsideTransactionFinding],
    unrendered_components: &'a mut [super::UnrenderedComponentFinding],
    route_collisions: &'a mut [super::RouteCollisionFinding],
    dynamic_segment_name_conflicts: &'a mut [super::DynamicSegmentNameConflictFinding],
) {
    push_sort_if_needed(tasks, invalid_client_exports, |a, b| {
        cmp_paths(&a.export.path, &b.export.path)
            .then(a.export.line.cmp(&b.export.line))
            .then(a.export.export_name.cmp(&b.export.export_name))
    });
    push_sort_if_needed(tasks, mixed_client_server_barrels, |a, b| {
        cmp_paths(&a.barrel.path, &b.barrel.path)
            .then(a.barrel.line.cmp(&b.barrel.line))
            .then(a.barrel.client_origin.cmp(&b.barrel.client_origin))
            .then(a.barrel.server_origin.cmp(&b.barrel.server_origin))
    });
    push_sort_if_needed(tasks, misplaced_directives, |a, b| {
        cmp_paths(&a.directive_site.path, &b.directive_site.path)
            .then(a.directive_site.line.cmp(&b.directive_site.line))
            .then(a.directive_site.col.cmp(&b.directive_site.col))
            .then(a.directive_site.directive.cmp(&b.directive_site.directive))
    });
    push_sort_if_needed(tasks, unprovided_injects, |a, b| {
        cmp_paths(&a.inject.path, &b.inject.path)
            .then(a.inject.line.cmp(&b.inject.line))
            .then(a.inject.col.cmp(&b.inject.col))
            .then(a.inject.key_name.cmp(&b.inject.key_name))
    });
    push_sort_if_needed(tasks, writes_outside_transaction, |a, b| {
        cmp_paths(&a.write.path, &b.write.path)
            .then(a.write.line.cmp(&b.write.line))
            .then(a.write.col.cmp(&b.write.col))
            .then(a.write.callee.cmp(&b.write.callee))
    });
    push_sort_if_needed(tasks, unrendered_components, |a, b| {
        cmp_paths(&a.component.path, &b.component.path)
            .then(a.component.line.cmp(&b.component.line))
            .then(a.component.col.cmp(&b.component.col))
            .then(a.component.component_name.cmp(&b.component.component_name))
    });
    push_sort_if_needed(tasks, route_collisions, |a, b| {
        cmp_paths(&a.collision.path, &b.collision.path).then(a.collision.url.cmp(&b.collision.url))
    });
    push_sort_if_needed(tasks, dynamic_segment_name_conflicts, |a, b| {
        cmp_paths(&a.conflict.path, &b.conflict.path)
            .then(a.conflict.position.cmp(&b.conflict.position))
    });
}

fn push_key_tasks<'a>(
    tasks: &mut Vec<SortTask<'a>>,
    unused_return_keys: &'a mut [super::UnusedReturnKeyFinding],
    unused_argument_keys: &'a mut [super::UnusedArgumentKeyFinding],
) {
    push_sort_if_needed(tasks, unused_return_keys, |a, b| {
        cmp_paths(&a.key.path, &b.key.path)
            .then(a.key.line.cmp(&b.key.line))
            .then(a.key.col.cmp(&b.key.col))
    });

    push_sort_if_needed(tasks, unused_argument_keys, |a, b| {
        cmp_paths(&a.key.path, &b.key.path)
            .then(a.key.line.cmp(&b.key.line))
            .then(a.key.col.cmp(&b.key.col))
            // Keys of a parameter with no type share one position.
            .then(a.key.key_name.cmp(&b.key.key_name))
    });
}

#[expect(
    clippy::too_many_arguments,
    reason = "disjoint mutable field borrows for parallel sort task collection"
)]
fn push_component_tasks<'a>(
    tasks: &mut Vec<SortTask<'a>>,
    constant_parameters: &'a mut [super::ConstantParameterFinding],
    unused_return_keys: &'a mut [super::UnusedReturnKeyFinding],
    unused_argument_keys: &'a mut [super::UnusedArgumentKeyFinding],
    absent_component_slots: &'a mut [super::AbsentComponentSlotFinding],
    absent_component_listeners: &'a mut [super::AbsentComponentListenerFinding],
    absent_component_props: &'a mut [super::AbsentComponentPropFinding],
    unused_component_props: &'a mut [super::UnusedComponentPropFinding],
    unused_component_emits: &'a mut [super::UnusedComponentEmitFinding],
    unused_svelte_events: &'a mut [super::UnusedSvelteEventFinding],
    unused_effect_layers: &'a mut [super::UnusedEffectLayerFinding],
    unused_tagged_errors: &'a mut [super::UnusedTaggedErrorFinding],
    unproduced_catch_tags: &'a mut [super::UnproducedCatchTagFinding],
    unused_component_inputs: &'a mut [super::UnusedComponentInputFinding],
    unused_component_outputs: &'a mut [super::UnusedComponentOutputFinding],
    unused_server_actions: &'a mut [super::UnusedServerActionFinding],
    unused_load_data_keys: &'a mut [super::UnusedLoadDataKeyFinding],
) {
    push_component_io_and_server_tasks(
        tasks,
        unused_component_inputs,
        unused_component_outputs,
        unused_server_actions,
        unused_load_data_keys,
    );
    push_task_if_nonempty(tasks, constant_parameters, sort_constant_parameters);
    push_key_tasks(tasks, unused_return_keys, unused_argument_keys);
    push_sort_if_needed(tasks, absent_component_slots, |a, b| {
        cmp_paths(&a.slot.path, &b.slot.path)
            .then(a.slot.line.cmp(&b.slot.line))
            .then(a.slot.col.cmp(&b.slot.col))
            .then_with(|| a.slot.slot_name.cmp(&b.slot.slot_name))
    });
    push_sort_if_needed(tasks, absent_component_listeners, |a, b| {
        cmp_paths(&a.listener.path, &b.listener.path)
            .then(a.listener.line.cmp(&b.listener.line))
            .then(a.listener.col.cmp(&b.listener.col))
            .then_with(|| a.listener.emit_name.cmp(&b.listener.emit_name))
    });
    push_sort_if_needed(tasks, absent_component_props, |a, b| {
        cmp_paths(&a.prop.path, &b.prop.path)
            .then(a.prop.line.cmp(&b.prop.line))
            .then(a.prop.prop_name.cmp(&b.prop.prop_name))
    });
    push_sort_if_needed(tasks, unused_component_props, |a, b| {
        cmp_paths(&a.prop.path, &b.prop.path)
            .then(a.prop.line.cmp(&b.prop.line))
            .then(a.prop.prop_name.cmp(&b.prop.prop_name))
    });
    push_sort_if_needed(tasks, unused_component_emits, |a, b| {
        cmp_paths(&a.emit.path, &b.emit.path)
            .then(a.emit.line.cmp(&b.emit.line))
            .then(a.emit.emit_name.cmp(&b.emit.emit_name))
    });
    push_sort_if_needed(tasks, unused_svelte_events, |a, b| {
        cmp_paths(&a.event.path, &b.event.path)
            .then(a.event.line.cmp(&b.event.line))
            .then(a.event.event_name.cmp(&b.event.event_name))
    });
    push_sort_if_needed(tasks, unused_effect_layers, |a, b| {
        cmp_paths(&a.layer.path, &b.layer.path)
            .then(a.layer.line.cmp(&b.layer.line))
            .then(a.layer.name.cmp(&b.layer.name))
    });
    push_sort_if_needed(tasks, unused_tagged_errors, |a, b| {
        cmp_paths(&a.error.path, &b.error.path)
            .then(a.error.line.cmp(&b.error.line))
            .then(a.error.name.cmp(&b.error.name))
    });
    push_sort_if_needed(tasks, unproduced_catch_tags, |a, b| {
        cmp_paths(&a.catch_tag.path, &b.catch_tag.path)
            .then(a.catch_tag.line.cmp(&b.catch_tag.line))
            .then(a.catch_tag.col.cmp(&b.catch_tag.col))
            .then(a.catch_tag.tag.cmp(&b.catch_tag.tag))
    });
}

fn push_component_io_and_server_tasks<'a>(
    tasks: &mut Vec<SortTask<'a>>,
    unused_component_inputs: &'a mut [super::UnusedComponentInputFinding],
    unused_component_outputs: &'a mut [super::UnusedComponentOutputFinding],
    unused_server_actions: &'a mut [super::UnusedServerActionFinding],
    unused_load_data_keys: &'a mut [super::UnusedLoadDataKeyFinding],
) {
    push_sort_if_needed(tasks, unused_component_inputs, |a, b| {
        cmp_paths(&a.input.path, &b.input.path)
            .then(a.input.line.cmp(&b.input.line))
            .then(a.input.input_name.cmp(&b.input.input_name))
    });
    push_sort_if_needed(tasks, unused_component_outputs, |a, b| {
        cmp_paths(&a.output.path, &b.output.path)
            .then(a.output.line.cmp(&b.output.line))
            .then(a.output.output_name.cmp(&b.output.output_name))
    });
    push_sort_if_needed(tasks, unused_server_actions, |a, b| {
        cmp_paths(&a.action.path, &b.action.path)
            .then(a.action.line.cmp(&b.action.line))
            .then(a.action.col.cmp(&b.action.col))
            .then(a.action.action_name.cmp(&b.action.action_name))
    });
    push_sort_if_needed(tasks, unused_load_data_keys, |a, b| {
        cmp_paths(&a.key.path, &b.key.path)
            .then(a.key.line.cmp(&b.key.line))
            .then(a.key.col.cmp(&b.key.col))
            .then(a.key.key_name.cmp(&b.key.key_name))
    });
}

#[expect(
    clippy::too_many_arguments,
    reason = "disjoint mutable field borrows for parallel sort task collection"
)]
fn push_dependency_tasks<'a>(
    tasks: &mut Vec<SortTask<'a>>,
    unlisted_dependencies: &'a mut [super::UnlistedDependencyFinding],
    unlisted_binaries: &'a mut [super::UnlistedBinaryFinding],
    duplicate_exports: &'a mut [super::DuplicateExportFinding],
    duplicate_export_aliases: &'a mut [super::DuplicateExportAliasFinding],
    type_only_dependencies: &'a mut [super::TypeOnlyDependencyFinding],
    test_only_dependencies: &'a mut [super::TestOnlyDependencyFinding],
    dev_dependencies_in_production: &'a mut [super::DevDependencyInProductionFinding],
) {
    push_task_if_nonempty(tasks, unlisted_dependencies, |deps| {
        sort_rows(deps, |a, b| a.dep.package_name.cmp(&b.dep.package_name));
        for dep in deps {
            sort_rows(&mut dep.dep.imported_from, |a, b| {
                cmp_paths(&a.path, &b.path).then(a.line.cmp(&b.line))
            });
        }
    });
    push_task_if_nonempty(tasks, unlisted_binaries, |binaries| {
        sort_rows(binaries, |a, b| {
            a.binary.binary_name.cmp(&b.binary.binary_name)
        });
        for binary in binaries {
            sort_rows(&mut binary.binary.used_in, |a, b| {
                cmp_paths(&a.path, &b.path)
                    .then(a.line.cmp(&b.line))
                    .then(a.col.cmp(&b.col))
            });
        }
    });
    push_task_if_nonempty(tasks, duplicate_exports, |dups| {
        sort_rows(dups, |a, b| a.export.export_name.cmp(&b.export.export_name));
        for dup in dups {
            sort_rows(&mut dup.export.locations, |a, b| {
                cmp_paths(&a.path, &b.path).then(a.line.cmp(&b.line))
            });
        }
    });
    push_sort_if_needed(tasks, duplicate_export_aliases, |a, b| {
        cmp_paths(&a.alias.path, &b.alias.path)
            .then(a.alias.line.cmp(&b.alias.line))
            .then(a.alias.col.cmp(&b.alias.col))
            .then_with(|| a.alias.export_names.cmp(&b.alias.export_names))
    });
    push_sort_if_needed(tasks, type_only_dependencies, |a, b| {
        cmp_paths(&a.dep.path, &b.dep.path)
            .then(a.dep.line.cmp(&b.dep.line))
            .then(a.dep.package_name.cmp(&b.dep.package_name))
    });
    push_sort_if_needed(tasks, test_only_dependencies, |a, b| {
        cmp_paths(&a.dep.path, &b.dep.path)
            .then(a.dep.line.cmp(&b.dep.line))
            .then(a.dep.package_name.cmp(&b.dep.package_name))
    });
    push_sort_if_needed(tasks, dev_dependencies_in_production, |a, b| {
        cmp_paths(&a.dep.path, &b.dep.path)
            .then(a.dep.line.cmp(&b.dep.line))
            .then(a.dep.package_name.cmp(&b.dep.package_name))
    });
}

#[expect(
    clippy::too_many_arguments,
    reason = "disjoint mutable field borrows for parallel sort task collection"
)]
fn push_graph_tasks<'a>(
    tasks: &mut Vec<SortTask<'a>>,
    circular_dependencies: &'a mut [super::CircularDependencyFinding],
    re_export_cycles: &'a mut [super::ReExportCycleFinding],
    package_cycles: &'a mut [super::PackageCycleFinding],
    boundary_violations: &'a mut [super::BoundaryViolationFinding],
    boundary_coverage_violations: &'a mut [super::BoundaryCoverageViolationFinding],
    boundary_call_violations: &'a mut [super::BoundaryCallViolationFinding],
    policy_violations: &'a mut [super::PolicyViolationFinding],
) {
    push_sort_if_needed(tasks, circular_dependencies, |a, b| {
        a.cycle
            .files
            .cmp(&b.cycle.files)
            .then(a.cycle.length.cmp(&b.cycle.length))
    });
    push_sort_if_needed(tasks, re_export_cycles, |a, b| {
        a.cycle.files.cmp(&b.cycle.files)
    });
    push_sort_if_needed(tasks, package_cycles, |a, b| {
        a.cycle
            .length
            .cmp(&b.cycle.length)
            .then_with(|| a.cycle.packages.cmp(&b.cycle.packages))
    });
    push_sort_if_needed(tasks, boundary_violations, |a, b| {
        cmp_paths(&a.violation.from_path, &b.violation.from_path)
            .then(a.violation.line.cmp(&b.violation.line))
            .then(a.violation.col.cmp(&b.violation.col))
            .then(cmp_paths(&a.violation.to_path, &b.violation.to_path))
    });
    push_sort_if_needed(tasks, boundary_coverage_violations, |a, b| {
        cmp_paths(&a.violation.path, &b.violation.path)
            .then(a.violation.line.cmp(&b.violation.line))
            .then(a.violation.col.cmp(&b.violation.col))
    });
    push_sort_if_needed(tasks, boundary_call_violations, |a, b| {
        cmp_paths(&a.violation.path, &b.violation.path)
            .then(a.violation.line.cmp(&b.violation.line))
            .then(a.violation.col.cmp(&b.violation.col))
            .then(a.violation.callee.cmp(&b.violation.callee))
    });
    push_sort_if_needed(tasks, policy_violations, |a, b| {
        cmp_paths(&a.violation.path, &b.violation.path)
            .then(a.violation.line.cmp(&b.violation.line))
            .then(a.violation.col.cmp(&b.violation.col))
            .then(a.violation.rule_id.cmp(&b.violation.rule_id))
    });
}

fn push_catalog_tasks<'a>(
    tasks: &mut Vec<SortTask<'a>>,
    stale_suppressions: &'a mut [super::StaleSuppression],
    unused_catalog_entries: &'a mut [super::UnusedCatalogEntryFinding],
    empty_catalog_groups: &'a mut [super::EmptyCatalogGroupFinding],
    unresolved_catalog_references: &'a mut [super::UnresolvedCatalogReferenceFinding],
    unused_dependency_overrides: &'a mut [super::UnusedDependencyOverrideFinding],
) {
    if stale_suppressions.len() > 1 {
        tasks.push(Box::new(move || {
            sort_stale_suppressions_slice(stale_suppressions);
        }));
    }
    push_task_if_nonempty(tasks, unused_catalog_entries, |entries| {
        sort_rows(entries, |a, b| {
            cmp_paths(&a.entry.path, &b.entry.path)
                .then_with(|| {
                    catalog_sort_key(&a.entry.catalog_name)
                        .cmp(&catalog_sort_key(&b.entry.catalog_name))
                })
                .then(a.entry.catalog_name.cmp(&b.entry.catalog_name))
                .then(a.entry.entry_name.cmp(&b.entry.entry_name))
        });
        for finding in entries {
            finding.entry.hardcoded_consumers.sort();
            finding.entry.hardcoded_consumers.dedup();
        }
    });
    push_sort_if_needed(tasks, empty_catalog_groups, |a, b| {
        cmp_paths(&a.group.path, &b.group.path)
            .then_with(|| {
                catalog_sort_key(&a.group.catalog_name)
                    .cmp(&catalog_sort_key(&b.group.catalog_name))
            })
            .then(a.group.catalog_name.cmp(&b.group.catalog_name))
            .then(a.group.line.cmp(&b.group.line))
    });
    push_task_if_nonempty(tasks, unresolved_catalog_references, |refs| {
        sort_rows(refs, |a, b| {
            cmp_paths(&a.reference.path, &b.reference.path)
                .then(a.reference.line.cmp(&b.reference.line))
                .then_with(|| {
                    catalog_sort_key(&a.reference.catalog_name)
                        .cmp(&catalog_sort_key(&b.reference.catalog_name))
                })
                .then(a.reference.catalog_name.cmp(&b.reference.catalog_name))
                .then(a.reference.entry_name.cmp(&b.reference.entry_name))
        });
        for finding in refs {
            finding.reference.available_in_catalogs.sort();
            finding.reference.available_in_catalogs.dedup();
        }
    });
    push_sort_if_needed(tasks, unused_dependency_overrides, |a, b| {
        cmp_paths(&a.entry.path, &b.entry.path)
            .then(a.entry.line.cmp(&b.entry.line))
            .then(a.entry.raw_key.cmp(&b.entry.raw_key))
    });
}

#[expect(
    clippy::too_many_arguments,
    reason = "disjoint mutable field borrows for parallel sort task collection"
)]
fn push_metadata_and_usage_tasks<'a>(
    tasks: &mut Vec<SortTask<'a>>,
    prop_drilling_chains: &'a mut [super::PropDrillingChainFinding],
    thin_wrappers: &'a mut [super::ThinWrapperFinding],
    duplicate_prop_shapes: &'a mut [super::DuplicatePropShapeFinding],
    misconfigured_dependency_overrides: &'a mut [super::MisconfiguredDependencyOverrideFinding],
    feature_flags: &'a mut [super::FeatureFlag],
    security_unresolved_callee_diagnostics: &'a mut [super::SecurityUnresolvedCalleeDiagnostic],
    export_usages: &'a mut [super::ExportUsage],
) {
    push_sort_if_needed(tasks, prop_drilling_chains, |a, b| {
        let a_src = a.chain.hops.first();
        let b_src = b.chain.hops.first();
        let a_file = a_src.map(|h| &h.file);
        let b_file = b_src.map(|h| &h.file);
        a_file
            .cmp(&b_file)
            .then_with(|| a_src.map(|h| h.line).cmp(&b_src.map(|h| h.line)))
            .then(a.chain.prop.cmp(&b.chain.prop))
            .then(a.chain.depth.cmp(&b.chain.depth))
    });
    push_sort_if_needed(tasks, thin_wrappers, |a, b| {
        cmp_paths(&a.wrapper.file, &b.wrapper.file)
            .then(a.wrapper.line.cmp(&b.wrapper.line))
            .then(a.wrapper.component.cmp(&b.wrapper.component))
    });
    push_sort_if_needed(tasks, duplicate_prop_shapes, |a, b| {
        a.shape
            .shape
            .cmp(&b.shape.shape)
            .then(cmp_paths(&a.shape.file, &b.shape.file))
            .then(a.shape.line.cmp(&b.shape.line))
            .then(a.shape.component.cmp(&b.shape.component))
    });
    push_sort_if_needed(tasks, misconfigured_dependency_overrides, |a, b| {
        cmp_paths(&a.entry.path, &b.entry.path)
            .then(a.entry.line.cmp(&b.entry.line))
            .then(a.entry.raw_key.cmp(&b.entry.raw_key))
    });
    push_sort_if_needed(tasks, feature_flags, |a, b| {
        cmp_paths(&a.path, &b.path)
            .then(a.line.cmp(&b.line))
            .then(a.flag_name.cmp(&b.flag_name))
    });
    push_sort_if_needed(tasks, security_unresolved_callee_diagnostics, |a, b| {
        cmp_paths(&a.path, &b.path)
            .then(a.line.cmp(&b.line))
            .then(a.col.cmp(&b.col))
            .then(a.reason.cmp(&b.reason))
            .then(a.expression_kind.cmp(&b.expression_kind))
    });
    push_task_if_nonempty(tasks, export_usages, |usages| {
        for usage in usages.iter_mut() {
            sort_rows(&mut usage.reference_locations, |a, b| {
                cmp_paths(&a.path, &b.path)
                    .then(a.line.cmp(&b.line))
                    .then(a.col.cmp(&b.col))
            });
        }
        sort_rows(usages, |a, b| {
            cmp_paths(&a.path, &b.path)
                .then(a.line.cmp(&b.line))
                .then(a.export_name.cmp(&b.export_name))
        });
    });
}
