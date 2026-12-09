//! Conversion between [`ModuleInfo`](crate::ModuleInfo) and [`CachedModule`].
//!
//! Both functions convert between borrowed source structs and owned target structs
//! (`&CachedModule -> ModuleInfo`, `&ModuleInfo -> CachedModule`). All `String` clones
//! are structurally necessary: the cache store retains ownership of `CachedModule`
//! entries (for persistence), and `ModuleInfo` must outlive the cache for the
//! analysis pipeline. Eliminating these clones would require shared ownership
//! (`Arc<str>`) across the entire extraction + analysis pipeline.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use oxc_span::Span;

use crate::ExportName;
use fallow_types::extract::{NamespaceObjectAlias, VisibilityTag};
use fallow_types::suppress::{PolicyRuleSuppression, SuppressionScope, SuppressionTarget};

/// Seconds-since-Unix-epoch from the wall clock, saturating to 0 if the
/// system clock is set before the epoch. Used as the LRU bookkeeping
/// timestamp on `CachedModule.last_seen_secs`. Wall-clock (not monotonic)
/// is the right source here because the value persists across process
/// invocations.
#[must_use]
pub fn current_unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

use super::types::{
    CachedDynamicImport, CachedDynamicImportPattern, CachedExport, CachedImport,
    CachedInlineThreshold, CachedInlineThresholdProblem, CachedLocalTypeDeclaration, CachedMember,
    CachedModule, CachedNamespaceObjectAlias, CachedPublicSignatureTypeReference,
    CachedRangeMarkerProblem, CachedReExport, CachedRequireCall, CachedSuppression,
    CachedUnknownSuppressionKind, IMPORT_KIND_DEFAULT, IMPORT_KIND_NAMED, IMPORT_KIND_NAMESPACE,
    IMPORT_KIND_SIDE_EFFECT,
};

/// Reconstruct a [`ModuleInfo`](crate::ModuleInfo) from a [`CachedModule`],
/// with its complexity and its call facts.
///
/// An entry that holds no usable call facts gives `function_contracts: None`,
/// the same as a module with no facts. A parse that must have the facts uses
/// [`cached_hit_to_module`], which treats such an entry as a miss.
#[must_use]
pub fn cached_to_module(
    cached: &CachedModule,
    file_id: fallow_types::discover::FileId,
) -> crate::ModuleInfo {
    cached_to_module_opts(cached, file_id, true, true)
}

fn cached_exports_to_module(exports: &[CachedExport]) -> Vec<crate::ExportInfo> {
    exports
        .iter()
        .map(|export| crate::ExportInfo {
            name: if export.is_default {
                ExportName::Default
            } else {
                ExportName::Named(export.name.clone())
            },
            local_name: export.local_name.clone(),
            is_type_only: export.is_type_only,
            is_side_effect_used: export.is_side_effect_used,
            visibility: visibility_from_cached(export.visibility),
            expected_unused_reason: export.expected_unused_reason.clone(),
            deprecated: export.deprecated,
            deprecated_reason: export.deprecated_reason.clone(),
            span: Span::new(export.span_start, export.span_end),
            members: export
                .members
                .iter()
                .map(|member| crate::MemberInfo {
                    name: member.name.clone(),
                    kind: member.kind,
                    span: Span::new(member.span_start, member.span_end),
                    has_decorator: member.has_decorator,
                    decorator_names: member.decorator_names.clone(),
                    is_instance_returning_static: member.is_instance_returning_static,
                    is_self_returning: member.is_self_returning,
                    override_base: member.override_base.clone(),
                    is_protected: member.is_protected,
                    is_static: member.is_static,
                    pairs_with_symbol_dispose: member.pairs_with_symbol_dispose,
                })
                .collect(),
            super_class: export.super_class.clone(),
        })
        .collect()
}

fn cached_to_imported_name(kind: u8, name: &str) -> crate::ImportedName {
    match kind {
        IMPORT_KIND_DEFAULT => crate::ImportedName::Default,
        IMPORT_KIND_NAMESPACE => crate::ImportedName::Namespace,
        IMPORT_KIND_SIDE_EFFECT => crate::ImportedName::SideEffect,
        _ => crate::ImportedName::Named(name.to_owned()),
    }
}

fn imported_name_to_cached(imported_name: &crate::ImportedName) -> (u8, String) {
    match imported_name {
        crate::ImportedName::Named(name) => (IMPORT_KIND_NAMED, name.clone()),
        crate::ImportedName::Default => (IMPORT_KIND_DEFAULT, String::new()),
        crate::ImportedName::Namespace => (IMPORT_KIND_NAMESPACE, String::new()),
        crate::ImportedName::SideEffect => (IMPORT_KIND_SIDE_EFFECT, String::new()),
    }
}

fn cached_imports_to_module(imports: &[CachedImport]) -> Vec<crate::ImportInfo> {
    imports
        .iter()
        .map(|import| crate::ImportInfo {
            source: import.source.clone(),
            imported_name: cached_to_imported_name(import.kind, &import.imported_name),
            local_name: import.local_name.clone(),
            is_type_only: import.is_type_only,
            is_type_only_star: import.is_type_only_star,
            from_style: import.from_style,
            span: Span::new(import.span_start, import.span_end),
            source_span: Span::new(import.source_span_start, import.source_span_end),
            statement_span: Span::new(import.statement_span_start, import.statement_span_end),
        })
        .collect()
}

