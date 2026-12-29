//! Actions for source files, exports, imports and framework findings.

use super::*;

pub(super) fn unused_file() -> Vec<FindingAction> {
    vec![
        FindingAction::Fix(FixAction {
            kind: FixActionType::DeleteFile,
            auto_fixable: false,
            description: "Delete this file".to_string(),
            note: Some(
                "File deletion may remove runtime functionality not visible to static analysis"
                    .to_string(),
            ),
            available_in_catalogs: None,
            suggested_target: None,
        }),
        FindingAction::SuppressFile(SuppressFileAction {
            kind: SuppressFileKind::SuppressFile,
            auto_fixable: false,
            description: "Suppress with a file-level comment at the top of the file".to_string(),
            comment: "// fallow-ignore-file unused-file".to_string(),
        }),
    ]
}

pub(super) fn private_type_leak() -> Vec<FindingAction> {
    vec![
        FindingAction::Fix(FixAction {
            kind: FixActionType::ExportType,
            auto_fixable: false,
            description: "Export the referenced private type by name".to_string(),
            note: Some("Keep the type exported while it is part of a public signature".to_string()),
            available_in_catalogs: None,
            suggested_target: None,
        }),
        suppress_line("// fallow-ignore-next-line private-type-leak"),
    ]
}

pub(super) fn deprecated_export_in_use(export: &DeprecatedExportInUse) -> Vec<FindingAction> {
    let trace_hint = format!(
        "For the full consumer list, run `fallow dead-code --trace <path>:{}` with the `path` of this finding.",
        export.export_name
    );
    let note = if export.public_api {
        format!(
            "This export is public API. External consumers are not visible, so do not remove it on this evidence alone. {trace_hint}"
        )
    } else {
        format!(
            "Move each consumer to the replacement that the deprecation message names, then remove the export. {trace_hint}"
        )
    };
    vec![
        FindingAction::Fix(FixAction {
            kind: FixActionType::MigrateDeprecatedExport,
            auto_fixable: false,
            description: "Move the consumers off the deprecated export".to_string(),
            note: Some(note),
            available_in_catalogs: None,
            suggested_target: None,
        }),
        suppress_line("// fallow-ignore-next-line deprecated-export-in-use"),
    ]
}

pub(super) fn unresolved_import(import: &UnresolvedImport) -> Vec<FindingAction> {
    vec![
        FindingAction::Fix(FixAction {
            kind: FixActionType::ResolveImport,
            auto_fixable: false,
            description: "Fix the import specifier or install the missing module".to_string(),
            note: Some(
                "Verify the module path and check tsconfig paths configuration".to_string(),
            ),
            available_in_catalogs: None,
            suggested_target: None,
        }),
        FindingAction::AddToConfig(AddToConfigAction {
            kind: AddToConfigKind::AddToConfig,
            auto_fixable: false,
            description: format!(
                "Add \"{}\" to ignoreUnresolvedImports in fallow config",
                import.specifier
            ),
            config_key: "ignoreUnresolvedImports".to_string(),
            value: AddToConfigValue::Scalar(import.specifier.clone()),
            value_schema: Some(
                "https://raw.githubusercontent.com/fallow-rs/fallow/main/schema.json#/properties/ignoreUnresolvedImports/items"
                    .to_string(),
            ),
        }),
        suppress_line("// fallow-ignore-next-line unresolved-import"),
    ]
}

pub(super) fn circular_dependency() -> Vec<FindingAction> {
    vec![
        FindingAction::Fix(FixAction {
            kind: FixActionType::RefactorCycle,
            auto_fixable: false,
            description: "Extract shared logic into a separate module to break the cycle"
                .to_string(),
            note: Some(
                "Circular imports can cause initialization issues and make code harder to reason about"
                    .to_string(),
            ),
            available_in_catalogs: None,
            suggested_target: None,
        }),
        suppress_line("// fallow-ignore-next-line circular-dependency"),
    ]
}

pub(super) fn package_cycle() -> Vec<FindingAction> {
    vec![
        FindingAction::Fix(FixAction {
            kind: FixActionType::RefactorCycle,
            auto_fixable: false,
            description: "Remove the imports on one hop of the cycle, for example by \
                          moving the shared code to a package that both packages import"
                .to_string(),
            note: Some(
                "Packages that import each other cannot be built in dependency order".to_string(),
            ),
            available_in_catalogs: None,
            suggested_target: None,
        }),
        FindingAction::SuppressLine(SuppressLineAction {
            kind: SuppressLineKind::SuppressLine,
            auto_fixable: false,
            description: "Suppress with an inline comment above the import. The cycle \
                          is gone when every import on one hop is suppressed"
                .to_string(),
            comment: "// fallow-ignore-next-line package-cycle".to_string(),
            scope: None,
        }),
    ]
}