fn cached_re_exports_to_module(re_exports: &[CachedReExport]) -> Vec<crate::ReExportInfo> {
    re_exports
        .iter()
        .map(|re_export| crate::ReExportInfo {
            source: re_export.source.clone(),
            imported_name: re_export.imported_name.clone(),
            exported_name: re_export.exported_name.clone(),
            is_type_only: re_export.is_type_only,
            span: Span::new(re_export.span_start, re_export.span_end),
            statement_span: Span::new(re_export.statement_span_start, re_export.statement_span_end),
            source_span: Span::new(re_export.source_span_start, re_export.source_span_end),
            visibility: visibility_from_cached(re_export.visibility),
            expected_unused_reason: re_export.expected_unused_reason.clone(),
        })
        .collect()
}

/// Decode the `u8` that `VisibilityTag as u8` wrote into the cache.
const fn visibility_from_cached(raw: u8) -> VisibilityTag {
    match raw {
        1 => VisibilityTag::Public,
        2 => VisibilityTag::Internal,
        3 => VisibilityTag::Beta,
        4 => VisibilityTag::Alpha,
        5 => VisibilityTag::ExpectedUnused,
        _ => VisibilityTag::None,
    }
}

fn cached_dynamic_imports_to_module(
    dynamic_imports: &[CachedDynamicImport],
) -> Vec<crate::DynamicImportInfo> {
    dynamic_imports
        .iter()
        .map(|dynamic_import| crate::DynamicImportInfo {
            source: dynamic_import.source.clone(),
            span: Span::new(dynamic_import.span_start, dynamic_import.span_end),
            destructured_names: dynamic_import.destructured_names.clone(),
            destructured_locals: dynamic_import.destructured_locals.clone(),
            local_name: dynamic_import.local_name.clone(),
            is_speculative: dynamic_import.is_speculative,
            value_escapes: dynamic_import.value_escapes,
        })
        .collect()
}

fn cached_require_calls_to_module(
    require_calls: &[CachedRequireCall],
) -> Vec<crate::RequireCallInfo> {
    require_calls
        .iter()
        .map(|require_call| crate::RequireCallInfo {
            source: require_call.source.clone(),
            span: Span::new(require_call.span_start, require_call.span_end),
            source_span: Span::new(require_call.source_span_start, require_call.source_span_end),
            destructured_names: require_call.destructured_names.clone(),
            destructured_locals: require_call.destructured_locals.clone(),
            local_name: require_call.local_name.clone(),
            is_type_only: require_call.is_type_only,
        })
        .collect()
}

fn cached_dynamic_patterns_to_module(
    dynamic_import_patterns: &[CachedDynamicImportPattern],
) -> Vec<crate::DynamicImportPattern> {
    dynamic_import_patterns
        .iter()
        .map(|pattern| crate::DynamicImportPattern {
            prefix: pattern.prefix.clone(),
            suffix: pattern.suffix.clone(),
            excludes: pattern.excludes.clone(),
            span: Span::new(pattern.span_start, pattern.span_end),
            mechanism: pattern.mechanism,
            imported_name: cached_to_imported_name(pattern.import_kind, &pattern.imported_name),
        })
        .collect()
}

fn cached_suppressions_to_module(
    suppressions: &[CachedSuppression],
) -> Vec<crate::suppress::Suppression> {
    suppressions
        .iter()
        .map(|suppression| {
            let target = if suppression.kind == 0 {
                None
            } else if suppression.kind
                == crate::suppress::IssueKind::PolicyViolation.to_discriminant()
                && !suppression.policy_pack.is_empty()
                && !suppression.policy_rule_id.is_empty()
            {
                Some(SuppressionTarget::PolicyRule(PolicyRuleSuppression::new(
                    suppression.policy_pack.clone(),
                    suppression.policy_rule_id.clone(),
                )))
            } else {
                crate::suppress::IssueKind::from_discriminant(suppression.kind)
                    .map(SuppressionTarget::Issue)
            };
            crate::suppress::Suppression {
                line: suppression.line,
                comment_line: suppression.comment_line,
                target,
                reason: suppression.reason.clone(),
                scope: cached_scope(suppression.line, suppression.range_end_line),
            }
        })
        .collect()
}

/// The scope of a cached suppression. A range stores its end line; any other
/// suppression stores 0 there.
const fn cached_scope(line: u32, range_end_line: u32) -> SuppressionScope {
    if range_end_line == 0 {
        SuppressionScope::for_line(line)
    } else {
        SuppressionScope::Range {
            end_line: range_end_line,
        }
    }
}

fn cached_range_problems_to_module(
    problems: &[CachedRangeMarkerProblem],
) -> Vec<fallow_types::suppress::RangeMarkerProblem> {
    problems
        .iter()
        .filter_map(|problem| {
            Some(fallow_types::suppress::RangeMarkerProblem {
                line: problem.line,
                kind: fallow_types::suppress::RangeMarkerProblemKind::from_code(problem.kind)?,
                token: problem.token.clone(),
            })
        })
        .collect()
}

fn module_range_problems_to_cached(
    problems: &[fallow_types::suppress::RangeMarkerProblem],
) -> Vec<CachedRangeMarkerProblem> {
    problems
        .iter()
        .map(|problem| CachedRangeMarkerProblem {
            line: problem.line,
            kind: problem.kind.to_code(),
            token: problem.token.clone(),
        })
        .collect()
}