pub(super) fn boundary_violation(violation: &BoundaryViolation) -> Vec<FindingAction> {
    let (description, note) = violation.refactor_action_text();
    vec![
        FindingAction::Fix(FixAction {
            kind: FixActionType::RefactorBoundary,
            auto_fixable: false,
            description: description.to_string(),
            note: Some(note.to_string()),
            available_in_catalogs: None,
            suggested_target: None,
        }),
        suppress_line("// fallow-ignore-next-line boundary-violation"),
    ]
}

pub(super) fn boundary_coverage_violation(
    violation: &BoundaryCoverageViolation,
) -> Vec<FindingAction> {
    let path = violation.path.to_string_lossy().replace('\\', "/");
    vec![
        FindingAction::Fix(FixAction {
            kind: FixActionType::RefactorBoundary,
            auto_fixable: false,
            description: "Add this file to a boundary zone pattern or move it under an existing zone"
                .to_string(),
            note: Some(
                "Boundary coverage is enabled, so every analyzed source file must match a zone unless allow-listed"
                    .to_string(),
            ),
            available_in_catalogs: None,
            suggested_target: None,
        }),
        FindingAction::AddToConfig(AddToConfigAction {
            kind: AddToConfigKind::AddToConfig,
            auto_fixable: false,
            description: format!(
                "Add \"{path}\" to boundaries.coverage.allowUnmatched in fallow config"
            ),
            config_key: "boundaries.coverage.allowUnmatched".to_string(),
            value: AddToConfigValue::Scalar(path),
            value_schema: Some(
                "https://raw.githubusercontent.com/fallow-rs/fallow/main/schema.json#/properties/boundaries/properties/coverage/properties/allowUnmatched/items"
                    .to_string(),
            ),
        }),
        FindingAction::SuppressFile(SuppressFileAction {
            kind: SuppressFileKind::SuppressFile,
            auto_fixable: false,
            description: "Suppress with a file-level comment at the top of the file"
                .to_string(),
            comment: "// fallow-ignore-file boundary-coverage".to_string(),
        }),
    ]
}

pub(super) fn boundary_call_violation(violation: &BoundaryCallViolation) -> Vec<FindingAction> {
    vec![
        FindingAction::Fix(FixAction {
            kind: FixActionType::RefactorBoundary,
            auto_fixable: false,
            description: format!(
                "Move the `{}` call out of zone '{}' or behind an allowed abstraction",
                violation.callee, violation.zone,
            ),
            note: Some(format!(
                "`boundaries.calls.forbidden` bans callees matching `{}` from zone '{}'. The check is syntactic: it applies only to files classified into a zone and does not follow aliased or re-bound callees",
                violation.pattern, violation.zone,
            )),
            available_in_catalogs: None,
            suggested_target: None,
        }),
        suppress_line("// fallow-ignore-next-line boundary-call-violation"),
        FindingAction::SuppressFile(SuppressFileAction {
            kind: SuppressFileKind::SuppressFile,
            auto_fixable: false,
            description: "Suppress with a file-level comment at the top of the file".to_string(),
            comment: "// fallow-ignore-file boundary-call-violation".to_string(),
        }),
    ]
}

pub(super) fn unused_export(export: &UnusedExport) -> Vec<FindingAction> {
    let note = if export.is_re_export {
        Some(
            "This finding originates from a re-export; verify it is not part of your public API before removing"
                .to_string(),
        )
    } else {
        None
    };
    vec![
        FindingAction::Fix(FixAction {
            kind: FixActionType::RemoveExport,
            auto_fixable: true,
            description: "Remove the unused export from the public API".to_string(),
            note,
            available_in_catalogs: None,
            suggested_target: None,
        }),
        suppress_line("// fallow-ignore-next-line unused-export"),
    ]
}

pub(super) fn unused_type(export: &UnusedExport) -> Vec<FindingAction> {
    let note = if export.is_re_export {
        Some(
            "This finding originates from a re-export; verify it is not part of your public API before removing"
                .to_string(),
        )
    } else {
        None
    };
    vec![
        FindingAction::Fix(FixAction {
            kind: FixActionType::RemoveExport,
            auto_fixable: true,
            description: "Remove the `export` (or `export type`) keyword from the type declaration"
                .to_string(),
            note,
            available_in_catalogs: None,
            suggested_target: None,
        }),
        suppress_line("// fallow-ignore-next-line unused-type"),
    ]
}