fn cached_inline_thresholds_to_module(
    cached: &CachedModule,
) -> fallow_types::inline_threshold::InlineThresholdOverrides {
    use fallow_types::inline_threshold::{
        InlineThresholdOverride, InlineThresholdProblem, InlineThresholdProblemKind,
    };
    fallow_types::inline_threshold::InlineThresholdOverrides {
        entries: cached
            .inline_thresholds
            .iter()
            .map(|entry| InlineThresholdOverride {
                line: entry.line,
                comment_line: entry.comment_line,
                max_cyclomatic: entry.max_cyclomatic,
                max_cognitive: entry.max_cognitive,
                max_crap: entry.max_crap,
                max_unit_size: entry.max_unit_size,
                reason: entry.reason.clone(),
            })
            .collect(),
        problems: cached
            .inline_threshold_problems
            .iter()
            .filter_map(|problem| {
                Some(InlineThresholdProblem {
                    line: problem.line,
                    kind: InlineThresholdProblemKind::from_code(problem.kind)?,
                    token: problem.token.clone(),
                })
            })
            .collect(),
    }
}

fn cached_unknown_suppressions_to_module(
    unknown_suppression_kinds: &[CachedUnknownSuppressionKind],
) -> Vec<fallow_types::suppress::UnknownSuppressionKind> {
    unknown_suppression_kinds
        .iter()
        .map(|unknown| fallow_types::suppress::UnknownSuppressionKind {
            comment_line: unknown.comment_line,
            is_file_level: unknown.is_file_level,
            token: unknown.token.clone(),
            reason: unknown.reason.clone(),
        })
        .collect()
}

fn cached_local_types_to_module(
    local_type_declarations: &[CachedLocalTypeDeclaration],
) -> Vec<crate::LocalTypeDeclaration> {
    local_type_declarations
        .iter()
        .map(|declaration| crate::LocalTypeDeclaration {
            name: declaration.name.clone(),
            span: Span::new(declaration.span_start, declaration.span_end),
        })
        .collect()
}

fn cached_signature_refs_to_module(
    public_signature_type_references: &[CachedPublicSignatureTypeReference],
) -> Vec<crate::PublicSignatureTypeReference> {
    public_signature_type_references
        .iter()
        .map(|reference| crate::PublicSignatureTypeReference {
            export_name: reference.export_name.clone(),
            type_name: reference.type_name.clone(),
            span: Span::new(reference.span_start, reference.span_end),
            from_satisfies: reference.from_satisfies,
        })
        .collect()
}

fn cached_namespace_aliases_to_module(
    namespace_object_aliases: &[CachedNamespaceObjectAlias],
) -> Vec<NamespaceObjectAlias> {
    namespace_object_aliases
        .iter()
        .map(|alias| NamespaceObjectAlias {
            via_export_name: alias.via_export_name.clone(),
            suffix: alias.suffix.clone(),
            namespace_local: alias.namespace_local.clone(),
        })
        .collect()
}

fn module_exports_to_cached(exports: &[crate::ExportInfo]) -> Vec<CachedExport> {
    exports
        .iter()
        .map(|export| CachedExport {
            name: match &export.name {
                ExportName::Named(name) => name.clone(),
                ExportName::Default => String::new(),
            },
            is_default: matches!(export.name, ExportName::Default),
            is_type_only: export.is_type_only,
            is_side_effect_used: export.is_side_effect_used,
            visibility: export.visibility as u8,
            expected_unused_reason: export.expected_unused_reason.clone(),
            deprecated: export.deprecated,
            deprecated_reason: export.deprecated_reason.clone(),
            local_name: export.local_name.clone(),
            span_start: export.span.start,
            span_end: export.span.end,
            members: export
                .members
                .iter()
                .map(|member| CachedMember {
                    name: member.name.clone(),
                    kind: member.kind,
                    span_start: member.span.start,
                    span_end: member.span.end,
                    has_decorator: member.has_decorator,
                    decorator_names: member.decorator_names.clone(),
                    is_instance_returning_static: member.is_instance_returning_static,
                    is_self_returning: member.is_self_returning,
                    override_base: member.override_base.clone(),
                    is_protected: member.is_protected,
                    is_static: member.is_static,
                    pairs_with_symbol_dispose: member.pairs_with_symbol_dispose,
                })
                .collect(),
            super_class: export.super_class.clone(),
        })
        .collect()
}

fn module_imports_to_cached(imports: &[crate::ImportInfo]) -> Vec<CachedImport> {
    imports
        .iter()
        .map(|import| {
            let (kind, imported_name) = imported_name_to_cached(&import.imported_name);
            CachedImport {
                source: import.source.clone(),
                imported_name,
                local_name: import.local_name.clone(),
                is_type_only: import.is_type_only,
                is_type_only_star: import.is_type_only_star,
                from_style: import.from_style,
                kind,
                span_start: import.span.start,
                span_end: import.span.end,
                source_span_start: import.source_span.start,
                source_span_end: import.source_span.end,
                statement_span_start: import.statement_span.start,
                statement_span_end: import.statement_span.end,
            }
        })
        .collect()
}

fn module_re_exports_to_cached(re_exports: &[crate::ReExportInfo]) -> Vec<CachedReExport> {
    re_exports
        .iter()
        .map(|re_export| CachedReExport {
            source: re_export.source.clone(),
            imported_name: re_export.imported_name.clone(),
            exported_name: re_export.exported_name.clone(),
            is_type_only: re_export.is_type_only,
            span_start: re_export.span.start,
            span_end: re_export.span.end,
            statement_span_start: re_export.statement_span.start,
            statement_span_end: re_export.statement_span.end,
            source_span_start: re_export.source_span.start,
            source_span_end: re_export.source_span.end,
            visibility: re_export.visibility as u8,
            expected_unused_reason: re_export.expected_unused_reason.clone(),
        })
        .collect()
}

fn module_dynamic_imports_to_cached(
    dynamic_imports: &[crate::DynamicImportInfo],
) -> Vec<CachedDynamicImport> {
    dynamic_imports
        .iter()
        .map(|dynamic_import| CachedDynamicImport {
            source: dynamic_import.source.clone(),
            span_start: dynamic_import.span.start,
            span_end: dynamic_import.span.end,
            destructured_names: dynamic_import.destructured_names.clone(),
            destructured_locals: dynamic_import.destructured_locals.clone(),
            local_name: dynamic_import.local_name.clone(),
            is_speculative: dynamic_import.is_speculative,
            value_escapes: dynamic_import.value_escapes,
        })
        .collect()
}

fn module_require_calls_to_cached(
    require_calls: &[crate::RequireCallInfo],
) -> Vec<CachedRequireCall> {
    require_calls
        .iter()
        .map(|require_call| CachedRequireCall {
            source: require_call.source.clone(),
            span_start: require_call.span.start,
            span_end: require_call.span.end,
            source_span_start: require_call.source_span.start,
            source_span_end: require_call.source_span.end,
            destructured_names: require_call.destructured_names.clone(),
            destructured_locals: require_call.destructured_locals.clone(),
            local_name: require_call.local_name.clone(),
            is_type_only: require_call.is_type_only,
        })
        .collect()
}

fn module_dynamic_patterns_to_cached(
    dynamic_import_patterns: &[crate::DynamicImportPattern],
) -> Vec<CachedDynamicImportPattern> {
    dynamic_import_patterns
        .iter()
        .map(|pattern| {
            let (import_kind, imported_name) = imported_name_to_cached(&pattern.imported_name);
            CachedDynamicImportPattern {
                prefix: pattern.prefix.clone(),
                suffix: pattern.suffix.clone(),
                excludes: pattern.excludes.clone(),
                span_start: pattern.span.start,
                span_end: pattern.span.end,
                mechanism: pattern.mechanism,
                import_kind,
                imported_name,
            }
        })
        .collect()
}

fn module_suppressions_to_cached(
    suppressions: &[crate::suppress::Suppression],
) -> Vec<CachedSuppression> {
    suppressions
        .iter()
        .map(|suppression| {
            let (kind, policy_pack, policy_rule_id) = match &suppression.target {
                None => (0, String::new(), String::new()),
                Some(SuppressionTarget::Issue(kind)) => {
                    (kind.to_discriminant(), String::new(), String::new())
                }
                Some(SuppressionTarget::PolicyRule(target)) => (
                    crate::suppress::IssueKind::PolicyViolation.to_discriminant(),
                    target.pack.clone(),
                    target.rule_id.clone(),
                ),
            };
            CachedSuppression {
                line: suppression.line,
                comment_line: suppression.comment_line,
                kind,
                policy_pack,
                policy_rule_id,
                reason: suppression.reason.clone(),
                range_end_line: suppression.range_end_line().unwrap_or(0),
            }
        })
        .collect()
}

fn module_unknown_suppressions_to_cached(
    unknown_suppression_kinds: &[fallow_types::suppress::UnknownSuppressionKind],
) -> Vec<CachedUnknownSuppressionKind> {
    unknown_suppression_kinds
        .iter()
        .map(|unknown| CachedUnknownSuppressionKind {
            comment_line: unknown.comment_line,
            is_file_level: unknown.is_file_level,
            token: unknown.token.clone(),
            reason: unknown.reason.clone(),
        })
        .collect()
}

fn module_local_types_to_cached(
    local_type_declarations: &[crate::LocalTypeDeclaration],
) -> Vec<CachedLocalTypeDeclaration> {
    local_type_declarations
        .iter()
        .map(|declaration| CachedLocalTypeDeclaration {
            name: declaration.name.clone(),
            span_start: declaration.span.start,
            span_end: declaration.span.end,
        })
        .collect()
}

fn module_signature_refs_to_cached(
    public_signature_type_references: &[crate::PublicSignatureTypeReference],
) -> Vec<CachedPublicSignatureTypeReference> {
    public_signature_type_references
        .iter()
        .map(|reference| CachedPublicSignatureTypeReference {
            export_name: reference.export_name.clone(),
            type_name: reference.type_name.clone(),
            span_start: reference.span.start,
            span_end: reference.span.end,
            from_satisfies: reference.from_satisfies,
        })
        .collect()
}

fn module_namespace_aliases_to_cached(
    namespace_object_aliases: &[NamespaceObjectAlias],
) -> Vec<CachedNamespaceObjectAlias> {
    namespace_object_aliases
        .iter()
        .map(|alias| CachedNamespaceObjectAlias {
            via_export_name: alias.via_export_name.clone(),
            suffix: alias.suffix.clone(),
            namespace_local: alias.namespace_local.clone(),
        })
        .collect()
}