pub(super) fn invalid_client_export() -> Vec<FindingAction> {
    vec![
        FindingAction::Fix(FixAction {
            kind: FixActionType::MoveToServerModule,
            auto_fixable: false,
            description: "Move the server-only export to a non-client module and import it from there"
                .to_string(),
            note: Some(
                "A \"use client\" file cannot export a Next.js server-only or route-config name; Next.js rejects it at build time"
                    .to_string(),
            ),
            available_in_catalogs: None,
            suggested_target: None,
        }),
        suppress_line("// fallow-ignore-next-line invalid-client-export"),
    ]
}

pub(super) fn mixed_client_server_barrel() -> Vec<FindingAction> {
    vec![
        FindingAction::Fix(FixAction {
            kind: FixActionType::SplitMixedBarrel,
            auto_fixable: false,
            description: "Split the barrel so client and server-only modules are re-exported from separate files"
                .to_string(),
            note: Some(
                "Importing one name from this barrel drags the other's directive across the client/server boundary"
                    .to_string(),
            ),
            available_in_catalogs: None,
            suggested_target: None,
        }),
        suppress_line("// fallow-ignore-next-line mixed-client-server-barrel"),
    ]
}

pub(super) fn misplaced_directive() -> Vec<FindingAction> {
    vec![
        FindingAction::Fix(FixAction {
            kind: FixActionType::HoistDirective,
            auto_fixable: false,
            description: "Move the directive to the very top of the file, above all imports and statements"
                .to_string(),
            note: Some(
                "An RSC bundler honors the directive only in the leading prologue; here it precedes other statements and is silently ignored"
                    .to_string(),
            ),
            available_in_catalogs: None,
            suggested_target: None,
        }),
        suppress_line("// fallow-ignore-next-line misplaced-directive"),
    ]
}

pub(super) fn unprovided_inject() -> Vec<FindingAction> {
    vec![
        manual_framework_fix(
            FixActionType::ProvideInject,
            "Provide this injected key, or remove the inject / getContext call",
            "Manual review required: dependency-injection keys can be provided by framework wiring, tests, or package consumers outside this project.",
        ),
        suppress_line("// fallow-ignore-next-line unprovided-inject"),
    ]
}

pub(super) fn write_outside_transaction(write: &WriteOutsideTransaction) -> Vec<FindingAction> {
    let description = write.replacement().map_or_else(
        || "Name the callback parameter and call the write on it.".to_string(),
        |replacement| format!("Call `{replacement}` instead of `{}`.", write.callee),
    );
    vec![
        manual_framework_fix(
            FixActionType::UseTransactionClient,
            &description,
            "Keep the outer client if this write must persist after a rollback, or if the project carries the transaction through AsyncLocalStorage. Then suppress the line.",
        ),
        suppress_line("// fallow-ignore-next-line write-outside-transaction"),
    ]
}

pub(super) fn unused_server_action() -> Vec<FindingAction> {
    vec![
        manual_framework_fix(
            FixActionType::WireServerAction,
            "Wire the server action to a caller or form action, or remove it",
            "Manual review required: server actions may still be POST-able by action id or invoked reflectively outside the static project graph.",
        ),
        suppress_line("// fallow-ignore-next-line unused-server-action"),
    ]
}

pub(super) fn unused_load_data_key() -> Vec<FindingAction> {
    vec![
        manual_framework_fix(
            FixActionType::UseLoadData,
            "Read this load data key from the route UI, or remove it from the load return",
            "Manual review required: load functions can perform real server or database work, so verify side effects before deleting the producer.",
        ),
        suppress_line("// fallow-ignore-next-line unused-load-data-key"),
    ]
}

pub(super) fn unrendered_component() -> Vec<FindingAction> {
    vec![
        manual_framework_fix(
            FixActionType::RenderComponent,
            "Render the reachable component from project code, or remove it",
            "Manual review required: exported library components and dynamic render registries can be intentionally reachable without static template usage.",
        ),
        suppress_line("// fallow-ignore-next-line unrendered-component"),
    ]
}

pub(super) fn unused_component_prop() -> Vec<FindingAction> {
    vec![
        manual_framework_fix(
            FixActionType::UseComponentProp,
            "Use the declared prop in the component, or remove it from the component API",
            "Manual review required: public component APIs can intentionally keep stable props for external consumers.",
        ),
        suppress_line("// fallow-ignore-next-line unused-component-prop"),
    ]
}

pub(super) fn unused_component_emit() -> Vec<FindingAction> {
    vec![
        manual_framework_fix(
            FixActionType::EmitComponentEvent,
            "Emit the declared event from the component, or remove it from the component API",
            "Manual review required: public component APIs can intentionally keep stable events for external listeners.",
        ),
        suppress_line("// fallow-ignore-next-line unused-component-emit"),
    ]
}

pub(super) fn unused_svelte_event() -> Vec<FindingAction> {
    vec![
        manual_framework_fix(
            FixActionType::WireSvelteEvent,
            "Add or forward a listener for this custom event, or remove the dispatch",
            "Manual review required: public Svelte component APIs can intentionally dispatch events for package consumers outside this project.",
        ),
        suppress_line("// fallow-ignore-next-line unused-svelte-event"),
    ]
}

pub(super) fn duplicate_export_alias() -> Vec<FindingAction> {
    vec![
        manual_framework_fix(
            FixActionType::RemoveDuplicate,
            "Keep one export name for the binding and remove the other names",
            "Manual review required: update the importers of a removed name first. Code outside the analyzed project can import any of the names. If the names are an intentional public API, add them to ignoreExports.",
        ),
        suppress_line("// fallow-ignore-next-line duplicate-export-alias"),
    ]
}

pub(super) fn unused_effect_layer() -> Vec<FindingAction> {
    vec![
        manual_framework_fix(
            FixActionType::ComposeEffectLayer,
            "Compose the layer into a layer that reaches a runtime, or remove it with its unused consumers",
            "Manual review required: remove the unused consumer layers first, then this layer. Code outside the analyzed project can still compose it.",
        ),
        suppress_line("// fallow-ignore-next-line unused-effect-layer"),
    ]
}

pub(super) fn unused_tagged_error() -> Vec<FindingAction> {
    vec![
        manual_framework_fix(
            FixActionType::FailTaggedError,
            "Fail with this error where the condition occurs, or remove the class and its catchTag handlers",
            "Manual review required: consumers outside the analyzed project can construct or decode the error.",
        ),
        suppress_line("// fallow-ignore-next-line unused-tagged-error"),
    ]
}

pub(super) fn unproduced_catch_tag() -> Vec<FindingAction> {
    vec![
        manual_framework_fix(
            FixActionType::RemoveCatchTagHandler,
            "Remove the handler for this tag, or fail with the error where the condition occurs",
            "Manual review required: a package or code outside the analyzed project can produce the tag.",
        ),
        suppress_line("// fallow-ignore-next-line unproduced-catch-tag"),
    ]
}

pub(super) fn prop_drilling_chain() -> Vec<FindingAction> {
    vec![FindingAction::SuppressLine(SuppressLineAction {
        kind: SuppressLineKind::SuppressLine,
        auto_fixable: false,
        description: "Suppress with an inline comment above the source prop declaration"
            .to_string(),
        comment: "// fallow-ignore-next-line prop-drilling".to_string(),
        scope: None,
    })]
}

pub(super) fn thin_wrapper() -> Vec<FindingAction> {
    vec![FindingAction::SuppressLine(SuppressLineAction {
        kind: SuppressLineKind::SuppressLine,
        auto_fixable: false,
        description: "Suppress with an inline comment above the component definition".to_string(),
        comment: "// fallow-ignore-next-line thin-wrapper".to_string(),
        scope: None,
    })]
}

pub(super) fn duplicate_prop_shape() -> Vec<FindingAction> {
    vec![
        FindingAction::SuppressLine(SuppressLineAction {
            kind: SuppressLineKind::SuppressLine,
            auto_fixable: false,
            description: "Three or more components share this exact prop shape. Extract one \
                          shared `Props` type (or a base component) that every member reuses, \
                          or keep them separate if a per-variant divergence is planned. \
                          Suppress one member with an inline comment above the component \
                          definition."
                .to_string(),
            comment: "// fallow-ignore-next-line duplicate-prop-shape".to_string(),
            scope: None,
        }),
        FindingAction::SuppressFile(SuppressFileAction {
            kind: SuppressFileKind::SuppressFile,
            auto_fixable: false,
            description: "Escape hatch: a file-level suppress silences this member but it \
                          still appears in its siblings' `sharing_components` (the group is \
                          real regardless of suppression)."
                .to_string(),
            comment: "// fallow-ignore-file duplicate-prop-shape".to_string(),
        }),
    ]
}