/// Rehydrate an optional cached slice into the shared `Arc<[T]>` module form.
fn cached_opt_to_arc<T: Clone>(cached: Option<&[T]>) -> Arc<[T]> {
    cached.map(Arc::from).unwrap_or_default()
}

/// Reconstruct a [`ModuleInfo`](crate::ModuleInfo) from a [`CachedModule`], skipping
/// the per-function complexity vec when `need_complexity` is `false`. Avoids the
/// `Vec<FunctionComplexity>` clone on warm runs of commands (e.g. `fallow dead-code`)
/// that don't consume complexity, which adds up across tens of thousands of files.
///
/// The call facts are decoded only when `need_call_facts` is `true`. Otherwise
/// `function_contracts` stays `None`, so a run that reads no call facts does
/// not pay their decode.
#[must_use]
pub fn cached_to_module_opts(
    cached: &CachedModule,
    file_id: fallow_types::discover::FileId,
    need_complexity: bool,
    need_call_facts: bool,
) -> crate::ModuleInfo {
    cached_to_module_read(
        cached,
        file_id,
        CachedRead {
            complexity: need_complexity,
            call_facts: need_call_facts,
            security: true,
        },
    )
}

/// The optional facts that a cache read copies into the module.
#[derive(Clone, Copy)]
struct CachedRead {
    complexity: bool,
    call_facts: bool,
    /// Copy the security facts. A run that reads none of them does not pay
    /// their clone, and its modules hold none, as a fresh parse of that run.
    security: bool,
}

#[expect(
    clippy::too_many_lines,
    reason = "flat field projection preserves the complete extraction cache contract"
)]
fn cached_to_module_read(
    cached: &CachedModule,
    file_id: fallow_types::discover::FileId,
    read: CachedRead,
) -> crate::ModuleInfo {
    let CachedRead {
        complexity: need_complexity,
        call_facts: need_call_facts,
        security: need_security,
    } = read;
    let security = need_security.then_some(cached);
    crate::ModuleInfo {
        file_id,
        exports: cached_exports_to_module(&cached.exports).into(),
        imports: cached_imports_to_module(&cached.imports),
        runtime_stylesheet_urls: cached.runtime_stylesheet_urls.clone(),
        re_exports: cached_re_exports_to_module(&cached.re_exports),
        dynamic_imports: cached_dynamic_imports_to_module(&cached.dynamic_imports),
        dynamic_import_patterns: cached_dynamic_patterns_to_module(&cached.dynamic_import_patterns),
        require_calls: cached_require_calls_to_module(&cached.require_calls),
        package_path_references: cached.package_path_references.clone(),
        type_package_references: cached.type_package_references.clone(),
        bin_path_references: cached.bin_path_references.clone(),
        package_resolve_sites: cached.package_resolve_sites.clone(),
        package_resolve_specifiers: cached.package_resolve_specifiers.clone(),
        member_accesses: cached.member_accesses.clone().into(),
        semantic_facts: cached_opt_to_arc(cached.semantic_facts.as_deref()),
        whole_object_uses: Arc::from(&*cached.whole_object_uses),
        has_cjs_exports: cached.has_cjs_exports,
        has_angular_component_template_url: cached.has_angular_component_template_url,
        content_hash: cached.content_hash,
        parse_error_count: cached.parse_error_count,
        parse_panicked: cached.parse_panicked,
        parse_nesting_too_deep: cached.parse_nesting_too_deep,
        suppressions: cached_suppressions_to_module(&cached.suppressions),
        unknown_suppression_kinds: cached_unknown_suppressions_to_module(
            &cached.unknown_suppression_kinds,
        ),
        range_marker_problems: cached_range_problems_to_module(&cached.range_marker_problems),
        inline_threshold_overrides: cached_inline_thresholds_to_module(cached),
        unused_import_bindings: cached.unused_import_bindings.clone(),
        type_referenced_import_bindings: cached.type_referenced_import_bindings.clone(),
        value_referenced_import_bindings: cached.value_referenced_import_bindings.clone(),
        line_offsets: cached.line_offsets.clone(),
        complexity: if need_complexity {
            cached.complexity.clone()
        } else {
            Vec::new()
        },
        flag_uses: cached.flag_uses.clone(),
        flag_registry_facts: cached.flag_registry_facts.clone(),
        class_heritage: cached.class_heritage.clone(),
        exported_factory_returns: cached_opt_to_arc(cached.exported_factory_returns.as_deref()),
        exported_factory_return_object_shapes: cached_opt_to_arc(
            cached.exported_factory_return_object_shapes.as_deref(),
        ),
        type_member_types: cached_opt_to_arc(cached.type_member_types.as_deref()),
        injection_tokens: cached.injection_tokens.clone(),
        local_type_declarations: cached_local_types_to_module(&cached.local_type_declarations),
        public_signature_type_references: cached_signature_refs_to_module(
            &cached.public_signature_type_references,
        ),
        namespace_object_aliases: cached_namespace_aliases_to_module(
            &cached.namespace_object_aliases,
        ),
        iconify_prefixes: cached.iconify_prefixes.clone(),
        iconify_icon_names: cached.iconify_icon_names.clone(),
        auto_import_candidates: cached.auto_import_candidates.clone(),
        directives: cached.directives.clone(),
        client_only_dynamic_import_spans: cached.client_only_dynamic_import_spans.clone(),
        env_reads: cached.env_reads.clone(),
        security_sinks: security
            .map(|c| c.security_sinks.clone())
            .unwrap_or_default(),
        security_sinks_skipped: security.map_or(0, |c| c.security_sinks_skipped),
        security_unresolved_callee_sites: security
            .map(|c| c.security_unresolved_callee_sites.clone())
            .unwrap_or_default(),
        inert_function_exports: security
            .map(|c| c.inert_function_exports.clone())
            .unwrap_or_default(),
        tainted_bindings: security
            .map(|c| c.tainted_bindings.clone())
            .unwrap_or_default(),
        sanitized_sink_args: security
            .map(|c| c.sanitized_sink_args.clone())
            .unwrap_or_default(),
        security_control_sites: security
            .map(|c| c.security_control_sites.clone())
            .unwrap_or_default(),
        callee_uses: cached.callee_uses.clone(),
        command_invocations: cached.command_invocations.clone(),
        imported_call_sites: cached.imported_call_sites.clone().into(),
        import_binding_references: cached.import_binding_references.clone().into(),
        proof_facts: cached.proof_facts.clone(),
        misplaced_directives: cached.misplaced_directives.clone(),
        inline_server_action_exports: cached.inline_server_action_exports.clone(),
        di_key_sites: cached.di_key_sites.clone(),
        has_dynamic_provide: cached.has_dynamic_provide,
        is_server_action_module: cached.is_server_action_module,
        has_global_declarations: cached.has_global_declarations,
        triple_slash_reference_paths: cached.triple_slash_reference_paths.clone(),
        jsx_runtime_from_config: cached.jsx_runtime_from_config,
        // Derived in `release_resolution_payload` from `imports` + `unused_import_bindings`
        // (both cached); never persisted, so the cache-load path leaves it empty.
        referenced_import_bindings: Vec::new(),
        component_props: cached.component_props.clone(),
        component_contracts: cached.component_contracts.clone(),
        effect_facts: cached.effect_facts.clone(),
        function_contracts: match need_call_facts.then(|| cached_call_facts(cached)) {
            Some(CachedCallFacts::Usable(facts)) => facts,
            Some(CachedCallFacts::Unusable) | None => None,
        },
        has_props_attrs_fallthrough: cached.has_props_attrs_fallthrough,
        has_define_expose: cached.has_define_expose,
        has_define_model: cached.has_define_model,
        has_unharvestable_props: cached.has_unharvestable_props,
        component_emits: cached.component_emits.clone(),
        angular_inputs: cached.angular_inputs.clone(),
        angular_outputs: cached.angular_outputs.clone(),
        angular_component_selectors: cached.angular_component_selectors.clone(),
        registered_custom_elements: cached.registered_custom_elements.clone(),
        used_custom_element_tags: cached.used_custom_element_tags.clone(),
        angular_used_selectors: cached.angular_used_selectors.clone(),
        angular_entry_component_refs: cached.angular_entry_component_refs.clone(),
        has_dynamic_component_render: cached.has_dynamic_component_render,
        has_unharvestable_emits: cached.has_unharvestable_emits,
        has_dynamic_emit: cached.has_dynamic_emit,
        has_emit_whole_object_use: cached.has_emit_whole_object_use,
        load_return_keys: cached.load_return_keys.clone(),
        has_unharvestable_load: cached.has_unharvestable_load,
        has_load_data_whole_use: cached.has_load_data_whole_use,
        // Derived in `release_resolution_payload` from `whole_object_uses`.
        has_page_data_store_whole_use: false,
        // Derived in `release_resolution_payload` from `whole_object_uses`.
        has_route_loader_data_whole_use: false,
        component_functions: cached.component_functions.clone(),
        react_props: cached.react_props.clone(),
        hook_uses: cached.hook_uses.clone(),
        render_edges: cached.render_edges.clone(),
        svelte_dispatched_events: cached.svelte_dispatched_events.clone(),
        svelte_listened_events: cached.svelte_listened_events.clone(),
        has_dynamic_dispatch: cached.has_dynamic_dispatch,
    }
}

/// Convert a [`ModuleInfo`](crate::ModuleInfo) to a [`CachedModule`] for storage.
///
/// The [`SourceFingerprint`](fallow_types::source_fingerprint::SourceFingerprint)
/// comes from `std::fs::metadata()` at parse time and enables fast cache
/// validation on subsequent runs.
///
/// `extracted` names the optional facts that the run parsed the module with.
/// The entry records each of them as present. A run that reads no call facts
/// does not pay their encode, and the entry records that the facts are
/// absent.
#[must_use]
pub fn module_to_cached(
    module: &crate::ModuleInfo,
    fingerprint: fallow_types::source_fingerprint::SourceFingerprint,
    extracted: crate::ParseNeeds,
) -> CachedModule {
    let mut cached = module_to_cached_payload(module);
    cached.call_facts = extracted
        .call_facts
        .then(|| encode_call_facts(module.function_contracts.as_deref()));
    cached.mtime_ns = fingerprint.mtime_ns;
    cached.ctime_ns = fingerprint.ctime_ns;
    cached.file_size = fingerprint.file_size;
    cached.complexity_extracted = extracted.complexity;
    cached.flags_extracted = extracted.flags;
    cached.component_contracts_extracted = extracted.component_contracts;
    cached.security_extracted = extracted.security;
    cached
}