pub(super) fn route_collision() -> Vec<FindingAction> {
    vec![
        FindingAction::Fix(FixAction {
            kind: FixActionType::ResolveRouteCollision,
            auto_fixable: false,
            description: "Two or more files resolve to the same URL. Move or merge one so \
                          each URL has a single owner. Route groups `(name)` and parallel \
                          slots `@name` are the only legal same-URL shapes."
                .to_string(),
            note: Some(
                "Next.js fails the build with \"You cannot have two parallel pages that \
                 resolve to the same path\". See the sibling `conflicting_paths` array for \
                 the other files that own this URL."
                    .to_string(),
            ),
            available_in_catalogs: None,
            suggested_target: None,
        }),
        FindingAction::SuppressFile(SuppressFileAction {
            kind: SuppressFileKind::SuppressFile,
            auto_fixable: false,
            description: "Escape hatch only: a file-level suppress silences the finding but \
                          does NOT make `next build` pass. Prefer moving or merging a file."
                .to_string(),
            comment: "// fallow-ignore-file route-collision".to_string(),
        }),
    ]
}

pub(super) fn dynamic_segment_name_conflict() -> Vec<FindingAction> {
    vec![
        FindingAction::Fix(FixAction {
            kind: FixActionType::ResolveDynamicSegmentNameConflict,
            auto_fixable: false,
            description: "Sibling dynamic segments at the same position use different param \
                          names. Rename them to one consistent slug name (e.g. pick `[id]` \
                          or `[slug]` for both)."
                .to_string(),
            note: Some(
                "Next.js throws \"You cannot use different slug names for the same dynamic \
                 path\" at dev / runtime when the position is hit; `next build` does not \
                 catch it. See the sibling `conflicting_segments` array."
                    .to_string(),
            ),
            available_in_catalogs: None,
            suggested_target: None,
        }),
        FindingAction::SuppressFile(SuppressFileAction {
            kind: SuppressFileKind::SuppressFile,
            auto_fixable: false,
            description: "Escape hatch only: a file-level suppress silences the finding but \
                          does NOT stop Next.js from throwing at dev / runtime. Prefer \
                          renaming the segments."
                .to_string(),
            comment: "// fallow-ignore-file dynamic-segment-name-conflict".to_string(),
        }),
    ]
}

pub(super) fn unused_enum_member() -> Vec<FindingAction> {
    vec![
        FindingAction::Fix(FixAction {
            kind: FixActionType::RemoveEnumMember,
            auto_fixable: true,
            description: "Remove this enum member".to_string(),
            note: None,
            available_in_catalogs: None,
            suggested_target: None,
        }),
        suppress_line("// fallow-ignore-next-line unused-enum-member"),
    ]
}

pub(super) fn duplicate_export(export: &DuplicateExport) -> Vec<FindingAction> {
    let mut actions: Vec<FindingAction> = Vec::with_capacity(3);

    if let Some(rules) = build_duplicate_exports_ignore_rules(export) {
        actions.push(FindingAction::AddToConfig(AddToConfigAction {
            kind: AddToConfigKind::AddToConfig,
            auto_fixable: false,
            description: "Add an ignoreExports rule for this export name so these files are excluded from its duplicate-export group (use when this duplication is an intentional namespace-barrel API).".to_string(),
            config_key: "ignoreExports".to_string(),
            value: AddToConfigValue::ExportsRules(rules),
            value_schema: Some(IGNORE_EXPORTS_VALUE_SCHEMA.to_string()),
        }));
    }

    actions.push(FindingAction::Fix(FixAction {
        kind: FixActionType::RemoveDuplicate,
        auto_fixable: false,
        description: "Keep one canonical export location and remove the others".to_string(),
        note: (export.export_name != IGNORE_EXPORTS_WILDCARD)
            .then(|| NAMESPACE_BARREL_HINT.to_string()),
        available_in_catalogs: None,
        suggested_target: None,
    }));

    actions.push(FindingAction::SuppressLine(SuppressLineAction {
        kind: SuppressLineKind::SuppressLine,
        auto_fixable: false,
        description: "Suppress with an inline comment above the line".to_string(),
        comment: "// fallow-ignore-next-line duplicate-export".to_string(),
        scope: Some(SuppressLineScope::PerLocation),
    }));
    actions
}