#[expect(
    clippy::too_many_lines,
    reason = "flat field projection preserves the complete extraction cache contract"
)]
fn module_to_cached_payload(module: &crate::ModuleInfo) -> CachedModule {
    CachedModule {
        content_hash: module.content_hash,
        mtime_ns: 0,
        ctime_ns: 0,
        file_size: 0,
        last_seen_secs: current_unix_seconds(),
        exports: module_exports_to_cached(&module.exports),
        imports: module_imports_to_cached(&module.imports),
        runtime_stylesheet_urls: module.runtime_stylesheet_urls.clone(),
        re_exports: module_re_exports_to_cached(&module.re_exports),
        dynamic_imports: module_dynamic_imports_to_cached(&module.dynamic_imports),
        require_calls: module_require_calls_to_cached(&module.require_calls),
        package_path_references: module.package_path_references.clone(),
        type_package_references: module.type_package_references.clone(),
        bin_path_references: module.bin_path_references.clone(),
        package_resolve_sites: module.package_resolve_sites.clone(),
        package_resolve_specifiers: module.package_resolve_specifiers.clone(),
        member_accesses: module.member_accesses.to_vec(),
        semantic_facts: cached_semantic_facts(&module.semantic_facts),
        whole_object_uses: Box::from(&*module.whole_object_uses),
        dynamic_import_patterns: module_dynamic_patterns_to_cached(&module.dynamic_import_patterns),
        parse_error_count: module.parse_error_count,
        parse_panicked: module.parse_panicked,
        parse_nesting_too_deep: module.parse_nesting_too_deep,
        has_cjs_exports: module.has_cjs_exports,
        has_angular_component_template_url: module.has_angular_component_template_url,
        unused_import_bindings: module.unused_import_bindings.clone(),
        type_referenced_import_bindings: module.type_referenced_import_bindings.clone(),
        value_referenced_import_bindings: module.value_referenced_import_bindings.clone(),
        suppressions: module_suppressions_to_cached(&module.suppressions),
        unknown_suppression_kinds: module_unknown_suppressions_to_cached(
            &module.unknown_suppression_kinds,
        ),
        range_marker_problems: module_range_problems_to_cached(&module.range_marker_problems),
        inline_thresholds: module
            .inline_threshold_overrides
            .entries
            .iter()
            .map(|entry| CachedInlineThreshold {
                line: entry.line,
                comment_line: entry.comment_line,
                max_cyclomatic: entry.max_cyclomatic,
                max_cognitive: entry.max_cognitive,
                max_crap: entry.max_crap,
                max_unit_size: entry.max_unit_size,
                reason: entry.reason.clone(),
            })
            .collect(),
        inline_threshold_problems: module
            .inline_threshold_overrides
            .problems
            .iter()
            .map(|problem| CachedInlineThresholdProblem {
                line: problem.line,
                kind: problem.kind.to_code(),
                token: problem.token.clone(),
            })
            .collect(),
        line_offsets: module.line_offsets.clone(),
        complexity: module.complexity.clone(),
        complexity_extracted: false,
        flags_extracted: false,
        flag_uses: module.flag_uses.clone(),
        flag_registry_facts: module.flag_registry_facts.clone(),
        class_heritage: module.class_heritage.clone(),
        exported_factory_returns: (!module.exported_factory_returns.is_empty())
            .then(|| Box::from(&*module.exported_factory_returns)),
        exported_factory_return_object_shapes: (!module
            .exported_factory_return_object_shapes
            .is_empty())
        .then(|| Box::from(&*module.exported_factory_return_object_shapes)),
        type_member_types: (!module.type_member_types.is_empty())
            .then(|| Box::from(&*module.type_member_types)),
        injection_tokens: module.injection_tokens.clone(),
        local_type_declarations: module_local_types_to_cached(&module.local_type_declarations),
        public_signature_type_references: module_signature_refs_to_cached(
            &module.public_signature_type_references,
        ),
        namespace_object_aliases: module_namespace_aliases_to_cached(
            &module.namespace_object_aliases,
        ),
        iconify_prefixes: module.iconify_prefixes.clone(),
        iconify_icon_names: module.iconify_icon_names.clone(),
        auto_import_candidates: module.auto_import_candidates.clone(),
        directives: module.directives.clone(),
        client_only_dynamic_import_spans: module.client_only_dynamic_import_spans.clone(),
        env_reads: module.env_reads.clone(),
        security_extracted: false,
        security_sinks: module.security_sinks.clone(),
        security_sinks_skipped: module.security_sinks_skipped,
        security_unresolved_callee_sites: module.security_unresolved_callee_sites.clone(),
        inert_function_exports: module.inert_function_exports.clone(),
        tainted_bindings: module.tainted_bindings.clone(),
        sanitized_sink_args: module.sanitized_sink_args.clone(),
        security_control_sites: module.security_control_sites.clone(),
        callee_uses: module.callee_uses.clone(),
        command_invocations: module.command_invocations.clone(),
        imported_call_sites: module.imported_call_sites.to_vec(),
        import_binding_references: module.import_binding_references.to_vec(),
        proof_facts: module.proof_facts.clone(),
        misplaced_directives: module.misplaced_directives.clone(),
        inline_server_action_exports: module.inline_server_action_exports.clone(),
        di_key_sites: module.di_key_sites.clone(),
        has_dynamic_provide: module.has_dynamic_provide,
        is_server_action_module: module.is_server_action_module,
        has_global_declarations: module.has_global_declarations,
        triple_slash_reference_paths: module.triple_slash_reference_paths.clone(),
        jsx_runtime_from_config: module.jsx_runtime_from_config,
        component_props: module.component_props.clone(),
        component_contracts_extracted: false,
        component_contracts: module.component_contracts.clone(),
        effect_facts: module.effect_facts.clone(),
        call_facts: None,
        has_props_attrs_fallthrough: module.has_props_attrs_fallthrough,
        has_define_expose: module.has_define_expose,
        has_define_model: module.has_define_model,
        has_unharvestable_props: module.has_unharvestable_props,
        component_emits: module.component_emits.clone(),
        angular_inputs: module.angular_inputs.clone(),
        angular_outputs: module.angular_outputs.clone(),
        angular_component_selectors: module.angular_component_selectors.clone(),
        registered_custom_elements: module.registered_custom_elements.clone(),
        used_custom_element_tags: module.used_custom_element_tags.clone(),
        angular_used_selectors: module.angular_used_selectors.clone(),
        angular_entry_component_refs: module.angular_entry_component_refs.clone(),
        has_dynamic_component_render: module.has_dynamic_component_render,
        has_unharvestable_emits: module.has_unharvestable_emits,
        has_dynamic_emit: module.has_dynamic_emit,
        has_emit_whole_object_use: module.has_emit_whole_object_use,
        load_return_keys: module.load_return_keys.clone(),
        has_unharvestable_load: module.has_unharvestable_load,
        has_load_data_whole_use: module.has_load_data_whole_use,
        component_functions: module.component_functions.clone(),
        react_props: module.react_props.clone(),
        hook_uses: module.hook_uses.clone(),
        render_edges: module.render_edges.clone(),
        svelte_dispatched_events: module.svelte_dispatched_events.clone(),
        svelte_listened_events: module.svelte_listened_events.clone(),
        has_dynamic_dispatch: module.has_dynamic_dispatch,
    }
}

/// Convert a module to a cache entry from explicit source-fingerprint parts.
///
/// Kept for tests that need literal invalidation inputs without filesystem
/// metadata.
#[cfg(test)]
#[must_use]
pub fn module_to_cached_from_parts(
    module: &crate::ModuleInfo,
    mtime_ns: u64,
    file_size: u64,
) -> CachedModule {
    module_to_cached(
        module,
        fallow_types::source_fingerprint::SourceFingerprint::new(mtime_ns, file_size),
        crate::ParseNeeds {
            complexity: !module.complexity.is_empty(),
            ..crate::ParseNeeds::ALL
        },
    )
}

/// Encode the call facts of a module as the blob of its cache entry. A module
/// with no call facts gets an empty blob.
fn encode_call_facts(facts: Option<&fallow_types::extract::FunctionContractFacts>) -> Box<[u8]> {
    facts.map_or_else(Box::default, |facts| {
        bitcode::encode(facts).into_boxed_slice()
    })
}

/// Reconstruct a [`ModuleInfo`](crate::ModuleInfo) for a cache hit.
///
/// Returns `None` when the entry cannot give a fact that `needs` asks for:
/// the run that wrote it did not collect the fact, or the call facts blob
/// does not decode. The caller then parses the file again, so a run never
/// sees a module whose needed facts are missing.
#[must_use]
pub fn cached_hit_to_module(
    cached: &CachedModule,
    file_id: fallow_types::discover::FileId,
    needs: crate::ParseNeeds,
) -> Option<crate::ModuleInfo> {
    if (needs.complexity && !cached.complexity_extracted)
        || (needs.flags && !cached.flags_extracted)
        || (needs.component_contracts && !cached.component_contracts_extracted)
        || (needs.security && !cached.security_extracted)
    {
        return None;
    }
    let facts = if needs.call_facts {
        match cached_call_facts(cached) {
            CachedCallFacts::Usable(facts) => facts,
            CachedCallFacts::Unusable => return None,
        }
    } else {
        None
    };
    let mut module = cached_to_module_read(
        cached,
        file_id,
        CachedRead {
            complexity: needs.complexity,
            call_facts: false,
            security: needs.security,
        },
    );
    module.function_contracts = facts;
    Some(module)
}

/// The call facts of a cache entry.
enum CachedCallFacts {
    /// The facts of the module. `None` means that the module has none.
    Usable(Option<Box<fallow_types::extract::FunctionContractFacts>>),
    /// The writer did not record the facts, or the blob does not decode.
    Unusable,
}

fn cached_call_facts(cached: &CachedModule) -> CachedCallFacts {
    let Some(blob) = cached.call_facts.as_deref() else {
        return CachedCallFacts::Unusable;
    };
    if blob.is_empty() {
        return CachedCallFacts::Usable(None);
    }
    match bitcode::decode(blob) {
        Ok(facts) => CachedCallFacts::Usable(Some(Box::new(facts))),
        Err(_) => {
            tracing::warn!("Cached call facts could not be decoded, parsing the file again");
            CachedCallFacts::Unusable
        }
    }
}

fn cached_semantic_facts(
    facts: &[fallow_types::extract::SemanticFact],
) -> Option<Box<[fallow_types::extract::SemanticFact]>> {
    (!facts.is_empty()).then(|| Box::from(facts))
}
